#[derive(Deserialize)]
struct ProposeWordBody {
    text: String,
    #[serde(default)]
    language: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct ExistingLemmaRow {
    id: String,
    language: String,
    lemma: String,
    pos: String,
}

const AZURE_DETECT_URL: &str =
    "https://api.cognitive.microsofttranslator.com/detect?api-version=3.0";

fn has_kana(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9D}'
        )
    })
}

fn study_language(code: &str) -> Option<&'static str> {
    match code {
        "de" => Some("de"),
        "en" => Some("en"),
        "ja" => Some("ja"),
        // Kanji-only Japanese lemmas are often detected as Chinese.
        "zh-Hans" | "zh-Hant" | "zh" | "lzh" => Some("ja"),
        other if other.starts_with("zh") => Some("ja"),
        _ => None,
    }
}

fn frequency_list_url(lang: &str) -> Option<&'static str> {
    match lang {
        "de" => Some(
            "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/de/de_50k.txt",
        ),
        "en" => Some(
            "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/en/en_50k.txt",
        ),
        "ja" => Some(
            "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/ja/ja_50k.txt",
        ),
        _ => None,
    }
}

fn frequency_rank_in_list(list: &str, lemma: &str) -> Option<i64> {
    let needle = normalize_lemma_search(lemma);
    if needle.is_empty() {
        return None;
    }
    let mut rank = 0i64;
    for line in list.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let word = match line.rsplit_once(|c: char| c.is_whitespace()) {
            Some((word, count))
                if !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()) =>
            {
                word.trim()
            }
            _ => line,
        };
        if word.is_empty() {
            continue;
        }
        rank += 1;
        if normalize_lemma_search(word) == needle {
            return Some(rank);
        }
    }
    None
}

fn tidy_foreign_lemma(raw: &str) -> Option<String> {
    let s = raw
        .trim()
        .trim_matches(|c: char| c == '"' || c == '「' || c == '」' || c == '『' || c == '』');
    if s.is_empty() || s.chars().count() > 80 {
        return None;
    }
    Some(s.to_string())
}

async fn fetch_text_cached(url: &str) -> Option<String> {
    let cache = Cache::default();
    if let Ok(Some(mut hit)) = cache.get(url, true).await {
        if hit.status_code() == 200 {
            if let Ok(text) = hit.text().await {
                if !text.is_empty() && text.len() <= 2_000_000 {
                    return Some(text);
                }
            }
        }
    }

    let headers = Headers::new();
    let _ = headers.set("User-Agent", WIKTIONARY_USER_AGENT);
    let _ = headers.set("Accept", "text/plain");
    let request = Request::new_with_init(
        url,
        RequestInit::new()
            .with_method(Method::Get)
            .with_headers(headers),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return None;
    }
    let text = resp.text().await.ok()?;
    if text.is_empty() || text.len() > 2_000_000 {
        return None;
    }
    if let Ok(mut cached) = Response::ok(text.clone()) {
        let _ = cached
            .headers_mut()
            .set("Cache-Control", "public, max-age=86400");
        let _ = cache.put(url, cached).await;
    }
    Some(text)
}

async fn frequency_rank_for(lang: &str, lemma: &str) -> Option<i64> {
    let url = frequency_list_url(lang)?;
    let list = fetch_text_cached(url).await?;
    frequency_rank_in_list(&list, lemma)
}

async fn dwds_lemma_and_pos(lemma: &str) -> (Option<String>, Option<String>) {
    let encoded = urlencoding_encode(lemma);
    let Some(snippet) =
        fetch_json_get(&format!("https://www.dwds.de/api/wb/snippet/?q={encoded}")).await
    else {
        return (None, None);
    };
    let Some(arr) = snippet.as_array() else {
        return (None, None);
    };
    let Some(best) = arr.iter().find(|item| {
        item.get("lemma")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }) else {
        return (None, None);
    };
    let dwds_lemma = best
        .get("lemma")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let pos = best
        .get("wortart")
        .and_then(|v| v.as_str())
        .and_then(map_dwds_pos)
        .map(str::to_string);
    (dwds_lemma, pos)
}

async fn dwds_frequency_class(lemma: &str) -> Option<String> {
    let encoded = urlencoding_encode(lemma);
    let freq = fetch_json_get(&format!("https://www.dwds.de/api/frequency/?q={encoded}")).await?;
    freq.get("frequency")
        .and_then(|v| v.as_i64())
        .map(|n| n.to_string())
}

/// Chinese glosses plus the Azure part-of-speech tag of the best hit, when the dictionary has one.
async fn chinese_glosses(env: &Env, from: &str, text: &str) -> (Vec<String>, Option<String>) {
    if let Some(hits) = azure_dictionary_lookup(env, from, "zh-Hans", text).await {
        let pos = hits.first().and_then(|hit| hit.2.clone());
        let glosses: Vec<String> = hits.into_iter().take(3).map(|hit| hit.0).collect();
        if !glosses.is_empty() {
            return (glosses, pos);
        }
    }
    if let Some(translated) = azure_translate_one(env, from, "zh-Hans", text).await {
        return (vec![translated], None);
    }
    (Vec::new(), None)
}

async fn foreign_lemma(env: &Env, from: &str, to: &str, text: &str) -> Option<String> {
    if let Some(hits) = azure_dictionary_lookup(env, from, to, text).await {
        if let Some((lemma, _, _)) = hits.into_iter().next() {
            if let Some(tidy) = tidy_foreign_lemma(&lemma) {
                return Some(tidy);
            }
        }
    }
    let translated = azure_translate_one(env, from, to, text).await?;
    tidy_foreign_lemma(&translated)
}

async fn propose_word(mut req: Request, env: &Env) -> Result<Response> {
    let body: ProposeWordBody = match req.json().await {
        Ok(b) => b,
        Err(_) => return json_err(400, "invalid JSON body"),
    };
    let text = body.text.trim();
    if text.is_empty() {
        return json_err(400, "text required");
    }
    if text.chars().count() > 80 {
        return json_err(400, "enter a single word or short phrase");
    }

    let language = if let Some(raw) = body
        .language
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match raw {
            "de" | "en" | "ja" => raw.to_string(),
            _ => return json_err(400, "language must be de, en, or ja"),
        }
    } else if has_kana(text) {
        "ja".to_string()
    } else {
        match azure_detect_language(env, text).await {
            Some(lang) => lang,
            None => {
                return json_err(
                    400,
                    "Could not tell which language this is. Choose German, English, or Japanese.",
                );
            }
        }
    };

    let mut lemma = text.to_string();
    let mut pos = "other".to_string();
    if language == "de" {
        let (dwds_lemma, dwds_pos) = dwds_lemma_and_pos(&lemma).await;
        if let Some(canonical) = dwds_lemma {
            lemma = canonical;
        }
        if let Some(dwds_pos) = dwds_pos {
            pos = dwds_pos;
        }
    }

    let (explanations_zh, azure_pos) = chinese_glosses(env, &language, &lemma).await;
    if pos == "other" {
        if let Some(tag) = azure_pos {
            pos = map_azure_pos(&tag).to_string();
        }
    }

    let (wiki_defs, en_defs) = fetch_wiktionary_definition_bodies(&lemma, &language).await;
    // Prefer Wiktionary POS when DWDS/Azure left the draft as "other".
    if pos == "other" {
        if let Some(wiki_pos) = extract_wiki_pos(&wiki_defs, &language)
            .or_else(|| extract_wiki_pos(&en_defs, &language))
        {
            pos = wiki_pos;
        }
    }

    lemma = normalize_lemma_casing(&language, &pos, &lemma);

    let frequency_rank = frequency_rank_for(&language, &lemma).await;

    let mut metadata = serde_json::Map::new();
    if language == "de" {
        if let Some(class) = dwds_frequency_class(&lemma).await {
            metadata.insert("dwds_frequency".to_string(), json!(class));
        }
        if pos == "noun" {
            let (gender, plural) = fetch_de_wiktionary_grammar(&lemma).await;
            if let Some(gender) = gender {
                metadata.insert("gender".to_string(), json!(gender));
            }
            if let Some(plural) = plural {
                metadata.insert("plural".to_string(), json!(plural));
            }
        }
    }

    let senses_preview =
        build_senses_preview(env, &language, &lemma, &explanations_zh, &wiki_defs, &en_defs)
            .await;

    let targets: &[&str] = match language.as_str() {
        "de" => &["en", "ja"],
        "en" => &["de", "ja"],
        "ja" => &["de", "en"],
        _ => &[],
    };
    let mut links: Vec<Value> = Vec::new();
    for to in targets {
        if let Some(foreign) = foreign_lemma(env, &language, to, &lemma).await {
            let foreign = normalize_lemma_casing(to, &pos, &foreign);
            links.push(json!({
                "language": to,
                "lemma": foreign,
                "pos": pos,
                "explanations_zh": explanations_zh.clone(),
            }));
        }
    }

    let database = db(env)?;
    let lemma_search = normalize_lemma_search(&lemma);
    let existing = database
        .prepare(
            "SELECT id, language, lemma, pos FROM words WHERE language = ? AND lemma_search = ?",
        )
        .bind(&[
            JsValue::from_str(&language),
            JsValue::from_str(&lemma_search),
        ])?
        .all()
        .await?
        .results::<ExistingLemmaRow>()?;

    crate::json_response(
        200,
        &json!({
            "language": language,
            "lemma": lemma,
            "pos": pos,
            "explanations_zh": explanations_zh,
            "frequency_rank": frequency_rank,
            "metadata": Value::Object(metadata),
            "links": links,
            "existing": existing,
            "senses_preview": senses_preview,
        }),
    )
}
