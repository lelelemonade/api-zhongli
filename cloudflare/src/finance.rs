//! Passkey-gated personal finance API (bank statements on D1 + PDFs on R2).

use api_zhongli_shared::ErrorResponse;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::JsValue;
use worker::*;

use crate::auth;
use crate::credentials;

const BINDING: &str = "LanguagesDB";
const AI_BINDING: &str = "AI";
const DEFAULT_FINANCE_PREFIX: &str = "finance/";
/// Cheap instruct model for payee → category labels.
/// Replaces deprecated `@cf/meta/llama-3.2-1b-instruct` (Workers AI 5028 / 410).
const CLASSIFY_MODEL: &str = "@cf/ibm-granite/granite-4.0-h-micro";
const CLASSIFY_BATCH: usize = 40;
const CLASSIFY_MAX_TOKENS: u32 = 1024;
const CLASSIFY_DEFAULT_LIMIT: usize = 300;
const CLASSIFY_MAX_LIMIT: usize = 1000;

#[derive(Debug, Deserialize)]
struct ImportRequest {
    r2_key: String,
    filename: String,
    content_sha256: String,
    #[serde(default)]
    account_iban: Option<String>,
    #[serde(default)]
    account_number: Option<String>,
    #[serde(default)]
    period_start: Option<String>,
    #[serde(default)]
    period_end: Option<String>,
    #[serde(default)]
    opening_balance_cents: Option<i64>,
    #[serde(default)]
    closing_balance_cents: Option<i64>,
    #[serde(default = "default_currency")]
    currency: String,
    #[serde(default)]
    raw_meta: Value,
    #[serde(default)]
    transactions: Vec<ImportTransaction>,
}

fn default_currency() -> String {
    "EUR".into()
}

#[derive(Debug, Deserialize)]
struct ImportTransaction {
    #[serde(default)]
    booking_date: Option<String>,
    #[serde(default)]
    value_date: Option<String>,
    amount_cents: i64,
    #[serde(default = "default_currency")]
    currency: String,
    #[serde(default)]
    payee: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    reference: Option<String>,
    #[serde(default)]
    balance_after_cents: Option<i64>,
    #[serde(default = "default_category")]
    category: String,
    #[serde(default)]
    is_subscription: bool,
    #[serde(default)]
    raw: Value,
}

fn default_category() -> String {
    "Other".into()
}

#[derive(Debug, Deserialize)]
struct PatchTransactionRequest {
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    is_subscription: Option<bool>,
}

#[derive(Debug, Serialize)]
struct StatementOut {
    id: String,
    r2_key: String,
    filename: String,
    content_sha256: String,
    account_iban: Option<String>,
    account_number: Option<String>,
    period_start: Option<String>,
    period_end: Option<String>,
    opening_balance_cents: Option<i64>,
    closing_balance_cents: Option<i64>,
    currency: String,
    raw_meta: Value,
    transaction_count: i64,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Serialize)]
struct TransactionOut {
    id: String,
    statement_id: String,
    booking_date: Option<String>,
    value_date: Option<String>,
    amount_cents: i64,
    currency: String,
    payee: Option<String>,
    description: Option<String>,
    reference: Option<String>,
    balance_after_cents: Option<i64>,
    category: String,
    is_subscription: bool,
    raw: Value,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Deserialize)]
struct StatementRow {
    id: String,
    r2_key: String,
    filename: String,
    content_sha256: String,
    account_iban: Option<String>,
    account_number: Option<String>,
    period_start: Option<String>,
    period_end: Option<String>,
    opening_balance_cents: Option<i64>,
    closing_balance_cents: Option<i64>,
    currency: String,
    raw_meta: String,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Deserialize)]
struct StatementCountRow {
    id: String,
    r2_key: String,
    filename: String,
    content_sha256: String,
    account_iban: Option<String>,
    account_number: Option<String>,
    period_start: Option<String>,
    period_end: Option<String>,
    opening_balance_cents: Option<i64>,
    closing_balance_cents: Option<i64>,
    currency: String,
    raw_meta: String,
    created_at: i64,
    updated_at: i64,
    transaction_count: i64,
}

#[derive(Debug, Deserialize)]
struct TransactionRow {
    id: String,
    statement_id: String,
    booking_date: Option<String>,
    value_date: Option<String>,
    amount_cents: i64,
    currency: String,
    payee: Option<String>,
    description: Option<String>,
    reference: Option<String>,
    balance_after_cents: Option<i64>,
    category: String,
    is_subscription: i64,
    raw: String,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Deserialize, Serialize)]
struct MonthSpendRow {
    month: String,
    spend_cents: i64,
    #[serde(default)]
    income_cents: i64,
}

#[derive(Debug, Deserialize)]
struct SubscriptionTxnRow {
    payee: String,
    amount_cents: i64,
    month: String,
    booking_date: Option<String>,
}

#[derive(Debug, Serialize)]
struct SubscriptionMonthSpend {
    month: String,
    spend_cents: i64,
}

#[derive(Debug, Serialize)]
struct SubscriptionOut {
    payee: String,
    group_key: String,
    typical_amount_cents: i64,
    last_booking_date: Option<String>,
    charge_count: i64,
    monthly: Vec<SubscriptionMonthSpend>,
}

#[derive(Debug, Deserialize)]
struct BulkPatchRequest {
    #[serde(default)]
    updates: Vec<BulkPatchItem>,
}

#[derive(Debug, Deserialize)]
struct ClassifyRequest {
    /// Max Other rows to consider (default 300, max 1000).
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct ClassifyTxnRow {
    id: String,
    payee: Option<String>,
    description: Option<String>,
    reference: Option<String>,
    amount_cents: i64,
}

#[derive(Debug, Deserialize)]
struct LlmClassifyPayload {
    results: Option<Vec<LlmClassifyItem>>,
}

#[derive(Debug, Deserialize)]
struct LlmClassifyItem {
    id: Option<String>,
    category: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BulkPatchItem {
    id: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    is_subscription: Option<bool>,
}

#[derive(Debug, Deserialize, Serialize)]
struct CategorySpendRow {
    category: String,
    spend_cents: i64,
}

#[derive(Debug, Deserialize, Serialize)]
struct MonthCategorySpendRow {
    month: String,
    category: String,
    spend_cents: i64,
}

#[derive(Debug, Deserialize, Serialize)]
struct BalanceRow {
    month: String,
    balance_cents: i64,
}


fn db(env: &Env) -> Result<D1Database> {
    env.d1(BINDING)
}

fn now_secs() -> i64 {
    js_sys::Date::now() as i64 / 1000
}

fn new_id(prefix: &str) -> String {
    let mut bytes = [0u8; 10];
    let _ = getrandom::getrandom(&mut bytes);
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

pub async fn handle(req: Request, env: Env, path: &str, method: Method) -> Result<Response> {
    let path = path.trim_end_matches('/');

    if let Err((code, err)) = require_admin(&env, &req) {
        return json_err(code, err);
    }

    if path == "/finance/write" && method == Method::Post {
        let prefix = finance_prefix(&env);
        return match credentials::issue_r2_temp_credentials_for_prefix(
            &env,
            "object-read-write",
            &prefix,
        )
        .await
        {
            Ok(creds) => crate::json_response(200, &creds),
            Err(err) => {
                console_error!("failed to mint finance R2 write credentials: {err}");
                json_err(500, err)
            }
        };
    }

    if path == "/finance/import" && method == Method::Post {
        return import_statement(req, &env).await;
    }

    if path == "/finance/overview" && method == Method::Get {
        return overview(&env).await;
    }

    if path == "/finance/statements" && method == Method::Get {
        return list_statements(&env).await;
    }

    if path == "/finance/transactions" && method == Method::Get {
        return list_transactions(&req, &env).await;
    }

    if path == "/finance/transactions/bulk-patch" && method == Method::Post {
        return bulk_patch_transactions(req, &env).await;
    }

    if path == "/finance/transactions/classify" && method == Method::Post {
        return classify_other_transactions(req, &env).await;
    }

    if let Some(rest) = path.strip_prefix("/finance/transactions/") {
        if !rest.is_empty() && !rest.contains('/') && method == Method::Patch {
            return patch_transaction(req, &env, rest).await;
        }
    }

    json_err(404, format!("not found: {method:?} {path}"))
}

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

#[derive(Debug, Deserialize)]
struct CountRow {
    c: i64,
}

fn opt_str(value: Option<&str>) -> JsValue {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => JsValue::from_str(s),
        None => JsValue::NULL,
    }
}

fn opt_i64(value: Option<i64>) -> JsValue {
    match value {
        Some(v) => JsValue::from_f64(v as f64),
        None => JsValue::NULL,
    }
}

fn normalize_category(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "travel" => "Travel".into(),
        "groceries" | "grocery" => "Groceries".into(),
        "rent" => "Rent".into(),
        "electricity" | "power" | "utilities" => "Electricity".into(),
        "restaurant" | "restaurants" | "dining" => "Restaurant".into(),
        "withdraw" | "withdrawal" | "atm" | "cash" => "Withdraw".into(),
        "income" | "salary" | "gehalt" | "lohn" | "payroll" => "Income".into(),
        "other" | "" => "Other".into(),
        _ => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                "Other".into()
            } else {
                // Only allow the known enum — never persist free-form AI drift.
                "Other".into()
            }
        }
    }
}

fn is_allowed_category(raw: &str) -> bool {
    matches!(
        normalize_category(raw).as_str(),
        "Travel"
            | "Groceries"
            | "Rent"
            | "Electricity"
            | "Restaurant"
            | "Withdraw"
            | "Income"
            | "Other"
    )
}

/// Collapse contract IDs / Abo numbers so "DB Vertrieb GmbH Abo 465…" and
/// "DB Vertrieb GmbH Abo 670…" share one subscription group.
fn subscription_group_key(payee: &str) -> String {
    scrub_subscription_payee(payee)
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, 'ä' | 'ö' | 'ü' | 'ß') {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn subscription_display_name(payee: &str) -> String {
    let cleaned = scrub_subscription_payee(payee)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        payee.trim().to_string()
    } else {
        cleaned
    }
}

fn scrub_subscription_payee(payee: &str) -> String {
    // SEPA often appends "//Berlin/…" location tails — drop them so Urban Sports merges.
    let head = payee.split("//").next().unwrap_or(payee);
    let chars: Vec<char> = head.chars().collect();
    let mut out = String::with_capacity(head.len());
    let mut i = 0;
    while i < chars.len() {
        // "Abo" + optional space + digits
        if matches_ignore_case(&chars[i..], &['a', 'b', 'o']) {
            let mut j = i + 3;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let digits_start = j;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start {
                out.push(' ');
                i = j;
                continue;
            }
        }
        // "zum" + DD.MM.YYYY
        if matches_ignore_case(&chars[i..], &['z', 'u', 'm']) {
            let mut j = i + 3;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if is_dotted_date(&chars[j..]) {
                out.push(' ');
                i = j + 10;
                continue;
            }
        }
        // ISO datetime YYYY-MM-DDTHH:MM(:SS)? or bare ISO date
        if let Some(len) = iso_datetime_len(&chars[i..]) {
            out.push(' ');
            i += len;
            continue;
        }
        // runs of 6+ digits (contract / mandate ids)
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i - start >= 6 {
                out.push(' ');
            } else {
                for ch in &chars[start..i] {
                    out.push(*ch);
                }
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Length of an ISO date (`YYYY-MM-DD`) or datetime (`YYYY-MM-DDTHH:MM[:SS]`) at `chars`, if any.
fn iso_datetime_len(chars: &[char]) -> Option<usize> {
    if chars.len() < 10
        || !chars[0].is_ascii_digit()
        || !chars[1].is_ascii_digit()
        || !chars[2].is_ascii_digit()
        || !chars[3].is_ascii_digit()
        || chars[4] != '-'
        || !chars[5].is_ascii_digit()
        || !chars[6].is_ascii_digit()
        || chars[7] != '-'
        || !chars[8].is_ascii_digit()
        || !chars[9].is_ascii_digit()
    {
        return None;
    }
    let mut len = 10;
    if chars.len() >= 16
        && chars[10].eq_ignore_ascii_case(&'t')
        && chars[11].is_ascii_digit()
        && chars[12].is_ascii_digit()
        && chars[13] == ':'
        && chars[14].is_ascii_digit()
        && chars[15].is_ascii_digit()
    {
        len = 16;
        if chars.len() >= 19
            && chars[16] == ':'
            && chars[17].is_ascii_digit()
            && chars[18].is_ascii_digit()
        {
            len = 19;
        }
    }
    Some(len)
}

fn matches_ignore_case(haystack: &[char], needle: &[char]) -> bool {
    if haystack.len() < needle.len() {
        return false;
    }
    haystack
        .iter()
        .zip(needle.iter())
        .all(|(h, n)| h.eq_ignore_ascii_case(n))
}

fn is_dotted_date(chars: &[char]) -> bool {
    chars.len() >= 10
        && chars[0].is_ascii_digit()
        && chars[1].is_ascii_digit()
        && chars[2] == '.'
        && chars[3].is_ascii_digit()
        && chars[4].is_ascii_digit()
        && chars[5] == '.'
        && chars[6].is_ascii_digit()
        && chars[7].is_ascii_digit()
        && chars[8].is_ascii_digit()
        && chars[9].is_ascii_digit()
}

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

async fn overview(env: &Env) -> Result<Response> {
    let database = db(env)?;

    let monthly_spend = database
        .prepare(
            "SELECT substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                    SUM(CASE WHEN amount_cents < 0 THEN -amount_cents ELSE 0 END) AS spend_cents,
                    SUM(CASE WHEN amount_cents > 0 THEN amount_cents ELSE 0 END) AS income_cents
             FROM finance_transactions
             WHERE COALESCE(booking_date, value_date, '') != ''
             GROUP BY month
             ORDER BY month ASC",
        )
        .all()
        .await?
        .results::<MonthSpendRow>()?;

    let category_totals = database
        .prepare(
            "SELECT category,
                    SUM(CASE WHEN amount_cents < 0 THEN -amount_cents ELSE 0 END) AS spend_cents
             FROM finance_transactions
             WHERE category != 'Income'
             GROUP BY category
             ORDER BY spend_cents DESC",
        )
        .all()
        .await?
        .results::<CategorySpendRow>()?;

    let category_by_month = database
        .prepare(
            "SELECT substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                    category,
                    SUM(CASE WHEN amount_cents < 0 THEN -amount_cents ELSE 0 END) AS spend_cents
             FROM finance_transactions
             WHERE COALESCE(booking_date, value_date, '') != ''
               AND category != 'Income'
             GROUP BY month, category
             ORDER BY month ASC, category ASC",
        )
        .all()
        .await?
        .results::<MonthCategorySpendRow>()?;

    // Prefer statement closing balances; fall back to last txn balance in month.
    let mut monthly_balances = database
        .prepare(
            "SELECT substr(COALESCE(period_end, period_start, ''), 1, 7) AS month,
                    closing_balance_cents AS balance_cents
             FROM finance_statements
             WHERE closing_balance_cents IS NOT NULL
               AND COALESCE(period_end, period_start, '') != ''
             ORDER BY month ASC",
        )
        .all()
        .await?
        .results::<BalanceRow>()?;

    if monthly_balances.is_empty() {
        monthly_balances = database
            .prepare(
                "SELECT month, balance_cents FROM (
                    SELECT substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                           balance_after_cents AS balance_cents,
                           ROW_NUMBER() OVER (
                             PARTITION BY substr(COALESCE(booking_date, value_date, ''), 1, 7)
                             ORDER BY COALESCE(booking_date, value_date, '') DESC, created_at DESC
                           ) AS rn
                    FROM finance_transactions
                    WHERE balance_after_cents IS NOT NULL
                      AND COALESCE(booking_date, value_date, '') != ''
                 ) WHERE rn = 1
                 ORDER BY month ASC",
            )
            .all()
            .await?
            .results::<BalanceRow>()
            .unwrap_or_default();
    }

    let subscription_rows = database
        .prepare(
            "SELECT COALESCE(NULLIF(TRIM(payee), ''), '(unknown)') AS payee,
                    amount_cents,
                    substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                    COALESCE(booking_date, value_date) AS booking_date
             FROM finance_transactions
             WHERE is_subscription = 1 AND amount_cents < 0
               AND COALESCE(booking_date, value_date, '') != ''",
        )
        .all()
        .await?
        .results::<SubscriptionTxnRow>()?;

    let subscriptions = aggregate_subscriptions(subscription_rows);

    let statement_count = database
        .prepare("SELECT COUNT(*) as c FROM finance_statements")
        .first::<CountRow>(None)
        .await?
        .map(|r| r.c)
        .unwrap_or(0);
    let transaction_count = database
        .prepare("SELECT COUNT(*) as c FROM finance_transactions")
        .first::<CountRow>(None)
        .await?
        .map(|r| r.c)
        .unwrap_or(0);

    crate::json_response(
        200,
        &json!({
            "statement_count": statement_count,
            "transaction_count": transaction_count,
            "monthly_spend": monthly_spend,
            "category_totals": category_totals,
            "category_by_month": category_by_month,
            "monthly_balances": monthly_balances,
            "subscriptions": subscriptions,
        }),
    )
}

fn aggregate_subscriptions(rows: Vec<SubscriptionTxnRow>) -> Vec<SubscriptionOut> {
    use std::collections::BTreeMap;

    struct Acc {
        display: String,
        amounts: Vec<i64>,
        last_booking_date: Option<String>,
        charge_count: i64,
        monthly: BTreeMap<String, i64>,
    }

    let mut groups: BTreeMap<String, Acc> = BTreeMap::new();
    for row in rows {
        let key = subscription_group_key(&row.payee);
        let key = if key.is_empty() {
            "(unknown)".to_string()
        } else {
            key
        };
        let display = subscription_display_name(&row.payee);
        let spend = -row.amount_cents;
        let entry = groups.entry(key).or_insert_with(|| Acc {
            display: display.clone(),
            amounts: Vec::new(),
            last_booking_date: None,
            charge_count: 0,
            monthly: BTreeMap::new(),
        });
        if display.len() < entry.display.len() || entry.display == "(unknown)" {
            entry.display = display;
        }
        entry.amounts.push(spend);
        entry.charge_count += 1;
        if !row.month.is_empty() {
            *entry.monthly.entry(row.month).or_insert(0) += spend;
        }
        match (&entry.last_booking_date, &row.booking_date) {
            (None, Some(d)) => entry.last_booking_date = Some(d.clone()),
            (Some(a), Some(b)) if b > a => entry.last_booking_date = Some(b.clone()),
            _ => {}
        }
    }

    let mut out: Vec<SubscriptionOut> = groups
        .into_iter()
        .map(|(group_key, acc)| {
            let typical = if acc.amounts.is_empty() {
                0
            } else {
                let sum: i64 = acc.amounts.iter().sum();
                (sum as f64 / acc.amounts.len() as f64).round() as i64
            };
            SubscriptionOut {
                payee: acc.display,
                group_key,
                typical_amount_cents: typical,
                last_booking_date: acc.last_booking_date,
                charge_count: acc.charge_count,
                monthly: acc
                    .monthly
                    .into_iter()
                    .map(|(month, spend_cents)| SubscriptionMonthSpend { month, spend_cents })
                    .collect(),
            }
        })
        .collect();

    out.sort_by(|a, b| {
        b.typical_amount_cents
            .cmp(&a.typical_amount_cents)
            .then_with(|| a.payee.cmp(&b.payee))
    });
    out
}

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

#[cfg(test)]
mod scrub_tests {
    use super::{subscription_display_name, subscription_group_key};

    #[test]
    fn urban_sports_tails_merge() {
        let a = "Urban Sports Club //Berlin/D E/0 2026-07-01T17:18";
        let b = "Urban Sports Club //Berlin/D E/0 2026-06-01T13:53";
        assert_eq!(subscription_group_key(a), subscription_group_key(b));
        assert_eq!(subscription_display_name(a), "Urban Sports Club");
        assert_eq!(subscription_display_name(b), "Urban Sports Club");
    }

    #[test]
    fn abo_contract_ids_still_merge() {
        let a = "DB Vertrieb GmbH Abo 465123";
        let b = "DB Vertrieb GmbH Abo 670999";
        assert_eq!(subscription_group_key(a), subscription_group_key(b));
        assert_eq!(subscription_display_name(a), "DB Vertrieb GmbH");
    }
}
