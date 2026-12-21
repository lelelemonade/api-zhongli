async fn import_statement(mut req: Request, env: &Env) -> Result<Response> {
    let body: ImportRequest = match req.json().await {
        Ok(body) => body,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    if body.filename.trim().is_empty() {
        return json_err(400, "filename required");
    }
    if body.content_sha256.trim().is_empty() {
        return json_err(400, "content_sha256 required");
    }
    if body.transactions.len() > 5_000 {
        return json_err(400, "at most 5000 transactions per import");
    }

    let prefix = finance_prefix(env);
    let Some(r2_key) = normalize_r2_key(&body.r2_key, &prefix) else {
        return json_err(400, "invalid r2_key");
    };

    let database = db(env)?;
    let now = now_secs();

    // Deduplicate by content hash.
    if let Ok(existing) = database
        .prepare(
            "SELECT id, r2_key, filename, content_sha256, account_iban, account_number,
                    period_start, period_end, opening_balance_cents, closing_balance_cents,
                    currency, raw_meta, created_at, updated_at
             FROM finance_statements WHERE content_sha256 = ? LIMIT 1",
        )
        .bind(&[JsValue::from_str(body.content_sha256.trim())])?
        .first::<StatementRow>(None)
        .await
    {
        if let Some(row) = existing {
            let count = database
                .prepare("SELECT COUNT(*) as c FROM finance_transactions WHERE statement_id = ?")
                .bind(&[JsValue::from_str(&row.id)])?
                .first::<CountRow>(None)
                .await?
                .map(|r| r.c)
                .unwrap_or(0);
            let out = StatementOut {
                id: row.id,
                r2_key: row.r2_key,
                filename: row.filename,
                content_sha256: row.content_sha256,
                account_iban: row.account_iban,
                account_number: row.account_number,
                period_start: row.period_start,
                period_end: row.period_end,
                opening_balance_cents: row.opening_balance_cents,
                closing_balance_cents: row.closing_balance_cents,
                currency: row.currency,
                raw_meta: parse_json_value(&row.raw_meta),
                transaction_count: count,
                created_at: row.created_at,
                updated_at: row.updated_at,
            };
            return crate::json_response(
                200,
                &json!({
                    "duplicated": true,
                    "statement": out,
                }),
            );
        }
    }

    let statement_id = new_id("fst");
    let raw_meta = serde_json::to_string(&body.raw_meta).unwrap_or_else(|_| "{}".into());
    let currency = if body.currency.trim().is_empty() {
        "EUR".to_string()
    } else {
        body.currency.trim().to_uppercase()
    };

    database
        .prepare(
            "INSERT INTO finance_statements (
                id, r2_key, filename, content_sha256, account_iban, account_number,
                period_start, period_end, opening_balance_cents, closing_balance_cents,
                currency, raw_meta, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&[
            JsValue::from_str(&statement_id),
            JsValue::from_str(&r2_key),
            JsValue::from_str(body.filename.trim()),
            JsValue::from_str(body.content_sha256.trim()),
            opt_str(body.account_iban.as_deref()),
            opt_str(body.account_number.as_deref()),
            opt_str(body.period_start.as_deref()),
            opt_str(body.period_end.as_deref()),
            opt_i64(body.opening_balance_cents),
            opt_i64(body.closing_balance_cents),
            JsValue::from_str(&currency),
            JsValue::from_str(&raw_meta),
            JsValue::from_f64(now as f64),
            JsValue::from_f64(now as f64),
        ])?
        .run()
        .await?;

    // Insert transactions in batches to stay under D1 subrequest limits.
    const BATCH: usize = 40;
    for chunk in body.transactions.chunks(BATCH) {
        let mut statements = Vec::with_capacity(chunk.len());
        for txn in chunk {
            let txn_id = new_id("ftx");
            let cat = normalize_category(&txn.category);
            let raw = serde_json::to_string(&txn.raw).unwrap_or_else(|_| "{}".into());
            let txn_currency = if txn.currency.trim().is_empty() {
                currency.clone()
            } else {
                txn.currency.trim().to_uppercase()
            };
            let stmt = database
                .prepare(
                    "INSERT INTO finance_transactions (
                        id, statement_id, booking_date, value_date, amount_cents, currency,
                        payee, description, reference, balance_after_cents, category,
                        is_subscription, raw, created_at, updated_at
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&[
                    JsValue::from_str(&txn_id),
                    JsValue::from_str(&statement_id),
                    opt_str(txn.booking_date.as_deref()),
                    opt_str(txn.value_date.as_deref()),
                    JsValue::from_f64(txn.amount_cents as f64),
                    JsValue::from_str(&txn_currency),
                    opt_str(txn.payee.as_deref()),
                    opt_str(txn.description.as_deref()),
                    opt_str(txn.reference.as_deref()),
                    opt_i64(txn.balance_after_cents),
                    JsValue::from_str(&cat),
                    JsValue::from_f64(if txn.is_subscription { 1.0 } else { 0.0 }),
                    JsValue::from_str(&raw),
                    JsValue::from_f64(now as f64),
                    JsValue::from_f64(now as f64),
                ])?;
            statements.push(stmt);
        }
        database.batch(statements).await?;
    }

    let out = StatementOut {
        id: statement_id,
        r2_key,
        filename: body.filename.trim().to_string(),
        content_sha256: body.content_sha256.trim().to_string(),
        account_iban: body.account_iban,
        account_number: body.account_number,
        period_start: body.period_start,
        period_end: body.period_end,
        opening_balance_cents: body.opening_balance_cents,
        closing_balance_cents: body.closing_balance_cents,
        currency,
        raw_meta: body.raw_meta,
        transaction_count: body.transactions.len() as i64,
        created_at: now,
        updated_at: now,
    };

    crate::json_response(
        201,
        &json!({
            "duplicated": false,
            "statement": out,
        }),
    )
}
