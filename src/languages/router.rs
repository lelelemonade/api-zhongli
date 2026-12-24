pub async fn handle(req: Request, env: Env, path: &str, method: Method) -> Result<Response> {
    let path = path.trim_end_matches('/');

    // CORS preflight handled by caller for /languages*

    if path == "/languages/stats" && method == Method::Get {
        return stats(&env).await;
    }

    if path == "/languages/words" && method == Method::Get {
        return list_words(&req, &env).await;
    }

    if path == "/languages/words" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return create_word(req, &env).await;
    }

    if path == "/languages/words/propose" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return propose_word(req, &env).await;
    }

    if path == "/languages/import" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return import_csv(req, &env).await;
    }

    if path == "/languages/frequency" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return apply_frequency_ranks(req, &env).await;
    }

    if path == "/languages/links" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return create_link(req, &env).await;
    }

    if path == "/languages/links" && method == Method::Delete {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return delete_link(req, &env).await;
    }

    if path == "/languages/wiktionary" && method == Method::Get {
        return wiktionary_proxy(&req, &env).await;
    }

    if path == "/languages/translate" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return translate_texts(req, &env).await;
    }

    if path == "/languages/explain/models" && method == Method::Get {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return crate::explain::list_explain_models(&env).await;
    }

    if path == "/languages/explain" && method == Method::Post {
        if let Err((code, err)) = require_admin(&env, &req) {
            return json_err(code, err);
        }
        return crate::explain::explain_word(req, &env).await;
    }

    if let Some(rest) = path.strip_prefix("/languages/words/") {
        if let Some(id) = rest.strip_suffix("/audit") {
            if !id.is_empty() && !id.contains('/') && method == Method::Get {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return audit_word(&env, id).await;
            }
        }
        if let Some(id) = rest.strip_suffix("/fix") {
            if !id.is_empty() && !id.contains('/') && method == Method::Post {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return fix_word_route(&env, id).await;
            }
        }
        if let Some(id) = rest.strip_suffix("/senses") {
            if !id.is_empty() && !id.contains('/') && method == Method::Put {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return put_word_senses(req, &env, id).await;
            }
        }
        if let Some(id) = rest.strip_suffix("/forms") {
            if !id.is_empty() && !id.contains('/') && method == Method::Put {
                if let Err((code, err)) = require_admin(&env, &req) {
                    return json_err(code, err);
                }
                return put_word_forms(req, &env, id).await;
            }
        }
        if !rest.is_empty() && !rest.contains('/') {
            match method {
                Method::Get => return get_word(&env, rest).await,
                Method::Patch => {
                    if let Err((code, err)) = require_admin(&env, &req) {
                        return json_err(code, err);
                    }
                    return patch_word(req, &env, rest).await;
                }
                _ => {}
            }
        }
    }

    json_err(404, format!("not found: {method:?} {path}"))
}
