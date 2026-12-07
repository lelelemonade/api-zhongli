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

/// Paths accepted by both backends for the credentials endpoint.
pub fn is_credentials_path(path: &str) -> bool {
    matches!(
        path,
        "/api-zhongli" | "/Prod/api-zhongli" | "/api-zhongli/" | "/Prod/api-zhongli/"
    )
}

pub const CORS_ALLOW_ORIGIN: &str = "*";
pub const CORS_ALLOW_METHODS: &str = "POST, OPTIONS";
pub const CORS_ALLOW_HEADERS: &str = "Content-Type";
