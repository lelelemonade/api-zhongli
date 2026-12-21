fn db(env: &Env) -> Result<D1Database> {
    env.d1(BINDING)
}

fn now_secs() -> i64 {
    js_sys::Date::now() as i64 / 1000
}

fn new_id(prefix: &str) -> String {
    let mut bytes = [0u8; 10];
    let _ = getrandom::fill(&mut bytes);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{prefix}_{hex}")
}

fn require_admin(env: &Env, req: &Request) -> std::result::Result<(), (u16, String)> {
    let authorization = req.headers().get("Authorization").ok().flatten();
    auth::validate_session_token(env, authorization.as_deref()).map_err(|e| (401, e))
}

fn json_err(status: u16, error: impl Into<String>) -> Result<Response> {
    crate::json_response(
        status,
        &ErrorResponse {
            error: error.into(),
        },
    )
}

fn parse_json_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| json!({}))
}

fn statement_from_count_row(row: StatementCountRow) -> StatementOut {
    StatementOut {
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
        transaction_count: row.transaction_count,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn transaction_from_row(row: TransactionRow) -> TransactionOut {
    TransactionOut {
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
        category: row.category,
        is_subscription: row.is_subscription != 0,
        raw: parse_json_value(&row.raw),
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn finance_prefix(env: &Env) -> String {
    env.var("R2_FINANCE_PREFIX")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| DEFAULT_FINANCE_PREFIX.to_string())
}

fn normalize_r2_key(key: &str, prefix: &str) -> Option<String> {
    let trimmed = key.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") {
        return None;
    }
    if trimmed.starts_with(prefix) {
        Some(trimmed.to_string())
    } else {
        Some(format!("{prefix}{trimmed}"))
    }
}
