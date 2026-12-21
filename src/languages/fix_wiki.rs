struct FormOfHit {
    lemma: String,
    label: String,
}

fn percent_decode_basic(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn extract_form_of_lemma_from_html(html: &str) -> Option<String> {
    let marker = "form-of-definition-link";
    let idx = html.find(marker)?;
    let rest = &html[idx..];
    let href_marker = "href=\"/wiki/";
    let h = rest.find(href_marker)?;
    let start = h + href_marker.len();
    let end = rest[start..].find('"').map(|n| start + n)?;
    let mut title = rest[start..end].to_string();
    if let Some((base, _)) = title.split_once('#') {
        title = base.to_string();
    }
    title = percent_decode_basic(&title).replace('_', " ");
    let title = title.trim().to_string();
    if title.is_empty() || title.contains(':') {
        return None;
    }
    Some(title)
}

/// Wiktionary "form of" definitions (e.g. pictured → picture).
fn extract_wiki_form_of(definitions: &Value, word_lang: &str) -> Option<FormOfHit> {
    let root = definitions.as_object()?;
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            let Some(defs) = section.get("definitions").and_then(|v| v.as_array()) else {
                continue;
            };
            for def in defs {
                let Some(html) = def.get("definition").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !html.contains("form-of-definition") {
                    continue;
                }
                let Some(lemma) = extract_form_of_lemma_from_html(html) else {
                    continue;
                };
                let label = strip_tags(html)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if label.is_empty() {
                    continue;
                }
                return Some(FormOfHit { lemma, label });
            }
        }
    }
    None
}

async fn resolve_canonical_lemma(
    language: &str,
    lemma: &str,
    wiki_defs: &Value,
    en_defs: &Value,
) -> Option<FormOfHit> {
    if let Some(hit) = extract_wiki_form_of(wiki_defs, language)
        .or_else(|| extract_wiki_form_of(en_defs, language))
    {
        if normalize_lemma_search(&hit.lemma) != normalize_lemma_search(lemma) {
            return Some(hit);
        }
    }
    if language == "de" {
        let (dwds_lemma, _) = dwds_lemma_and_pos(lemma).await;
        if let Some(canonical) = dwds_lemma {
            if normalize_lemma_search(&canonical) != normalize_lemma_search(lemma) {
                return Some(FormOfHit {
                    lemma: canonical,
                    label: String::new(),
                });
            }
        }
    }
    None
}

async fn fetch_wiktionary_definition_bodies(lemma: &str, lang: &str) -> (Value, Value) {
    let encoded = urlencoding_encode(lemma);
    let wiki_lang = match lang {
        "de" => "de",
        "en" => "en",
        "ja" => "ja",
        _ => "en",
    };
    let def_url =
        format!("https://{wiki_lang}.wiktionary.org/api/rest_v1/page/definition/{encoded}");
    let en_def_url = format!("https://en.wiktionary.org/api/rest_v1/page/definition/{encoded}");

    let mut definitions = Value::Null;
    if let Ok(mut resp) = fetch_wiktionary(&def_url).await {
        if resp.status_code() >= 200 && resp.status_code() < 300 {
            if let Ok(body) = resp.json::<Value>().await {
                definitions = body;
            }
        }
    }
    let mut en_definitions = Value::Null;
    if wiki_lang != "en" {
        if let Ok(mut resp) = fetch_wiktionary(&en_def_url).await {
            if resp.status_code() >= 200 && resp.status_code() < 300 {
                if let Ok(body) = resp.json::<Value>().await {
                    en_definitions = body;
                }
            }
        }
    } else {
        en_definitions = definitions.clone();
    }
    (definitions, en_definitions)
}

fn map_wiktionary_pos(raw: &str) -> Option<&'static str> {
    let t = raw.trim().to_ascii_lowercase();
    if t.contains("adverb") {
        Some("adverb")
    } else if t.contains("verb") {
        Some("verb")
    } else if t.contains("noun") || t.contains("substantiv") {
        Some("noun")
    } else if t.contains("adjective") || t.contains("adjektiv") {
        Some("adjective")
    } else {
        None
    }
}

fn wiki_key_matches(key: &str, word_lang: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    match word_lang {
        "de" => k == "de" || k.starts_with("german") || k.starts_with("deutsch"),
        "en" => k == "en" || k.starts_with("english"),
        "ja" => k == "ja" || k.starts_with("japanese") || k.contains("日本語"),
        _ => false,
    }
}

fn section_matches_language(section: &Value, word_lang: &str, map_key: &str) -> bool {
    if wiki_key_matches(map_key, word_lang) {
        return true;
    }
    let Some(lang) = section.get("language").and_then(|v| v.as_str()) else {
        return false;
    };
    wiki_key_matches(lang, word_lang)
}

fn extract_wiki_pos(definitions: &Value, word_lang: &str) -> Option<String> {
    let root = definitions.as_object()?;
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            if let Some(pos) = section
                .get("partOfSpeech")
                .and_then(|v| v.as_str())
                .and_then(map_wiktionary_pos)
            {
                return Some(pos.to_string());
            }
        }
    }
    None
}

fn extract_wiki_english_glosses(definitions: &Value, word_lang: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(root) = definitions.as_object() else {
        return out;
    };
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            let Some(defs) = section.get("definitions").and_then(|v| v.as_array()) else {
                continue;
            };
            for def in defs {
                let Some(html) = def.get("definition").and_then(|v| v.as_str()) else {
                    continue;
                };
                let plain = strip_tags(html)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if plain.is_empty() || looks_like_chinese(&plain) {
                    continue;
                }
                // Prefer short gloss tokens when the definition is "even, actually, in fact".
                for part in plain.split(&[';', ';', '('][..]) {
                    let t = part.trim().trim_matches(|c: char| c == ')' || c == '.');
                    if t.len() >= 2 && t.len() <= 48 && !out.iter().any(|x| x == t) {
                        out.push(t.to_string());
                    }
                }
                if out.len() >= 8 {
                    return out;
                }
            }
        }
    }
    out
}

/// Read-only Wiktionary preview for `/languages/words/propose` (same caps as fix).
async fn build_senses_preview(
    env: &Env,
    language: &str,
    _lemma: &str,
    explanations_zh: &[String],
    wiki_defs: &Value,
    en_defs: &Value,
) -> Vec<Value> {
    let azure_from = match language {
        "de" | "en" | "ja" => language,
        _ => "de",
    };

    let mut zh_glosses: Vec<String> = explanations_zh
        .iter()
        .cloned()
        .filter(|g| !g.trim().is_empty())
        .take(5)
        .collect();
    if zh_glosses.is_empty() {
        let en_glosses = extract_wiki_english_glosses(en_defs, language);
        for gloss in en_glosses.into_iter().take(4) {
            if let Some(zh) = azure_translate_one(env, "en", "zh-Hans", &gloss).await {
                if !zh.is_empty() && !zh_glosses.iter().any(|g| g == &zh) {
                    zh_glosses.push(zh);
                }
            }
        }
    }

    let mut examples = extract_wiki_examples(wiki_defs, language);
    if examples.is_empty() {
        examples = extract_wiki_examples(en_defs, language);
    }
    examples.truncate(6);

    let mut preview_examples: Vec<Value> = Vec::new();
    for (sentence, maybe_tr) in examples {
        let sentence = strip_tags(&sentence)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if sentence.is_empty() {
            continue;
        }
        let translation_zh = if let Some(tr) = maybe_tr {
            let plain = strip_tags(&tr)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if looks_like_chinese(&plain) {
                Some(plain)
            } else {
                azure_translate_one(env, azure_from, "zh-Hans", &sentence)
                    .await
                    .or(Some(plain))
            }
        } else {
            azure_translate_one(env, azure_from, "zh-Hans", &sentence).await
        };
        preview_examples.push(json!({
            "sentence": sentence,
            "translation_zh": translation_zh,
        }));
    }

    if zh_glosses.is_empty() && preview_examples.is_empty() {
        return Vec::new();
    }

    let mut senses: Vec<Value> = zh_glosses
        .into_iter()
        .map(|g| {
            json!({
                "glosses_zh": [g],
                "examples": [],
            })
        })
        .collect();
    if senses.is_empty() {
        senses.push(json!({
            "glosses_zh": [],
            "examples": [],
        }));
    }
    if let Some(first) = senses.first_mut() {
        if let Some(obj) = first.as_object_mut() {
            obj.insert("examples".into(), Value::Array(preview_examples));
        }
    }
    senses
}

fn extract_wiki_examples(definitions: &Value, word_lang: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let Some(root) = definitions.as_object() else {
        return out;
    };
    for (key, sections) in root {
        let Some(arr) = sections.as_array() else {
            continue;
        };
        for section in arr {
            if !section_matches_language(section, word_lang, key) {
                continue;
            }
            let Some(defs) = section.get("definitions").and_then(|v| v.as_array()) else {
                continue;
            };
            for def in defs {
                if let Some(parsed) = def.get("parsedExamples").and_then(|v| v.as_array()) {
                    for item in parsed {
                        let Some(ex) = item.get("example").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let dedupe = strip_tags(ex).to_ascii_lowercase();
                        if dedupe.is_empty() || !seen.insert(dedupe) {
                            continue;
                        }
                        let tr = item
                            .get("translation")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        out.push((ex.to_string(), tr));
                    }
                }
                if let Some(examples) = def.get("examples").and_then(|v| v.as_array()) {
                    for item in examples {
                        if let Some(ex) = item.as_str() {
                            let dedupe = strip_tags(ex).to_ascii_lowercase();
                            if dedupe.is_empty() || !seen.insert(dedupe) {
                                continue;
                            }
                            out.push((ex.to_string(), None));
                        }
                    }
                }
            }
        }
    }
    out
}

fn looks_like_chinese(text: &str) -> bool {
    let mut han = 0usize;
    let mut letters = 0usize;
    for c in text.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&c) {
            han += 1;
        } else if c.is_ascii_alphabetic() {
            letters += 1;
        }
    }
    han > 0 && han >= letters
}

async fn wiktionary_en_search_candidate(clean_lemma: &str, original_lemma: &str) -> Option<String> {
    let encoded = urlencoding_encode(clean_lemma);
    let search_url = format!(
        "https://en.wiktionary.org/w/api.php?action=query&list=search&srsearch={encoded}&srlimit=6&format=json"
    );
    let body = fetch_json_get(&search_url).await?;
    let arr = body.pointer("/query/search")?.as_array()?;
    for item in arr {
        let title = item.get("title")?.as_str()?;
        if title.contains(':') {
            continue;
        }
        if normalize_lemma_search(title) == normalize_lemma_search(original_lemma) {
            continue;
        }
        return Some(title.to_string());
    }
    None
}
