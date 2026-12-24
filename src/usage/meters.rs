fn db(env: &Env) -> Result<D1Database> {
    env.d1(BINDING)
}

fn now_secs() -> i64 {
    Timestamp::now().as_second()
}

fn utc_month_key() -> String {
    let ts = Timestamp::now();
    // RFC3339 → take YYYY-MM
    let s = ts.to_string();
    s.chars().take(7).collect()
}

fn utc_day_key() -> String {
    let s = Timestamp::now().to_string();
    s.chars().take(10).collect()
}

fn month_start_iso() -> String {
    format!("{}-01T00:00:00Z", utc_month_key())
}

fn day_start_iso() -> String {
    format!("{}T00:00:00Z", utc_day_key())
}

fn now_iso() -> String {
    Timestamp::now().to_string()
}

/// Record billed Azure Translator characters (cache misses only).
pub async fn record_azure_chars(env: &Env, chars: u64) {
    if chars == 0 {
        return;
    }
    let Ok(database) = db(env) else {
        return;
    };
    let period = utc_month_key();
    let now = now_secs() as f64;
    let Ok(stmt) = database
        .prepare(
            "INSERT INTO usage_meters (meter, period, value, updated_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(meter, period) DO UPDATE SET
               value = value + excluded.value,
               updated_at = excluded.updated_at",
        )
        .bind(&[
            JsValue::from_str(METER_AZURE_TRANSLATOR_CHARS),
            JsValue::from_str(&period),
            JsValue::from_f64(chars as f64),
            JsValue::from_f64(now),
        ])
    else {
        return;
    };
    let _ = stmt.run().await;
}

async fn read_meter(env: &Env, meter: &str, period: &str) -> Option<u64> {
    let database = db(env).ok()?;
    let row = database
        .prepare("SELECT value FROM usage_meters WHERE meter = ? AND period = ?")
        .bind(&[JsValue::from_str(meter), JsValue::from_str(period)])
        .ok()?
        .first::<MeterRow>(None)
        .await
        .ok()
        .flatten()?;
    Some(row.value.max(0) as u64)
}

fn utc_minute_key() -> String {
    let s = Timestamp::now().to_string();
    s.chars().take(16).collect()
}

/// Calendar day in America/Los_Angeles (Google free-tier RPD resets midnight Pacific).
fn pacific_day_key() -> String {
    let date = js_sys::Date::new_0();
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("timeZone"),
        &JsValue::from_str("America/Los_Angeles"),
    );
    date.to_locale_date_string("en-CA", &opts.into()).into()
}

async fn bump_meter(env: &Env, meter: &str, period: &str, delta: u64) {
    if delta == 0 {
        return;
    }
    let Ok(database) = db(env) else {
        return;
    };
    let now = now_secs() as f64;
    let Ok(stmt) = database
        .prepare(
            "INSERT INTO usage_meters (meter, period, value, updated_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(meter, period) DO UPDATE SET
               value = value + excluded.value,
               updated_at = excluded.updated_at",
        )
        .bind(&[
            JsValue::from_str(meter),
            JsValue::from_str(period),
            JsValue::from_f64(delta as f64),
            JsValue::from_f64(now),
        ])
    else {
        return;
    };
    let _ = stmt.run().await;
}

/// Record one Gemini generateContent call (RPM + RPD + input TPM for current windows).
pub async fn record_gemini_call(env: &Env, model: &str, prompt_tokens: u64) {
    if model.trim().is_empty() {
        return;
    }
    let day = pacific_day_key();
    let minute = utc_minute_key();
    let rpd_meter = format!("{METER_GEMINI_RPD_PREFIX}{model}");
    let rpm_meter = format!("{METER_GEMINI_RPM_PREFIX}{model}");
    let tpm_meter = format!("{METER_GEMINI_TPM_PREFIX}{model}");
    bump_meter(env, &rpd_meter, &day, 1).await;
    bump_meter(env, &rpm_meter, &minute, 1).await;
    if prompt_tokens > 0 {
        bump_meter(env, &tpm_meter, &minute, prompt_tokens).await;
    }
}

async fn gemini_model_usage(env: &Env, model: &crate::gemini::GeminiModelInfo) -> GeminiModelUsage {
    let day = pacific_day_key();
    let minute = utc_minute_key();
    let rpd_meter = format!("{METER_GEMINI_RPD_PREFIX}{}", model.id);
    let rpm_meter = format!("{METER_GEMINI_RPM_PREFIX}{}", model.id);
    let tpm_meter = format!("{METER_GEMINI_TPM_PREFIX}{}", model.id);
    let rpd_used = read_meter(env, &rpd_meter, &day).await.or(Some(0));
    let rpm_used = read_meter(env, &rpm_meter, &minute).await.or(Some(0));
    let tpm_used = read_meter(env, &tpm_meter, &minute).await.or(Some(0));
    GeminiModelUsage {
        id: model.id.clone(),
        name: model.name.clone(),
        rpm: GeminiDimMeter {
            used: rpm_used,
            limit: model.rpm_limit,
            unit: "requests".into(),
            period: "minute".into(),
            period_key: minute.clone(),
        },
        tpm: GeminiDimMeter {
            used: tpm_used,
            limit: model.tpm_limit,
            unit: "tokens".into(),
            period: "minute".into(),
            period_key: minute,
        },
        rpd: GeminiDimMeter {
            used: rpd_used,
            limit: model.rpd_limit,
            unit: "requests".into(),
            period: "day".into(),
            period_key: day,
        },
    }
}

async fn build_gemini_usage(env: &Env) -> GeminiUsageBlock {
    let catalog = crate::gemini::catalog_models();
    let mut models = Vec::with_capacity(catalog.len());
    for m in &catalog {
        models.push(gemini_model_usage(env, m).await);
    }
    GeminiUsageBlock {
        default_model: crate::gemini::DEFAULT_MODEL.to_string(),
        note: "This Worker only (explain + finance). Free-tier limits mirrored from AI Studio; not full project usage. RPD resets midnight Pacific; RPM/TPM are the current UTC minute.".into(),
        models,
    }
}
