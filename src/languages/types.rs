#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordRow {
    pub id: String,
    pub language: String,
    pub lemma: String,
    pub lemma_search: String,
    pub pos: String,
    pub learned: i64,
    pub explanations_zh: String,
    pub metadata: String,
    pub frequency_rank: Option<i64>,
    /// Enrichment schema version applied by cron / fix (0 = never enriched).
    #[serde(default)]
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordOut {
    pub id: String,
    pub language: String,
    pub lemma: String,
    pub pos: String,
    pub learned: bool,
    pub explanations_zh: Vec<String>,
    pub metadata: Value,
    /// 1 = most common in corpus; null when unknown.
    pub frequency_rank: Option<i64>,
    /// Enrichment schema version on this row (0 = never enriched).
    pub version: i64,
    /// Current code target; rows with `version < enrich_target_version` need fix.
    pub enrich_target_version: i64,
    pub created_at: i64,
    pub updated_at: i64,
    /// When list search hit an alternate surface, the matching form (not the lemma).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_form: Option<FormOut>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedWord {
    pub id: String,
    pub language: String,
    pub lemma: String,
    pub pos: String,
    pub learned: bool,
    pub direction: String,
    #[serde(default)]
    pub link_metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenseExampleOut {
    pub id: String,
    pub sentence: String,
    pub translation_zh: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenseOut {
    pub id: String,
    pub glosses_zh: Vec<String>,
    pub notes: String,
    pub examples: Vec<SenseExampleOut>,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormOut {
    pub id: String,
    pub surface: String,
    pub label: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordDetail {
    #[serde(flatten)]
    pub word: WordOut,
    pub links: Vec<LinkedWord>,
    #[serde(default)]
    pub senses: Vec<SenseOut>,
    #[serde(default)]
    pub forms: Vec<FormOut>,
}

#[derive(Debug, Deserialize)]
pub struct SenseExampleIn {
    pub sentence: String,
    #[serde(default)]
    pub translation_zh: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SenseIn {
    pub glosses_zh: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub examples: Option<Vec<SenseExampleIn>>,
}

#[derive(Debug, Deserialize)]
pub struct FormIn {
    pub surface: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PutSensesBody {
    pub senses: Vec<SenseIn>,
}

#[derive(Debug, Deserialize)]
pub struct PutFormsBody {
    pub forms: Vec<FormIn>,
}

#[derive(Debug, Deserialize)]
pub struct CreateWordBody {
    pub language: String,
    pub lemma: String,
    pub pos: Option<String>,
    pub learned: Option<bool>,
    pub explanations_zh: Option<Vec<String>>,
    pub metadata: Option<Value>,
    /// 1 = most common. Omitted when unknown.
    #[serde(default)]
    pub frequency_rank: Option<i64>,
    /// Optional: create translation links to these existing word IDs.
    pub link_to: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct PatchWordBody {
    pub lemma: Option<String>,
    pub pos: Option<String>,
    pub learned: Option<bool>,
    pub explanations_zh: Option<Vec<String>>,
    pub metadata: Option<Value>,
    pub frequency_rank: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct FrequencyBody {
    /// Language code (de / en / ja). Required.
    pub language: String,
    /// Map of lemma_search → rank (1 = most common).
    pub ranks: std::collections::HashMap<String, i64>,
}

#[derive(Debug, Deserialize)]
pub struct LinkBody {
    pub from_word_id: String,
    pub to_word_id: String,
    pub relation: Option<String>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct ImportBody {
    /// verb | noun | adjective | adverb
    pub pos: String,
    /// Raw CSV text (header row required).
    pub csv: String,
}

#[derive(Debug, Deserialize)]
pub struct TranslateBody {
    /// Plain-text strings to translate (HTML should be stripped by the client).
    pub texts: Vec<String>,
    /// BCP-47 / Azure source code (e.g. en, de). Optional → auto-detect.
    pub from: Option<String>,
    /// Target language. Defaults to Simplified Chinese.
    pub to: Option<String>,
}
