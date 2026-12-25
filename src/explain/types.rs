#[derive(Debug, Serialize, Clone)]
pub struct ExplainModelInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_price_per_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_price_per_m: Option<f64>,
}

#[derive(Debug, Serialize)]
struct ExplainModelsResponse {
    default: String,
    source: String,
    models: Vec<ExplainModelInfo>,
}

#[derive(Debug, Deserialize)]
pub struct ExplainBody {
    /// Word / phrase in Chinese, German, English, or Japanese (detected server-side).
    pub message: String,
    /// Optional Gemini model id (e.g. `gemini-3.5-flash-lite`). Defaults to [`EXPLAIN_MODEL`].
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExplainProposal {
    pub language: String,
    pub lemma: String,
    pub pos: String,
    pub explanations_zh: Vec<String>,
    pub note_zh: Option<String>,
    pub exists: bool,
    pub existing_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExplainAlternative {
    pub lemma: String,
    pub pos: Option<String>,
    pub note_zh: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct LexiconZh {
    pub summary: Option<String>,
    pub register: Option<String>,
    pub politeness: Option<String>,
    pub listener_feel: Option<String>,
    pub usage: Option<String>,
    pub culture: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ExplainResponse {
    pub explanation_zh: String,
    pub lexicon_zh: LexiconZh,
    pub azure_literals: AzureLiterals,
    pub alternatives: ExplainAlternatives,
    pub proposals: Vec<ExplainProposal>,
    pub model: String,
    /// Detected input language: `zh` | `de` | `en` | `ja`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_language: Option<String>,
    /// `llm` when Gemini JSON parsed; `azure_fallback` only if the model failed.
    pub source: String,
    pub timings: ExplainTimings,
}

#[derive(Debug, Serialize, Default)]
pub struct ExplainTimings {
    pub llm_ms: u64,
    pub azure_ms: u64,
}

fn now_ms() -> u64 {
    js_sys::Date::now() as u64
}

#[derive(Debug, Serialize, Default)]
pub struct AzureLiterals {
    pub de: Option<String>,
    pub en: Option<String>,
    pub ja: Option<String>,
}

#[derive(Debug, Serialize, Default)]
pub struct ExplainAlternatives {
    pub de: Vec<ExplainAlternative>,
    pub en: Vec<ExplainAlternative>,
    pub ja: Vec<ExplainAlternative>,
}

#[derive(Debug, Deserialize)]
struct LlmPayload {
    input_language: Option<String>,
    explanation_zh: Option<String>,
    lexicon_zh: Option<LexiconZh>,
    alternatives: Option<LlmAlternatives>,
    proposals: Option<Vec<LlmProposal>>,
}

#[derive(Debug, Deserialize)]
struct LlmAlternatives {
    de: Option<Vec<LlmAltItem>>,
    en: Option<Vec<LlmAltItem>>,
    ja: Option<Vec<LlmAltItem>>,
}

#[derive(Debug, Deserialize)]
struct LlmAltItem {
    lemma: Option<String>,
    pos: Option<String>,
    note_zh: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LlmProposal {
    language: Option<String>,
    lemma: Option<String>,
    pos: Option<String>,
    explanations_zh: Option<Vec<String>>,
    note_zh: Option<String>,
}
