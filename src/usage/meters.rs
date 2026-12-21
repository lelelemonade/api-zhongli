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
