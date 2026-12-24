/// Fallback Text Generation models for Workers AI when the catalog API is unreachable.
/// Kept in sync with Cloudflare Workers AI docs (`workers-ai-models`, task = Text Generation).
const FALLBACK_EXPLAIN_MODELS: &[&str] = &[
    "@cf/swiss-ai/apertus-v1.5-8b",
    "@cf/cloudflare/clairic",
    "@cf/cloudflare/clairic-flash",
    "@cf/cloudflare/clef",
    "@cf/cloudflare/clef-2",
    "@cf/cloudflare/clef-flash",
    "@cf/cloudflare/clef-omni",
    "@cf/deepseek-ai/deepseek-v4.1-flash-1017",
    "@cf/deepseek-ai/deepseek-v4.1-flash-1214",
    "@cf/utter-project/eurollm-9b-it",
    "@cf/google/gemma-4-26b-a4b-it",
    "@cf/aisingapore/gemma-sea-lion-v4-27b-it",
    "@cf/zai-org/glm-4.7-flash",
    "@cf/zai-org/glm-5.3",
    "@cf/openai/gpt-oss-20b",
    "@cf/openai/gpt-oss-120b",
    "@cf/ibm-granite/granite-4.0-h-micro",
    "@cf/thinkingmachines/inkling-2-small",
    "@cf/meta/llama-3.2-11b-vision-instruct",
    "@cf/meta/llama-3.3-70b-instruct-fp8-fast",
    "@cf/meta/llama-4-scout-17b-16e-instruct",
    "@cf/meta/llama-guard-3-8b",
    "@cf/mistral/mistral-7b-instruct-v0.2-lora",
    "@cf/mistralai/mistral-small-3.1-24b-instruct",
    "@cf/daily-co/phonellm-mini-alpha-2",
    "@cf/qwen/qwen2.5-coder-32b-instruct",
    "@cf/qwen/qwen3.8-27b",
];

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

fn is_cf_model_id(id: &str) -> bool {
    let id = id.trim();
    if !id.starts_with("@cf/") {
        return false;
    }
    let rest = &id["@cf/".len()..];
    let mut parts = rest.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(author), Some(name), None) => {
            !author.is_empty()
                && !name.is_empty()
                && author
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        }
        _ => false,
    }
}

fn short_model_name(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).to_string()
}

fn fallback_models() -> Vec<ExplainModelInfo> {
    FALLBACK_EXPLAIN_MODELS
        .iter()
        .map(|id| ExplainModelInfo {
            id: (*id).to_string(),
            name: short_model_name(id),
            description: None,
            input_price_per_m: None,
            output_price_per_m: None,
        })
        .collect()
}

fn price_from_properties(props: &Value) -> (Option<f64>, Option<f64>) {
    let Some(arr) = props.as_array() else {
        return (None, None);
    };
    let mut input = None;
    let mut output = None;
    for prop in arr {
        if prop.get("property_id").and_then(|v| v.as_str()) != Some("price") {
            continue;
        }
        let Some(prices) = prop.get("value").and_then(|v| v.as_array()) else {
            continue;
        };
        for p in prices {
            let unit = p.get("unit").and_then(|v| v.as_str()).unwrap_or("");
            let price = p
                .get("price")
                .and_then(|v| v.as_f64())
                .or_else(|| p.get("price").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()));
            let Some(price) = price else { continue };
            let u = unit.to_ascii_lowercase();
            if u.contains("input") {
                input = Some(price);
            } else if u.contains("output") {
                output = Some(price);
            }
        }
    }
    (input, output)
}

fn parse_catalog_models(raw: &Value) -> Vec<ExplainModelInfo> {
    let Some(items) = raw.get("result").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let task_name = item
            .pointer("/task/name")
            .or_else(|| item.get("task"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !task_name.eq_ignore_ascii_case("Text Generation") {
            continue;
        }
        let id = item
            .get("name")
            .or_else(|| item.get("model_id"))
            .or_else(|| item.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !is_cf_model_id(id) {
            continue;
        }
        let deprecated = item
            .get("deprecated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if deprecated {
            continue;
        }
        let (input_price_per_m, output_price_per_m) =
            price_from_properties(item.get("properties").unwrap_or(&Value::Null));
        let description = item
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        out.push(ExplainModelInfo {
            id: id.to_string(),
            name: short_model_name(id),
            description,
            input_price_per_m,
            output_price_per_m,
        });
    }
    out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    out.dedup_by(|a, b| a.id == b.id);
    out
}

fn account_id(env: &Env) -> Option<String> {
    env.secret("CLOUDFLARE_ACCOUNT_ID")
        .ok()
        .map(|v| v.to_string())
        .or_else(|| env.var("CLOUDFLARE_ACCOUNT_ID").ok().map(|v| v.to_string()))
}

async fn fetch_workers_ai_text_models(env: &Env) -> Option<Vec<ExplainModelInfo>> {
    let token = env.secret("CLOUDFLARE_API_TOKEN").ok()?.to_string();
    let account = account_id(env)?;
    let mut all = Vec::new();
    let mut page: u32 = 1;
    loop {
        let url = format!(
            "https://api.cloudflare.com/client/v4/accounts/{account}/ai/models/search?task=Text%20Generation&per_page=100&page={page}&hide_experimental=false"
        );
        let headers = Headers::new();
        headers
            .set("Authorization", &format!("Bearer {token}"))
            .ok()?;
        headers.set("Accept", "application/json").ok()?;
        let request = Request::new_with_init(
            &url,
            RequestInit::new()
                .with_method(Method::Get)
                .with_headers(headers),
        )
        .ok()?;
        let mut resp = Fetch::Request(request).send().await.ok()?;
        if resp.status_code() < 200 || resp.status_code() >= 300 {
            console_error!("explain models search HTTP {}", resp.status_code());
            return None;
        }
        let parsed: Value = resp.json().await.ok()?;
        if !parsed
            .get("success")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            console_error!("explain models search success=false");
            return None;
        }
        let raw_len = parsed
            .get("result")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        all.extend(parse_catalog_models(&parsed));
        if raw_len == 0 || raw_len < 100 || page >= 10 {
            break;
        }
        page += 1;
    }
    if all.is_empty() {
        return None;
    }
    all.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    all.dedup_by(|a, b| a.id == b.id);
    Some(all)
}

fn resolve_explain_model(requested: Option<&str>) -> std::result::Result<String, String> {
    let raw = requested.map(str::trim).filter(|s| !s.is_empty());
    let model = raw.unwrap_or(EXPLAIN_MODEL);
    if !is_cf_model_id(model) {
        return Err("model must be a Workers AI id like @cf/author/name".into());
    }
    Ok(model.to_string())
}

pub async fn list_explain_models(env: &Env) -> Result<Response> {
    let (models, source) = match fetch_workers_ai_text_models(env).await {
        Some(models) => (models, "cloudflare"),
        None => {
            console_log!("explain models falling back to static Text Generation list");
            (fallback_models(), "fallback")
        }
    };
    crate::json_response(
        200,
        &ExplainModelsResponse {
            default: EXPLAIN_MODEL.to_string(),
            source: source.to_string(),
            models,
        },
    )
}
