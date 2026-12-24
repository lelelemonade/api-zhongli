fn json_err(status: u16, error: impl Into<String>) -> Result<Response> {
    crate::json_response(status, &ErrorResponse { error: error.into() })
}

pub async fn explain_word(mut req: Request, env: &Env) -> Result<Response> {
    let started = now_ms();
    let colo = req
        .cf()
        .map(|cf| cf.colo())
        .unwrap_or_else(|| "unknown".into());

    let body: ExplainBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };

    let message = body.message.trim();
    if message.is_empty() {
        return json_err(400, "message required");
    }
    let message_chars = message.chars().count();
    if message_chars > EXPLAIN_MAX_CHARS {
        return json_err(
            400,
            format!("message at most {EXPLAIN_MAX_CHARS} characters"),
        );
    }

    let model = match resolve_explain_model(body.model.as_deref()) {
        Ok(m) => m,
        Err(err) => return json_err(400, err),
    };

    console_log!(
        "explain start colo={colo} model={model} chars={message_chars} max_tokens={EXPLAIN_MAX_TOKENS}"
    );

    let ai = match env.ai(AI_BINDING) {
        Ok(ai) => ai,
        Err(_) => {
            return json_err(503, "Workers AI binding unavailable");
        }
    };

    let system = r#"You are a multilingual vocabulary coach for a Chinese speaker learning German (primary), English, and Japanese.
Reply with ONLY valid JSON (no markdown fences) matching:
{
  "explanation_zh": "一段话总括（中文）",
  "lexicon_zh": {
    "summary": "词典式释义，2-4句",
    "register": "正式|中性|口语|俚语等",
    "politeness": "礼貌程度与注意",
    "listener_feel": "听者常见感受",
    "usage": "典型场景与搭配",
    "culture": "可选：典故或文化背景"
  },
  "alternatives": {
    "de": [{"lemma":"...","pos":"noun|verb|adjective|adverb|other","note_zh":"可选备注"}],
    "en": [{"lemma":"...","pos":"...","note_zh":"..."}],
    "ja": [{"lemma":"...","pos":"...","note_zh":"..."}]
  },
  "proposals": [
    {"language":"de|en|ja","lemma":"...","pos":"...","explanations_zh":["简短中文标签"],"note_zh":"可选"}
  ]
}
Rules:
- All lexicon_zh and explanation_zh fields must be Chinese.
- proposals: exactly one primary German (de) lemma; up to 3 en and up to 3 ja near-equivalents (8 total max).
- alternatives: extra en/ja/de synonyms (2-3 per language) with note_zh nuance; may overlap proposals.
- Use dictionary lemmas (German nouns without article unless essential).
- pos must be one of: verb, noun, adjective, adverb, other.
"#;

    let user = format!("学习者输入（中文）: {message}\n请按 JSON schema 输出。");

    let input = json!({
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "max_tokens": EXPLAIN_MAX_TOKENS,
        "temperature": 0.2,
        "response_format": { "type": "json_object" },
        "chat_template_kwargs": { "enable_thinking": false },
    });

    let llm_started = now_ms();
    let raw: Value = match ai.run(&model, &input).await {
        Ok(v) => v,
        Err(err) => {
            let llm_ms = now_ms().saturating_sub(llm_started);
            console_error!(
                "Workers AI run failed after {llm_ms}ms colo={colo} model={model}: {err}"
            );
            return json_err(502, format!("Workers AI request failed ({model})"));
        }
    };
    let llm_ms = now_ms().saturating_sub(llm_started);
    let ai_shape = summarize_ai_raw(&raw);
    console_log!("explain ai_done colo={colo} llm_ms={llm_ms} {ai_shape}");

    let text_raw = extract_ai_text_raw(&raw).unwrap_or_default();
    let had_think = text_raw.contains("<think>");
    let text = strip_reasoning_noise(&text_raw);
    let parsed_llm = parse_llm_json(&text);
    let parse_ok = parsed_llm.is_some();

    let mut azure_ms = 0;
    let mut azure_literals = AzureLiterals::default();
    let mut source = "llm";

    let parsed = if let Some(payload) = parsed_llm {
        payload
    } else {
        source = "azure_fallback";
        let azure_started = now_ms();
        let (azure_de, azure_en, azure_ja) = futures_join3(
            languages::azure_translate_one_public(env, "zh-Hans", "de", message),
            languages::azure_translate_one_public(env, "zh-Hans", "en", message),
            languages::azure_translate_one_public(env, "zh-Hans", "ja", message),
        )
        .await;
        azure_ms = now_ms().saturating_sub(azure_started);
        azure_literals = AzureLiterals {
            de: azure_de.clone(),
            en: azure_en.clone(),
            ja: azure_ja.clone(),
        };
        LlmPayload {
            explanation_zh: Some(format!(
                "「{message}」的多语对照（模型未返回完整 JSON，已用直译候选）。"
            )),
            lexicon_zh: None,
            alternatives: None,
            proposals: Some(fallback_proposals(
                message,
                azure_de.as_deref(),
                azure_en.as_deref(),
                azure_ja.as_deref(),
            )),
        }
    };

    let explanation_zh = parsed
        .explanation_zh
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("「{message}」——请核对下列多语提案。"));

    let mut lexicon_zh = parsed.lexicon_zh.unwrap_or_default();
    trim_lexicon(&mut lexicon_zh);
    if lexicon_zh.summary.is_none() && !explanation_zh.is_empty() {
        lexicon_zh.summary = Some(explanation_zh.clone());
    }

    let alternatives = map_alternatives(parsed.alternatives);
    let mut proposals = map_proposals(parsed.proposals.unwrap_or_default());

    let enrich_started = now_ms();
    enrich_existence(env, &mut proposals).await;
    let enrich_ms = now_ms().saturating_sub(enrich_started);
    let total_ms = now_ms().saturating_sub(started);

    console_log!(
        "explain done colo={colo} source={source} llm_ms={llm_ms} azure_ms={azure_ms} enrich_ms={enrich_ms} total_ms={total_ms} parse_ok={parse_ok} had_think={had_think} text_len={} proposals={} {ai_shape}",
        text.len(),
        proposals.len()
    );

    crate::json_response(
        200,
        &ExplainResponse {
            explanation_zh,
            lexicon_zh,
            azure_literals,
            alternatives,
            proposals,
            model,
            source: source.to_string(),
            timings: ExplainTimings { llm_ms, azure_ms },
        },
    )
}
