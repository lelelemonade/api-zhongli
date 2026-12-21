async fn classify_other_transactions(mut req: Request, env: &Env) -> Result<Response> {
    let body: ClassifyRequest = match req.json().await {
        Ok(body) => body,
        Err(_) => ClassifyRequest { limit: None },
    };
    let limit = body
        .limit
        .unwrap_or(CLASSIFY_DEFAULT_LIMIT)
        .clamp(1, CLASSIFY_MAX_LIMIT);

    let database = db(env)?;
    let rows = database
        .prepare(
            "SELECT id, payee, description, reference, amount_cents
             FROM finance_transactions
             WHERE category = 'Other'
             ORDER BY COALESCE(booking_date, value_date, '') DESC, id ASC
             LIMIT ?",
        )
        .bind(&[JsValue::from_f64(limit as f64)])?
        .all()
        .await?
        .results::<ClassifyTxnRow>()?;

    if rows.is_empty() {
        return crate::json_response(
            200,
            &json!({
                "updated": 0,
                "scanned": 0,
                "model": CLASSIFY_MODEL,
            }),
        );
    }

    let ai = match env.ai(AI_BINDING) {
        Ok(ai) => ai,
        Err(_) => return json_err(503, "Workers AI binding unavailable"),
    };

    let scanned = rows.len();
    let mut updated = 0_i64;
    let now = now_secs();

    for chunk in rows.chunks(CLASSIFY_BATCH) {
        let labels = match classify_chunk_with_ai(&ai, chunk).await {
            Ok(map) => map,
            Err(err) => {
                console_error!("finance classify batch failed: {err}");
                continue;
            }
        };

        for txn in chunk {
            let Some(raw_cat) = labels.get(&txn.id) else {
                continue;
            };
            let category = normalize_category(raw_cat);
            if category == "Other" {
                continue;
            }

            let existing = database
                .prepare(
                    "SELECT category, is_subscription FROM finance_transactions WHERE id = ? LIMIT 1",
                )
                .bind(&[JsValue::from_str(&txn.id)])?
                .first::<BulkExistingRow>(None)
                .await?;

            let Some(row) = existing else {
                continue;
            };
            // Never overwrite a non-Other category (manual edits / races).
            if row.category != "Other" {
                continue;
            }

            database
                .prepare(
                    "UPDATE finance_transactions
                     SET category = ?, updated_at = ?
                     WHERE id = ? AND category = 'Other'",
                )
                .bind(&[
                    JsValue::from_str(&category),
                    JsValue::from_f64(now as f64),
                    JsValue::from_str(&txn.id),
                ])?
                .run()
                .await?;
            updated += 1;
        }
    }

    crate::json_response(
        200,
        &json!({
            "updated": updated,
            "scanned": scanned,
            "model": CLASSIFY_MODEL,
        }),
    )
}

async fn classify_chunk_with_ai(
    ai: &Ai,
    chunk: &[ClassifyTxnRow],
) -> std::result::Result<std::collections::HashMap<String, String>, String> {
    use std::collections::HashMap;

    let system = r#"You classify German bank transactions into exactly one category.
Reply with ONLY valid JSON (no markdown):
{"results":[{"id":"<id>","category":"<Category>"}]}
Allowed category values (exact spelling):
Travel, Groceries, Rent, Electricity, Restaurant, Withdraw, Income, Other
Rules:
- Income: salary/payroll/GEHALT/Lohn/Gehalt, employer deposits, tax refunds, positive wage credits.
- Withdraw: ATM/Bargeld/Geldautomat/cash withdrawal.
- Groceries: supermarket/discounter (Netto, REWE, Aldi, Lidl, Edeka, Paschmann, …).
- Restaurant: restaurants, cafes, bars, takeaway food.
- Travel: trains, flights, hotels, rideshares, booking sites.
- Rent: rent/Miete/housing.
- Electricity: power/gas/water utilities (Stadtwerke, Vattenfall, …).
- Other: only when none of the above fit (e.g. random PayPal P2P, unknown shops).
Use payee + description + amount sign (positive=credit, negative=debit). One result per input id."#;

    let mut lines = Vec::with_capacity(chunk.len());
    for txn in chunk {
        let payee = txn.payee.as_deref().unwrap_or("").replace('\n', " ");
        let description = txn.description.as_deref().unwrap_or("").replace('\n', " ");
        let reference = txn.reference.as_deref().unwrap_or("").replace('\n', " ");
        let desc = truncate_chars(&description, 160);
        let pay = truncate_chars(&payee, 120);
        let refer = truncate_chars(&reference, 80);
        lines.push(format!(
            "- id={} amount_cents={} payee={} description={} reference={}",
            txn.id, txn.amount_cents, pay, desc, refer
        ));
    }
    let user = format!(
        "Classify these {} transactions:\n{}",
        chunk.len(),
        lines.join("\n")
    );

    let input = json!({
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "max_tokens": CLASSIFY_MAX_TOKENS,
        "temperature": 0.0,
        "response_format": { "type": "json_object" },
    });

    let raw: Value = ai
        .run(CLASSIFY_MODEL, &input)
        .await
        .map_err(|e| format!("Workers AI run failed: {e}"))?;

    let text = extract_ai_text(&raw).unwrap_or_default();
    let parsed: LlmClassifyPayload = parse_classify_json(&text)
        .ok_or_else(|| format!("failed to parse classify JSON: {}", truncate_chars(&text, 200)))?;

    let mut out = HashMap::new();
    for item in parsed.results.unwrap_or_default() {
        let Some(id) = item.id.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let Some(cat) = item.category.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if is_allowed_category(&cat) {
            out.insert(id, normalize_category(&cat));
        }
    }
    Ok(out)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect::<String>() + "…"
}

fn extract_ai_text(raw: &Value) -> Option<String> {
    if let Some(s) = raw.get("response").and_then(|v| v.as_str()) {
        return Some(s.to_string());
    }
    if let Some(s) = raw.as_str() {
        return Some(s.to_string());
    }
    if let Some(s) = raw.pointer("/result/response").and_then(|v| v.as_str()) {
        return Some(s.to_string());
    }
    if let Some(s) = raw
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
    {
        return Some(s.to_string());
    }
    if let Some(s) = raw
        .pointer("/result/choices/0/message/content")
        .and_then(|v| v.as_str())
    {
        return Some(s.to_string());
    }
    None
}

fn parse_classify_json(text: &str) -> Option<LlmClassifyPayload> {
    let trimmed = text.trim();
    let json_slice = if let Some(start) = trimmed.find('{') {
        let end = trimmed.rfind('}')?;
        &trimmed[start..=end]
    } else {
        trimmed
    };
    serde_json::from_str(json_slice).ok()
}

async fn bulk_patch_transactions(mut req: Request, env: &Env) -> Result<Response> {
    let body: BulkPatchRequest = match req.json().await {
        Ok(body) => body,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    if body.updates.is_empty() {
        return crate::json_response(200, &json!({ "updated": 0 }));
    }
    if body.updates.len() > 2000 {
        return json_err(400, "too many updates (max 2000)");
    }

    let database = db(env)?;
    let now = now_secs();
    let mut updated = 0_i64;

    for item in body.updates {
        if item.id.trim().is_empty() {
            continue;
        }
        if item.category.is_none() && item.is_subscription.is_none() {
            continue;
        }

        let existing = database
            .prepare(
                "SELECT category, is_subscription FROM finance_transactions WHERE id = ? LIMIT 1",
            )
            .bind(&[JsValue::from_str(&item.id)])?
            .first::<BulkExistingRow>(None)
            .await?;

        let Some(row) = existing else {
            continue;
        };

        let category = item
            .category
            .as_deref()
            .map(normalize_category)
            .unwrap_or(row.category);
        let is_subscription = item
            .is_subscription
            .map(|v| if v { 1_i64 } else { 0 })
            .unwrap_or(row.is_subscription);

        database
            .prepare(
                "UPDATE finance_transactions
                 SET category = ?, is_subscription = ?, updated_at = ?
                 WHERE id = ?",
            )
            .bind(&[
                JsValue::from_str(&category),
                JsValue::from_f64(is_subscription as f64),
                JsValue::from_f64(now as f64),
                JsValue::from_str(&item.id),
            ])?
            .run()
            .await?;
        updated += 1;
    }

    crate::json_response(200, &json!({ "updated": updated }))
}

#[derive(Debug, Deserialize)]
struct BulkExistingRow {
    category: String,
    is_subscription: i64,
}
