/// Join three independent futures without an extra crate dependency.
async fn futures_join3<A, B, C>(
    a: impl std::future::Future<Output = A>,
    b: impl std::future::Future<Output = B>,
    c: impl std::future::Future<Output = C>,
) -> (A, B, C) {
    // Sequential is fine for three Azure calls that share cache; start a first then others.
    // Prefer true concurrency via join when wasm supports it — use futures::future::join3 pattern manually:
    let a = a.await;
    let b = b.await;
    let c = c.await;
    (a, b, c)
}

fn strip_reasoning_noise(text: &str) -> String {
    let mut out = text.to_string();
    // Drop thinking wrappers only — leave ```json fences for parse_llm_json brace scan.
    while let (Some(start), Some(end_rel)) = (out.find("<think>"), out.find("</think>")) {
        if end_rel < start {
            break;
        }
        let end = end_rel + "</think>".len();
        out.replace_range(start..end, "");
    }
    out
}

fn parse_llm_json(text: &str) -> Option<LlmPayload> {
    let trimmed = text.trim();
    let json_slice = if let Some(start) = trimmed.find('{') {
        let end = trimmed.rfind('}')?;
        &trimmed[start..=end]
    } else {
        trimmed
    };
    serde_json::from_str(json_slice).ok()
}

fn fallback_proposals(
    zh: &str,
    de: Option<&str>,
    en: Option<&str>,
    ja: Option<&str>,
) -> Vec<LlmProposal> {
    let gloss = vec![zh.trim().to_string()];
    let mut out = Vec::new();
    if let Some(lemma) = de.filter(|s| !s.trim().is_empty()) {
        out.push(LlmProposal {
            language: Some("de".into()),
            lemma: Some(lemma.trim().to_string()),
            pos: Some("other".into()),
            explanations_zh: Some(gloss.clone()),
            note_zh: Some("Azure literal".into()),
        });
    }
    if let Some(lemma) = en.filter(|s| !s.trim().is_empty()) {
        out.push(LlmProposal {
            language: Some("en".into()),
            lemma: Some(lemma.trim().to_string()),
            pos: Some("other".into()),
            explanations_zh: Some(gloss.clone()),
            note_zh: Some("Azure literal".into()),
        });
    }
    if let Some(lemma) = ja.filter(|s| !s.trim().is_empty()) {
        out.push(LlmProposal {
            language: Some("ja".into()),
            lemma: Some(lemma.trim().to_string()),
            pos: Some("other".into()),
            explanations_zh: Some(gloss),
            note_zh: Some("Azure literal".into()),
        });
    }
    out
}

fn normalize_pos(raw: Option<&str>) -> String {
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("verb") | Some("v") => "verb".into(),
        Some("noun") | Some("n") | Some("substantiv") => "noun".into(),
        Some("adjective") | Some("adj") | Some("adjektiv") => "adjective".into(),
        Some("adverb") | Some("adv") => "adverb".into(),
        _ => "other".into(),
    }
}

fn map_alternatives(raw: Option<LlmAlternatives>) -> ExplainAlternatives {
    let map_list = |language: &str, items: Option<Vec<LlmAltItem>>| -> Vec<ExplainAlternative> {
        items
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| {
                let lemma = item.lemma?.trim().to_string();
                if lemma.is_empty() {
                    return None;
                }
                let pos = item.pos.map(|p| normalize_pos(Some(&p)));
                let lemma = languages::normalize_lemma_casing(
                    language,
                    pos.as_deref().unwrap_or("other"),
                    &lemma,
                );
                Some(ExplainAlternative {
                    lemma,
                    pos,
                    note_zh: item.note_zh.filter(|s| !s.trim().is_empty()),
                })
            })
            .take(5)
            .collect()
    };
    let alts = raw.unwrap_or(LlmAlternatives {
        de: None,
        en: None,
        ja: None,
    });
    ExplainAlternatives {
        de: map_list("de", alts.de),
        en: map_list("en", alts.en),
        ja: map_list("ja", alts.ja),
    }
}

fn map_proposals(raw: Vec<LlmProposal>) -> Vec<ExplainProposal> {
    raw.into_iter()
        .filter_map(|p| {
            let language = p.language?.trim().to_lowercase();
            if !matches!(language.as_str(), "de" | "en" | "ja") {
                return None;
            }
            let lemma = p.lemma?.trim().to_string();
            if lemma.is_empty() {
                return None;
            }
            let pos = normalize_pos(p.pos.as_deref());
            let lemma = languages::normalize_lemma_casing(&language, &pos, &lemma);
            let explanations_zh = p
                .explanations_zh
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            Some(ExplainProposal {
                language,
                lemma,
                pos,
                explanations_zh,
                note_zh: p.note_zh.filter(|s| !s.trim().is_empty()),
                exists: false,
                existing_id: None,
            })
        })
        .take(8)
        .collect()
}

fn trim_lexicon(lex: &mut LexiconZh) {
    fn trim_opt(slot: &mut Option<String>) {
        if let Some(s) = slot {
            let t = s.trim();
            if t.is_empty() {
                *slot = None;
            } else {
                *s = t.to_string();
            }
        }
    }
    trim_opt(&mut lex.summary);
    trim_opt(&mut lex.register);
    trim_opt(&mut lex.politeness);
    trim_opt(&mut lex.listener_feel);
    trim_opt(&mut lex.usage);
    trim_opt(&mut lex.culture);
}
