mod auth;
mod credentials;
mod explain;
mod finance;
mod gemini;
mod languages;
mod shared;
mod usage;

use shared::{
    is_auth_assertion_options_path, is_auth_register_path, is_auth_session_path,
    is_auth_verify_path, is_credentials_path, is_finance_path, is_languages_path, is_usage_path,
    is_write_credentials_path, ErrorResponse, CORS_ALLOW_HEADERS, CORS_ALLOW_METHODS,
    CORS_ALLOW_ORIGIN,
};
use worker::*;

/// Paths for the CF Worker, including `/` for https://api.zhongli.dev/
fn is_worker_read_credentials_path(path: &str) -> bool {
    is_credentials_path(path) || path == "/" || path.is_empty()
}

/// Every minute: walk the words table by id cursor (up to 10 steps) and enrich rows below target version.
#[event(scheduled)]
async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    if let Err(err) = languages::run_scheduled_word_fix(&env).await {
        console_error!("scheduled word fix: {err}");
    }
}

#[event(fetch)]
async fn fetch(mut req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let method = req.method();
    let path = req.path();

    if method == Method::Options
        && (is_worker_read_credentials_path(&path)
            || is_write_credentials_path(&path)
            || is_auth_assertion_options_path(&path)
            || is_auth_verify_path(&path)
            || is_auth_session_path(&path)
            || is_auth_register_path(&path)
            || is_languages_path(&path)
            || is_finance_path(&path)
            || is_usage_path(&path))
    {
        return cors_preflight();
    }

    if is_languages_path(&path) {
        return languages::handle(req, env, &path, method).await;
    }

    if is_finance_path(&path) {
        return finance::handle(req, env, &path, method).await;
    }

    if is_usage_path(&path) && method == Method::Get {
        let authorization = req.headers().get("Authorization").ok().flatten();
        if let Err(err) = auth::validate_session_token(&env, authorization.as_deref()) {
            return json_response(401, &ErrorResponse { error: err });
        }
        return usage::handle_get(&env).await;
    }

    if is_auth_register_path(&path) && method == Method::Get {
        let mut headers = Headers::new();
        headers.set("Content-Type", "text/html; charset=utf-8")?;
        apply_cors(&mut headers)?;
        return Ok(Response::from_html(auth::register_page_html(&env))?.with_headers(headers));
    }

    if is_auth_assertion_options_path(&path) && method == Method::Get {
        return match auth::build_assertion_options(&env) {
            Ok(options) => json_response(200, &options),
            Err(err) => json_response(503, &ErrorResponse { error: err }),
        };
    }

    if is_auth_session_path(&path) && method == Method::Get {
        let authorization = req.headers().get("Authorization").ok().flatten();
        let status = auth::session_status(&env, authorization.as_deref());
        return json_response(200, &status);
    }

    if is_auth_verify_path(&path) && method == Method::Post {
        let body: auth::VerifyRequest = match req.json().await {
            Ok(body) => body,
            Err(_) => {
                return json_response(
                    400,
                    &ErrorResponse {
                        error: "invalid JSON body".to_string(),
                    },
                );
            }
        };
        return match auth::verify_assertion(&env, &body) {
            Ok(session) => json_response(200, &session),
            Err(err) => {
                console_error!("webauthn verify failed: {err}");
                json_response(401, &ErrorResponse { error: err })
            }
        };
    }

    if is_write_credentials_path(&path) && method == Method::Post {
        let authorization = req.headers().get("Authorization").ok().flatten();
        if let Err(err) = auth::validate_session_token(&env, authorization.as_deref()) {
            return json_response(401, &ErrorResponse { error: err });
        }
        return match credentials::issue_r2_temp_credentials(&env, "object-read-write").await {
            Ok(creds) => json_response(200, &creds),
            Err(err) => {
                console_error!("failed to mint R2 write credentials: {err}");
                json_response(500, &ErrorResponse { error: err })
            }
        };
    }

    if is_worker_read_credentials_path(&path) && method == Method::Post {
        return match credentials::issue_r2_temp_credentials(&env, "object-read-only").await {
            Ok(creds) => json_response(200, &creds),
            Err(err) => {
                console_error!("failed to mint R2 read credentials: {err}");
                json_response(500, &ErrorResponse { error: err })
            }
        };
    }

    json_response(
        404,
        &ErrorResponse {
            error: format!("not found: {method:?} {path}"),
        },
    )
}

fn cors_preflight() -> Result<Response> {
    let mut headers = Headers::new();
    apply_cors(&mut headers)?;
    headers.set("Access-Control-Max-Age", "86400")?;
    Ok(Response::empty()?.with_status(204).with_headers(headers))
}

pub(crate) fn json_response<T: serde::Serialize>(status: u16, body: &T) -> Result<Response> {
    let mut headers = Headers::new();
    headers.set("Content-Type", "application/json")?;
    apply_cors(&mut headers)?;
    Ok(Response::from_json(body)?
        .with_status(status)
        .with_headers(headers))
}

fn apply_cors(headers: &mut Headers) -> Result<()> {
    headers.set("Access-Control-Allow-Origin", CORS_ALLOW_ORIGIN)?;
    headers.set("Access-Control-Allow-Methods", CORS_ALLOW_METHODS)?;
    headers.set("Access-Control-Allow-Headers", CORS_ALLOW_HEADERS)?;
    Ok(())
}
