// Gemini model catalog for the vocab coach picker.

fn resolve_explain_model(requested: Option<&str>) -> std::result::Result<String, String> {
    crate::gemini::resolve_model(requested)
}

pub async fn list_explain_models(_env: &Env) -> Result<Response> {
    let models: Vec<ExplainModelInfo> = crate::gemini::catalog_models()
        .into_iter()
        .map(|m| ExplainModelInfo {
            id: m.id,
            name: m.name,
            description: m.description,
            input_price_per_m: None,
            output_price_per_m: None,
        })
        .collect();
    crate::json_response(
        200,
        &ExplainModelsResponse {
            default: EXPLAIN_MODEL.to_string(),
            source: "gemini".to_string(),
            models,
        },
    )
}
