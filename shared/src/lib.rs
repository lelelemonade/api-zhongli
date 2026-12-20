use serde::{Deserialize, Serialize};

/// Short-lived object-storage credentials returned to the browser.
/// Field names match the existing frontend (`s3Service.ts`) contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    /// ISO-8601 / RFC3339 timestamp the frontend parses with `new Date(...)`.
    pub expiration: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub error: String,
}

/// Paths accepted for the public (read) credentials endpoint.
/// `/Prod/...` kept for older clients that mirrored API Gateway stage paths.
pub fn is_credentials_path(path: &str) -> bool {
    matches!(
        path,
        "/api-zhongli" | "/Prod/api-zhongli" | "/api-zhongli/" | "/Prod/api-zhongli/"
    )
}

/// Authenticated write-credentials paths (Cloudflare Worker).
pub fn is_write_credentials_path(path: &str) -> bool {
    matches!(
        path,
        "/write"
            | "/write/"
            | "/api-zhongli/write"
            | "/api-zhongli/write/"
            | "/Prod/api-zhongli/write"
            | "/Prod/api-zhongli/write/"
    )
}

pub fn is_auth_assertion_options_path(path: &str) -> bool {
    matches!(
        path,
        "/auth/assertion-options" | "/auth/assertion-options/"
    )
}

pub fn is_auth_verify_path(path: &str) -> bool {
    matches!(path, "/auth/verify" | "/auth/verify/")
}

pub fn is_auth_register_path(path: &str) -> bool {
    matches!(path, "/auth/register" | "/auth/register/")
}

pub fn is_auth_session_path(path: &str) -> bool {
    matches!(path, "/auth/session" | "/auth/session/")
}

/// Languages vocabulary API (D1-backed).
pub fn is_languages_path(path: &str) -> bool {
    path == "/languages"
        || path == "/languages/"
        || path.starts_with("/languages/")
}

/// Admin free-tier usage snapshot (Azure + Cloudflare).
pub fn is_usage_path(path: &str) -> bool {
    matches!(path, "/usage" | "/usage/")
}

/// Passkey-gated personal finance API (D1 + R2 statements).
pub fn is_finance_path(path: &str) -> bool {
    path == "/finance" || path == "/finance/" || path.starts_with("/finance/")
}

pub const CORS_ALLOW_ORIGIN: &str = "*";
pub const CORS_ALLOW_METHODS: &str = "GET, POST, PATCH, DELETE, OPTIONS";
pub const CORS_ALLOW_HEADERS: &str = "Content-Type, Authorization";
