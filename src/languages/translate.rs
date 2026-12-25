fn normalize_translate_lang(raw: &str) -> String {
    let t = raw.trim().to_lowercase();
    match t.as_str() {
        "zh" | "zh-cn" | "zh_hans" | "chinese" => "zh-Hans".into(),
        "zh-tw" | "zh-hk" | "zh_hant" => "zh-Hant".into(),
        other => other.to_string(),
    }
}

fn cache_key(from: &str, to: &str, text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(from.as_bytes());
    hasher.update([0]);
    hasher.update(to.as_bytes());
    hasher.update([0]);
    hasher.update(text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, Deserialize)]
struct CacheRow {
    translated_text: String,
}

async fn translate_texts(mut req: Request, env: &Env) -> Result<Response> {
    let body: TranslateBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    if body.texts.is_empty() {
        return json_err(400, "texts required");
    }
    if body.texts.len() > TRANSLATE_MAX_ITEMS {
        return json_err(
            400,
            format!("at most {TRANSLATE_MAX_ITEMS} texts per request"),
        );
    }

    let to = normalize_translate_lang(body.to.as_deref().unwrap_or("zh-Hans"));
    let from_raw = body
        .from
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_translate_lang);

    let mut cleaned: Vec<String> = Vec::with_capacity(body.texts.len());
    for raw in &body.texts {
        let text = strip_tags(raw)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            cleaned.push(String::new());
            continue;
        }
        if text.chars().count() > TRANSLATE_MAX_CHARS {
            return json_err(
                400,
                format!("each text must be ≤ {TRANSLATE_MAX_CHARS} characters"),
            );
        }
        cleaned.push(text);
    }

    let key = match env.secret("AZURE_TRANSLATOR_KEY") {
        Ok(v) => v.to_string(),
        Err(_) => {
            return json_err(
                503,
                "translation unavailable (missing AZURE_TRANSLATOR_KEY)",
            )
        }
    };
    let region = env
        .secret("AZURE_TRANSLATOR_REGION")
        .map(|v| v.to_string())
        .ok()
        .or_else(|| {
            env.var("AZURE_TRANSLATOR_REGION")
                .ok()
                .map(|v| v.to_string())
        })
        .unwrap_or_else(|| "global".into());

    let database = db(env)?;
    let from_key = from_raw.clone().unwrap_or_else(|| "auto".into());

    // Resolve cache hits first.
    let mut translations: Vec<Value> = vec![Value::Null; cleaned.len()];
    let mut miss_indices: Vec<usize> = Vec::new();
    let mut miss_texts: Vec<String> = Vec::new();

    for (i, text) in cleaned.iter().enumerate() {
        if text.is_empty() {
            translations[i] = json!({
                "text": "",
                "translated": "",
                "from": from_key,
                "to": to,
                "cached": false,
            });
            continue;
        }
        let id = cache_key(&from_key, &to, text);
        let hit = database
            .prepare("SELECT translated_text FROM translation_cache WHERE id = ?")
            .bind(&[JsValue::from_str(&id)])?
            .first::<CacheRow>(None)
            .await
            .ok()
            .flatten();
        if let Some(row) = hit {
            translations[i] = json!({
                "text": text,
                "translated": row.translated_text,
                "from": from_key,
                "to": to,
                "cached": true,
            });
        } else {
            miss_indices.push(i);
            miss_texts.push(text.clone());
        }
    }

    if !miss_texts.is_empty() {
        let mut url = format!("{AZURE_TRANSLATE_URL}&to={to}");
        if let Some(ref from) = from_raw {
            url.push_str("&from=");
            url.push_str(from);
        }

        let azure_body: Vec<Value> = miss_texts.iter().map(|t| json!({ "Text": t })).collect();

        let headers = Headers::new();
        headers.set("Ocp-Apim-Subscription-Key", &key)?;
        headers.set("Ocp-Apim-Subscription-Region", &region)?;
        headers.set("Content-Type", "application/json")?;
        headers.set("User-Agent", WIKTIONARY_USER_AGENT)?;

        let request = Request::new_with_init(
            &url,
            RequestInit::new()
                .with_method(Method::Post)
                .with_headers(headers)
                .with_body(Some(JsValue::from_str(
                    &serde_json::to_string(&azure_body).unwrap_or_else(|_| "[]".into()),
                ))),
        )?;

        let mut resp = match Fetch::Request(request).send().await {
            Ok(r) => r,
            Err(e) => {
                console_error!("azure translator fetch failed: {e}");
                return json_err(502, "translation upstream failed");
            }
        };

        if resp.status_code() < 200 || resp.status_code() >= 300 {
            let detail = resp.text().await.unwrap_or_default();
            console_error!(
                "azure translator HTTP {}: {}",
                resp.status_code(),
                detail.chars().take(300).collect::<String>()
            );
            let msg = if resp.status_code() == 403 {
                "translation quota exceeded or key rejected"
            } else {
                "translation upstream error"
            };
            return json_err(502, msg);
        }

        let billed_chars: u64 = miss_texts.iter().map(|t| t.chars().count() as u64).sum();
        crate::usage::record_azure_chars(env, billed_chars).await;

        let azure_json: Value = match resp.json().await {
            Ok(v) => v,
            Err(_) => return json_err(502, "invalid translation response"),
        };

        let rows = match azure_json.as_array() {
            Some(a) if a.len() == miss_texts.len() => a,
            _ => return json_err(502, "unexpected translation response shape"),
        };

        let now = now_secs();
        for (j, row) in rows.iter().enumerate() {
            let i = miss_indices[j];
            let source = &miss_texts[j];
            let translated = row
                .pointer("/translations/0/text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let detected = row
                .pointer("/detectedLanguage/language")
                .and_then(|v| v.as_str())
                .unwrap_or(from_key.as_str())
                .to_string();

            let id = cache_key(&from_key, &to, source);
            let _ = database
                .prepare(
                    "INSERT OR REPLACE INTO translation_cache
                     (id, source_lang, target_lang, source_text, translated_text, created_at)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(&[
                    JsValue::from_str(&id),
                    JsValue::from_str(&from_key),
                    JsValue::from_str(&to),
                    JsValue::from_str(source),
                    JsValue::from_str(&translated),
                    JsValue::from_f64(now as f64),
                ])?
                .run()
                .await;

            translations[i] = json!({
                "text": source,
                "translated": translated,
                "from": detected,
                "to": to,
                "cached": false,
            });
        }
    }

    crate::json_response(
        200,
        &json!({
            "translations": translations,
            "to": to,
        }),
    )
}

async fn azure_credentials(env: &Env) -> Option<(String, String)> {
    let key = env.secret("AZURE_TRANSLATOR_KEY").ok()?.to_string();
    let region = env
        .secret("AZURE_TRANSLATOR_REGION")
        .map(|v| v.to_string())
        .ok()
        .or_else(|| {
            env.var("AZURE_TRANSLATOR_REGION")
                .ok()
                .map(|v| v.to_string())
        })
        .unwrap_or_else(|| "global".into());
    Some((key, region))
}

async fn azure_dictionary_lookup(
    env: &Env,
    from: &str,
    to: &str,
    text: &str,
) -> Option<Vec<(String, f64, Option<String>)>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (key, region) = azure_credentials(env).await?;
    let url = format!("{AZURE_DICTIONARY_LOOKUP_URL}&from={from}&to={to}");
    let headers = Headers::new();
    headers.set("Ocp-Apim-Subscription-Key", &key).ok()?;
    headers.set("Ocp-Apim-Subscription-Region", &region).ok()?;
    headers.set("Content-Type", "application/json").ok()?;
    headers.set("User-Agent", WIKTIONARY_USER_AGENT).ok()?;
    let body = json!([{ "Text": text }]);
    let request = Request::new_with_init(
        &url,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(JsValue::from_str(&serde_json::to_string(&body).ok()?))),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    crate::usage::record_azure_chars(env, text.chars().count() as u64).await;
    let azure_json: Value = resp.json().await.ok()?;
    let translations = azure_json
        .pointer("/0/translations")
        .and_then(|v| v.as_array())?;
    let mut out = Vec::new();
    for item in translations.iter().take(6) {
        let target = item
            .get("displayTarget")
            .or_else(|| item.get("normalizedTarget"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if target.is_empty() {
            continue;
        }
        let confidence = item
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let pos_tag = item
            .get("posTag")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        out.push((target.to_string(), confidence, pos_tag));
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub(crate) async fn azure_translate_one_public(
    env: &Env,
    from: &str,
    to: &str,
    text: &str,
) -> Option<String> {
    azure_translate_one(env, from, to, text).await
}

async fn azure_translate_one(env: &Env, from: &str, to: &str, text: &str) -> Option<String> {
    let text = strip_tags(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return None;
    }
    let database = db(env).ok()?;
    let from_key = normalize_translate_lang(from);
    let to_key = normalize_translate_lang(to);
    let id = cache_key(&from_key, &to_key, &text);
    if let Ok(Some(row)) = database
        .prepare("SELECT translated_text FROM translation_cache WHERE id = ?")
        .bind(&[JsValue::from_str(&id)])
        .ok()?
        .first::<CacheRow>(None)
        .await
    {
        return Some(row.translated_text);
    }
    let (key, region) = azure_credentials(env).await?;
    let url = format!("{AZURE_TRANSLATE_URL}&from={from_key}&to={to_key}");
    let headers = Headers::new();
    headers.set("Ocp-Apim-Subscription-Key", &key).ok()?;
    headers.set("Ocp-Apim-Subscription-Region", &region).ok()?;
    headers.set("Content-Type", "application/json").ok()?;
    headers.set("User-Agent", WIKTIONARY_USER_AGENT).ok()?;
    let body = json!([{ "Text": text }]);
    let request = Request::new_with_init(
        &url,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(JsValue::from_str(&serde_json::to_string(&body).ok()?))),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    crate::usage::record_azure_chars(env, text.chars().count() as u64).await;
    let azure_json: Value = resp.json().await.ok()?;
    let translated = azure_json
        .pointer("/0/translations/0/text")
        .and_then(|v| v.as_str())?
        .to_string();
    let now = now_secs();
    let _ = database
        .prepare(
            "INSERT OR REPLACE INTO translation_cache
             (id, source_lang, target_lang, source_text, translated_text, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&[
            JsValue::from_str(&id),
            JsValue::from_str(&from_key),
            JsValue::from_str(&to_key),
            JsValue::from_str(&text),
            JsValue::from_str(&translated),
            JsValue::from_f64(now as f64),
        ])
        .ok()?
        .run()
        .await;
    Some(translated)
}

/// Azure Detect language code (e.g. `de`, `en`, `zh-Hans`).
async fn azure_detect_language_raw(env: &Env, text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (key, region) = azure_credentials(env).await?;
    let headers = Headers::new();
    headers.set("Ocp-Apim-Subscription-Key", &key).ok()?;
    headers.set("Ocp-Apim-Subscription-Region", &region).ok()?;
    headers.set("Content-Type", "application/json").ok()?;
    headers.set("User-Agent", WIKTIONARY_USER_AGENT).ok()?;
    let body = json!([{ "Text": text }]);
    let request = Request::new_with_init(
        AZURE_DETECT_URL,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(JsValue::from_str(&serde_json::to_string(&body).ok()?))),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    crate::usage::record_azure_chars(env, text.chars().count() as u64).await;
    let azure_json: Value = resp.json().await.ok()?;
    azure_json
        .pointer("/0/language")
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

/// Study-vocab detect: de/en/ja only (Chinese → ja for kanji lemmas).
async fn azure_detect_language(env: &Env, text: &str) -> Option<String> {
    let code = azure_detect_language_raw(env, text).await?;
    study_language(&code).map(str::to_string)
}

/// Explain-input detect: zh | de | en | ja (Chinese stays Chinese).
fn explain_input_language(code: &str) -> Option<&'static str> {
    match code {
        "de" => Some("de"),
        "en" => Some("en"),
        "ja" => Some("ja"),
        "zh-Hans" | "zh-Hant" | "zh" | "lzh" => Some("zh"),
        other if other.starts_with("zh") => Some("zh"),
        _ => None,
    }
}

pub(crate) async fn azure_detect_explain_language(env: &Env, text: &str) -> Option<String> {
    if has_kana(text) {
        return Some("ja".into());
    }
    let code = azure_detect_language_raw(env, text).await?;
    explain_input_language(&code).map(str::to_string)
}
