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
    extract_wiki_sense_bundles(definitions, word_lang)
        .into_iter()
        .flat_map(|b| b.examples)
        .collect()
}

struct WikiSenseBundle {
    pos: Option<String>,
    gloss_en: String,
    examples: Vec<(String, Option<String>)>,
}

/// One bundle per Wiktionary definition under matching language sections (multi-POS).
fn extract_wiki_sense_bundles(definitions: &Value, word_lang: &str) -> Vec<WikiSenseBundle> {
    let mut out = Vec::new();
    let mut seen_gloss = std::collections::HashSet::new();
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
            let pos = section
                .get("partOfSpeech")
                .and_then(|v| v.as_str())
                .and_then(map_wiktionary_pos)
                .map(str::to_string);
            let Some(defs) = section.get("definitions").and_then(|v| v.as_array()) else {
                continue;
            };
            for def in defs {
                let def_html = def
                    .get("definition")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                // Skip form-of rows; handled by lemma rewrite.
                if def_html.contains("form-of-definition") {
                    continue;
                }
                let gloss_en = strip_tags(def_html)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if gloss_en.to_ascii_lowercase().contains("form of ") {
                    continue;
                }
                let gloss_key = gloss_en.to_ascii_lowercase();
                if !gloss_key.is_empty() && !seen_gloss.insert(gloss_key) {
                    continue;
                }

                let mut examples = Vec::new();
                let mut seen_ex = std::collections::HashSet::new();
                if let Some(parsed) = def.get("parsedExamples").and_then(|v| v.as_array()) {
                    for item in parsed {
                        let Some(ex) = item.get("example").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let dedupe = strip_tags(ex).to_ascii_lowercase();
                        if dedupe.is_empty() || !seen_ex.insert(dedupe) {
                            continue;
                        }
                        let tr = item
                            .get("translation")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        examples.push((ex.to_string(), tr));
                    }
                }
                if let Some(arr) = def.get("examples").and_then(|v| v.as_array()) {
                    for item in arr {
                        if let Some(ex) = item.as_str() {
                            let dedupe = strip_tags(ex).to_ascii_lowercase();
                            if dedupe.is_empty() || !seen_ex.insert(dedupe) {
                                continue;
                            }
                            examples.push((ex.to_string(), None));
                        }
                    }
                }
                if gloss_en.is_empty() && examples.is_empty() {
                    continue;
                }
                out.push(WikiSenseBundle {
                    pos: pos.clone(),
                    gloss_en,
                    examples,
                });
                if out.len() >= 10 {
                    return out;
                }
            }
        }
    }
    out
}

async fn example_to_sense_in(
    env: &Env,
    azure_from: &str,
    sentence_raw: &str,
    maybe_tr: Option<String>,
) -> Option<SenseExampleIn> {
    let sentence = strip_tags(sentence_raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if sentence.is_empty() {
        return None;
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
    Some(SenseExampleIn {
        sentence,
        translation_zh,
    })
}

/// Build structured senses: prefer Wiktionary definition bundles (multi-POS + per-sense examples).
async fn build_enriched_senses(
    env: &Env,
    azure_from: &str,
    azure_zh: &[String],
    bundles: &[WikiSenseBundle],
    primary_pos: &str,
) -> Vec<SenseIn> {
    let multi_pos = {
        let mut set = std::collections::HashSet::new();
        for b in bundles {
            if let Some(p) = &b.pos {
                set.insert(p.as_str());
            }
        }
        set.len() > 1
    };

    let mut senses: Vec<SenseIn> = Vec::new();
    let mut total_examples = 0usize;

    if !bundles.is_empty() {
        for (i, bundle) in bundles.iter().enumerate() {
            if senses.len() >= 8 {
                break;
            }
            let mut glosses_zh: Vec<String> = Vec::new();
            if !bundle.gloss_en.is_empty() {
                // Prefer matching Azure gloss by index when available.
                if let Some(zh) = azure_zh.get(i).cloned() {
                    glosses_zh.push(zh);
                } else if let Some(zh) =
                    azure_translate_one(env, "en", "zh-Hans", &bundle.gloss_en).await
                {
                    if !zh.is_empty() {
                        glosses_zh.push(zh);
                    }
                }
            }
            if glosses_zh.is_empty() {
                if let Some(zh) = azure_zh.get(i).cloned() {
                    glosses_zh.push(zh);
                }
            }

            let mut examples: Vec<SenseExampleIn> = Vec::new();
            for (sentence, tr) in bundle.examples.iter().take(3) {
                if total_examples >= 12 {
                    break;
                }
                if let Some(ex) =
                    example_to_sense_in(env, azure_from, sentence, tr.clone()).await
                {
                    examples.push(ex);
                    total_examples += 1;
                }
            }

            if glosses_zh.is_empty() && examples.is_empty() {
                continue;
            }

            let notes = match &bundle.pos {
                Some(p) if multi_pos || p != primary_pos => Some(p.clone()),
                _ => None,
            };
            senses.push(SenseIn {
                glosses_zh,
                notes,
                examples: if examples.is_empty() {
                    None
                } else {
                    Some(examples)
                },
            });
        }
    }

    // If Wiktionary yielded nothing useful, fall back to Azure ZH + pooled examples.
    if senses.is_empty() && !azure_zh.is_empty() {
        let pooled = extract_wiki_examples_flat_from_bundles(bundles);
        let mut remaining = pooled;
        for (i, g) in azure_zh.iter().take(5).enumerate() {
            let mut examples: Vec<SenseExampleIn> = Vec::new();
            if i == 0 {
                while examples.len() < 4 && total_examples < 12 {
                    let Some((sentence, tr)) = remaining.pop() else {
                        break;
                    };
                    if let Some(ex) = example_to_sense_in(env, azure_from, &sentence, tr).await {
                        examples.push(ex);
                        total_examples += 1;
                    }
                }
            }
            senses.push(SenseIn {
                glosses_zh: vec![g.clone()],
                notes: None,
                examples: if examples.is_empty() {
                    None
                } else {
                    Some(examples)
                },
            });
        }
    }

    // Attach leftover examples to the first sense when senses exist but lack examples.
    if let Some(first) = senses.first_mut() {
        let has_ex = first
            .examples
            .as_ref()
            .map(|e| !e.is_empty())
            .unwrap_or(false);
        if !has_ex {
            let mut examples: Vec<SenseExampleIn> = Vec::new();
            for bundle in bundles {
                for (sentence, tr) in &bundle.examples {
                    if examples.len() >= 4 || total_examples >= 12 {
                        break;
                    }
                    if let Some(ex) =
                        example_to_sense_in(env, azure_from, sentence, tr.clone()).await
                    {
                        examples.push(ex);
                        total_examples += 1;
                    }
                }
            }
            if !examples.is_empty() {
                first.examples = Some(examples);
            }
        }
    }

    senses
}

fn extract_wiki_examples_flat_from_bundles(
    bundles: &[WikiSenseBundle],
) -> Vec<(String, Option<String>)> {
    bundles
        .iter()
        .flat_map(|b| b.examples.iter().cloned())
        .collect()
}

struct DeVerbForms {
    praesens_3sg: Option<String>,
    praeteritum: Option<String>,
    participle_ii: Option<String>,
    hilfsverb: Option<String>,
    konjunktiv_ii: Option<String>,
}

fn wikitext_template_field(wikitext: &str, field: &str) -> Option<String> {
    let token = format!("{field}=");
    let rest = wikitext.split(&token).nth(1)?;
    let raw = rest
        .split(|c: char| c == '|' || c == '}' || c == '\n')
        .next()
        .unwrap_or("")
        .trim();
    if raw.is_empty() || raw == "—" || raw == "-" || raw.contains("{{") {
        return None;
    }
    Some(raw.to_string())
}

async fn fetch_de_wiktionary_verb_forms(lemma: &str) -> DeVerbForms {
    let encoded = urlencoding_encode(&lemma.replace('/', ""));
    let url = format!(
        "https://de.wiktionary.org/w/api.php?action=parse&page={encoded}&prop=wikitext&format=json&redirects=1"
    );
    let empty = DeVerbForms {
        praesens_3sg: None,
        praeteritum: None,
        participle_ii: None,
        hilfsverb: None,
        konjunktiv_ii: None,
    };
    let body = match fetch_json_get(&url).await {
        Some(v) => v,
        None => return empty,
    };
    let wikitext = body
        .pointer("/parse/wikitext/*")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !wikitext.contains("Deutsch Verb") && !wikitext.contains("Verb Übersicht") {
        // Still try common fields; some pages use slightly different template names.
    }
    DeVerbForms {
        praesens_3sg: wikitext_template_field(wikitext, "Präsens_er, sie, es")
            .or_else(|| wikitext_template_field(wikitext, "Präsens_er")),
        praeteritum: wikitext_template_field(wikitext, "Präteritum_ich"),
        participle_ii: wikitext_template_field(wikitext, "Partizip II"),
        hilfsverb: wikitext_template_field(wikitext, "Hilfsverb"),
        konjunktiv_ii: wikitext_template_field(wikitext, "Konjunktiv II_ich"),
    }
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
