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
