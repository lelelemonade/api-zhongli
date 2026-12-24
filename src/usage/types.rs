#[derive(Debug, Serialize)]
pub struct UsageMeter {
    pub id: String,
    pub provider: String,
    pub label: String,
    pub used: Option<u64>,
    pub limit: u64,
    pub unit: String,
    pub period: String,
    pub period_key: String,
    pub source: String,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GeminiDimMeter {
    pub used: Option<u64>,
    pub limit: u64,
    pub unit: String,
    pub period: String,
    pub period_key: String,
}

#[derive(Debug, Serialize)]
pub struct GeminiModelUsage {
    pub id: String,
    pub name: String,
    pub rpm: GeminiDimMeter,
    pub tpm: GeminiDimMeter,
    pub rpd: GeminiDimMeter,
}

#[derive(Debug, Serialize)]
pub struct GeminiUsageBlock {
    pub default_model: String,
    pub note: String,
    pub models: Vec<GeminiModelUsage>,
}

#[derive(Debug, Serialize)]
pub struct UsageResponse {
    pub as_of: String,
    pub meters: Vec<UsageMeter>,
    pub gemini: GeminiUsageBlock,
}

#[derive(Debug, Deserialize)]
struct MeterRow {
    value: i64,
}
