async fn list_statements(env: &Env) -> Result<Response> {
    let database = db(env)?;
    let rows = database
        .prepare(
            "SELECT s.id, s.r2_key, s.filename, s.content_sha256, s.account_iban, s.account_number,
                    s.period_start, s.period_end, s.opening_balance_cents, s.closing_balance_cents,
                    s.currency, s.raw_meta, s.created_at, s.updated_at,
                    COALESCE(COUNT(t.id), 0) AS transaction_count
             FROM finance_statements s
             LEFT JOIN finance_transactions t ON t.statement_id = s.id
             GROUP BY s.id
             ORDER BY COALESCE(s.period_end, s.period_start, '') DESC, s.created_at DESC",
        )
        .all()
        .await?
        .results::<StatementCountRow>()?;

    let statements: Vec<StatementOut> = rows.into_iter().map(statement_from_count_row).collect();
    crate::json_response(200, &json!({ "statements": statements }))
}

async fn list_transactions(req: &Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let month = url
        .query_pairs()
        .find(|(k, _)| k == "month")
        .map(|(_, v)| v.to_string())
        .filter(|s| !s.is_empty());
    let category = url
        .query_pairs()
        .find(|(k, _)| k == "category")
        .map(|(_, v)| v.to_string())
        .filter(|s| !s.is_empty());
    let subscription_only = url
        .query_pairs()
        .find(|(k, _)| k == "subscription")
        .map(|(_, v)| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let limit = url
        .query_pairs()
        .find(|(k, _)| k == "limit")
        .and_then(|(_, v)| v.parse::<i64>().ok())
        .unwrap_or(500)
        .clamp(1, 2000);

    let mut sql = String::from(
        "SELECT id, statement_id, booking_date, value_date, amount_cents, currency,
                payee, description, reference, balance_after_cents, category,
                is_subscription, raw, created_at, updated_at
         FROM finance_transactions WHERE 1=1",
    );
    let mut binds: Vec<JsValue> = Vec::new();

    if let Some(m) = month.as_deref() {
        sql.push_str(" AND substr(COALESCE(booking_date, value_date, ''), 1, 7) = ?");
        binds.push(JsValue::from_str(m));
    }
    if let Some(c) = category.as_deref() {
        sql.push_str(" AND category = ?");
        binds.push(JsValue::from_str(&normalize_category(c)));
    }
    if subscription_only {
        sql.push_str(" AND is_subscription = 1");
    }
    sql.push_str(" ORDER BY COALESCE(booking_date, value_date, '') DESC, created_at DESC LIMIT ?");
    binds.push(JsValue::from_f64(limit as f64));

    let database = db(env)?;
    let rows = database
        .prepare(&sql)
        .bind(&binds)?
        .all()
        .await?
        .results::<TransactionRow>()?;

    let transactions: Vec<TransactionOut> = rows.into_iter().map(transaction_from_row).collect();
    crate::json_response(200, &json!({ "transactions": transactions }))
}

async fn patch_transaction(mut req: Request, env: &Env, id: &str) -> Result<Response> {
    let body: PatchTransactionRequest = match req.json().await {
        Ok(body) => body,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    if body.category.is_none() && body.is_subscription.is_none() {
        return json_err(400, "category or is_subscription required");
    }

    let database = db(env)?;
    let existing = database
        .prepare(
            "SELECT id, statement_id, booking_date, value_date, amount_cents, currency,
                    payee, description, reference, balance_after_cents, category,
                    is_subscription, raw, created_at, updated_at
             FROM finance_transactions WHERE id = ? LIMIT 1",
        )
        .bind(&[JsValue::from_str(id)])?
        .first::<TransactionRow>(None)
        .await?;

    let Some(row) = existing else {
        return json_err(404, "transaction not found");
    };

    let category = body
        .category
        .as_deref()
        .map(normalize_category)
        .unwrap_or(row.category.clone());
    let is_subscription = body
        .is_subscription
        .map(|v| if v { 1_i64 } else { 0 })
        .unwrap_or(row.is_subscription);
    let now = now_secs();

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
            JsValue::from_str(id),
        ])?
        .run()
        .await?;

    let updated = TransactionOut {
        id: row.id,
        statement_id: row.statement_id,
        booking_date: row.booking_date,
        value_date: row.value_date,
        amount_cents: row.amount_cents,
        currency: row.currency,
        payee: row.payee,
        description: row.description,
        reference: row.reference,
        balance_after_cents: row.balance_after_cents,
        category,
        is_subscription: is_subscription != 0,
        raw: parse_json_value(&row.raw),
        created_at: row.created_at,
        updated_at: now,
    };

    crate::json_response(200, &json!({ "transaction": updated }))
}
