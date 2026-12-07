use api_zhongli_shared::{
    is_credentials_path, ErrorResponse, ObjectCredentials, CORS_ALLOW_HEADERS, CORS_ALLOW_METHODS,
    CORS_ALLOW_ORIGIN,
};
use chrono::{Duration, Utc};
use serde::Deserialize;
use worker::*;

const DEFAULT_TTL_SECONDS: i64 = 3600;

/// Paths for the CF Worker, including `/` for https://api.zhongli.dev/
fn is_worker_credentials_path(path: &str) -> bool {
    is_credentials_path(path) || path == "/" || path.is_empty()
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let method = req.method();
    let path = req.path();

    match (method.clone(), is_worker_credentials_path(&path)) {
        (Method::Options, true) => cors_preflight(),
        (Method::Post, true) => match issue_r2_temp_credentials(&env).await {
            Ok(creds) => json_response(200, &creds),
            Err(err) => {
                console_error!("failed to mint R2 temp credentials: {err}");
                json_response(
                    500,
                    &ErrorResponse {
                        error: err.to_string(),
                    },
                )
            }
        },
        _ => json_response(
            404,
            &ErrorResponse {
                error: format!("not found: {method:?} {path}"),
            },
        ),
    }
}

fn cors_preflight() -> Result<Response> {
    let mut headers = Headers::new();
    apply_cors(&mut headers)?;
    headers.set("Access-Control-Max-Age", "86400")?;
    Ok(Response::empty()?.with_status(204).with_headers(headers))
}

fn json_response<T: serde::Serialize>(status: u16, body: &T) -> Result<Response> {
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

async fn issue_r2_temp_credentials(env: &Env) -> std::result::Result<ObjectCredentials, String> {
    let account_id = env
        .secret("CLOUDFLARE_ACCOUNT_ID")
        .map_err(|_| "missing secret CLOUDFLARE_ACCOUNT_ID".to_string())?
        .to_string();
    let api_token = env
        .secret("CLOUDFLARE_API_TOKEN")
        .map_err(|_| "missing secret CLOUDFLARE_API_TOKEN".to_string())?
        .to_string();
    let parent_access_key_id = env
        .secret("R2_ACCESS_KEY_ID")
        .map_err(|_| "missing secret R2_ACCESS_KEY_ID".to_string())?
        .to_string();

    let bucket = env
        .var("R2_BUCKET")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| "storage-zhongli".to_string());
    let prefix = env
        .var("R2_PREFIX")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| "stickers/".to_string());
    let ttl_seconds = env
        .var("CREDENTIALS_TTL_SECONDS")
        .ok()
        .and_then(|v| v.to_string().parse::<i64>().ok())
        .unwrap_or(DEFAULT_TTL_SECONDS)
        .clamp(60, 604_800);

    let url = format!(
        "https://api.cloudflare.com/client/v4/accounts/{account_id}/r2/temp-access-credentials"
    );

    let body = serde_json::json!({
        "bucket": bucket,
        "parentAccessKeyId": parent_access_key_id,
        "permission": "object-read-write",
        "ttlSeconds": ttl_seconds,
        "prefixes": [prefix],
    });

    let headers = Headers::new();
    headers
        .set("Authorization", &format!("Bearer {api_token}"))
        .map_err(|e| e.to_string())?;
    headers
        .set("Content-Type", "application/json")
        .map_err(|e| e.to_string())?;

    let request = Request::new_with_init(
        &url,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(wasm_bindgen::JsValue::from_str(&body.to_string()))),
    )
    .map_err(|e| e.to_string())?;

    let mut response = Fetch::Request(request)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let status = response.status_code();
    let api: TempCredentialsApiResponse = response.json().await.map_err(|e| e.to_string())?;

    if !(200..300).contains(&status) || !api.success {
        let message = api
            .errors
            .into_iter()
            .map(|e| e.message)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(if message.is_empty() {
            format!("Cloudflare temp-credentials API failed with HTTP {status}")
        } else {
            format!("Cloudflare temp-credentials API failed ({status}): {message}")
        });
    }

    let result = api
        .result
        .ok_or_else(|| "Cloudflare temp-credentials API returned no result".to_string())?;

    let access_key_id = result
        .access_key_id
        .ok_or_else(|| "missing accessKeyId in temp-credentials result".to_string())?;
    let secret_access_key = result
        .secret_access_key
        .ok_or_else(|| "missing secretAccessKey in temp-credentials result".to_string())?;
    let session_token = result
        .session_token
        .ok_or_else(|| "missing sessionToken in temp-credentials result".to_string())?;

    let expiration = (Utc::now() + Duration::seconds(ttl_seconds)).to_rfc3339();

    Ok(ObjectCredentials {
        access_key_id,
        secret_access_key,
        session_token,
        expiration,
    })
}

#[derive(Debug, Deserialize)]
struct TempCredentialsApiResponse {
    success: bool,
    #[serde(default)]
    errors: Vec<ApiError>,
    result: Option<TempCredentialsResult>,
}

#[derive(Debug, Deserialize)]
struct ApiError {
    message: String,
}

#[derive(Debug, Deserialize)]
struct TempCredentialsResult {
    #[serde(rename = "accessKeyId")]
    access_key_id: Option<String>,
    #[serde(rename = "secretAccessKey")]
    secret_access_key: Option<String>,
    #[serde(rename = "sessionToken")]
    session_token: Option<String>,
}
