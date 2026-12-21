/// Wikimedia requires a descriptive User-Agent with contact info; bare Worker
/// fetches are rejected with HTTP 403.
/// https://foundation.wikimedia.org/wiki/Policy:Wikimedia_Foundation_User-Agent_Policy
const WIKTIONARY_USER_AGENT: &str =
    "api-zhongli/1.0 (https://zhongli.dev; germanysoftwareengineer@gmail.com)";

async fn fetch_wiktionary(url: &str) -> Result<Response> {
    let headers = Headers::new();
    headers.set("User-Agent", WIKTIONARY_USER_AGENT)?;
    headers.set("Accept", "application/json")?;
    let request = Request::new_with_init(
        url,
        RequestInit::new()
            .with_method(Method::Get)
            .with_headers(headers),
    )?;
    Fetch::Request(request).send().await
}

async fn wiktionary_proxy(req: &Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let lemma = url
        .query_pairs()
        .find(|(k, _)| k == "lemma")
        .map(|(_, v)| v.to_string())
        .unwrap_or_default();
    let lang = url
        .query_pairs()
        .find(|(k, _)| k == "lang")
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| "de".into());
    let want_candidates = url
        .query_pairs()
        .any(|(k, v)| k == "candidates" && (v == "1" || v == "true"));

    if lemma.trim().is_empty() {
        return json_err(400, "lemma required");
    }

    let clean = lemma.replace('/', "");
    let encoded = urlencoding_encode(&clean);
    let wiki_lang = match lang.as_str() {
        "de" => "de",
        "en" => "en",
        "ja" => "ja",
        _ => "en",
    };

    // Definitions from language-specific Wiktionary REST (when available).
    let def_url =
        format!("https://{wiki_lang}.wiktionary.org/api/rest_v1/page/definition/{encoded}");
    let en_def_url = format!("https://en.wiktionary.org/api/rest_v1/page/definition/{encoded}");

    let mut definitions = Value::Null;
    let mut examples: Vec<String> = Vec::new();
    let mut audio: Vec<String> = Vec::new();

    if let Ok(mut resp) = fetch_wiktionary(&def_url).await {
        if resp.status_code() >= 200 && resp.status_code() < 300 {
            if let Ok(body) = resp.json::<Value>().await {
                definitions = body.clone();
                collect_examples_and_audio(&body, &mut examples, &mut audio);
            }
        }
    }

    // Also try English Wiktionary for glosses of foreign lemmas.
    let mut en_definitions = Value::Null;
    if wiki_lang != "en" {
        if let Ok(mut resp) = fetch_wiktionary(&en_def_url).await {
            if resp.status_code() >= 200 && resp.status_code() < 300 {
                if let Ok(body) = resp.json::<Value>().await {
                    en_definitions = body.clone();
                    collect_examples_and_audio(&body, &mut examples, &mut audio);
                }
            }
        }
    }

    let mut candidates: Vec<Value> = Vec::new();
    if want_candidates {
        let is_admin = require_admin(env, req).is_ok();
        if is_admin {
            // MediaWiki search on English Wiktionary for candidate EN lemmas.
            let search_url = format!(
                "https://en.wiktionary.org/w/api.php?action=query&list=search&srsearch={encoded}&srlimit=8&format=json"
            );
            if let Ok(mut resp) = fetch_wiktionary(&search_url).await {
                if let Ok(body) = resp.json::<Value>().await {
                    if let Some(arr) = body.pointer("/query/search").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(title) = item.get("title").and_then(|t| t.as_str()) {
                                // Skip non-main namespace and the German lemma itself when identical.
                                if title.contains(':') {
                                    continue;
                                }
                                candidates.push(json!({
                                    "lemma": title,
                                    "language": "en",
                                    "source": "wiktionary_search",
                                }));
                            }
                        }
                    }
                }
            }
            // Extract short gloss-like strings from EN definitions as soft candidates.
            extract_gloss_candidates(&en_definitions, &mut candidates);
            extract_gloss_candidates(&definitions, &mut candidates);
        }
    }

    crate::json_response(
        200,
        &json!({
            "lemma": lemma,
            "language": lang,
            "definitions": definitions,
            "en_definitions": en_definitions,
            "examples": examples,
            "audio": audio,
            "candidates": candidates,
        }),
    )
}

fn urlencoding_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn collect_examples_and_audio(body: &Value, examples: &mut Vec<String>, audio: &mut Vec<String>) {
    fn walk(v: &Value, examples: &mut Vec<String>, audio: &mut Vec<String>) {
        match v {
            Value::Object(map) => {
                if let Some(Value::String(ex)) = map.get("example") {
                    if examples.len() < 12 {
                        examples.push(ex.clone());
                    }
                }
                if let Some(Value::Array(arr)) = map.get("examples") {
                    for item in arr {
                        if let Value::String(ex) = item {
                            if examples.len() < 12 {
                                examples.push(ex.clone());
                            }
                        }
                    }
                }
                if let Some(Value::String(url)) = map.get("url") {
                    if url.contains(".ogg")
                        || url.contains(".mp3")
                        || url.contains("upload.wikimedia")
                    {
                        if audio.len() < 6 {
                            audio.push(url.clone());
                        }
                    }
                }
                for val in map.values() {
                    walk(val, examples, audio);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, examples, audio);
                }
            }
            _ => {}
        }
    }
    walk(body, examples, audio);
}

fn extract_gloss_candidates(body: &Value, candidates: &mut Vec<Value>) {
    fn walk(v: &Value, candidates: &mut Vec<Value>) {
        match v {
            Value::Object(map) => {
                if let Some(Value::String(def)) = map.get("definition") {
                    // Pull simple English-looking tokens from definition HTML/text.
                    let plain = strip_tags(def);
                    for part in plain.split(&[':', ';', ',', '('][..]) {
                        let t = part.trim();
                        if t.len() >= 2
                            && t.len() <= 40
                            && t.chars()
                                .all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '-')
                            && t.chars().any(|c| c.is_ascii_alphabetic())
                        {
                            let lemma = t.trim().to_string();
                            if !candidates.iter().any(|c| c["lemma"] == lemma)
                                && candidates.len() < 16
                            {
                                candidates.push(json!({
                                    "lemma": lemma,
                                    "language": "en",
                                    "source": "wiktionary_gloss",
                                }));
                            }
                        }
                    }
                }
                for val in map.values() {
                    walk(val, candidates);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, candidates);
                }
            }
            _ => {}
        }
    }
    walk(body, candidates);
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}
