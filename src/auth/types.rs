#[derive(Debug, Clone, Deserialize)]
pub struct StoredCredential {
    #[serde(rename = "credentialId")]
    pub credential_id: String,
    #[serde(rename = "publicKeyJwk")]
    pub public_key_jwk: PublicKeyJwk,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PublicKeyJwk {
    pub x: String,
    pub y: String,
}

#[derive(Debug, Serialize)]
pub struct AssertionOptions {
    pub challenge: String,
    #[serde(rename = "challengeToken")]
    pub challenge_token: String,
    #[serde(rename = "rpId")]
    pub rp_id: String,
    #[serde(rename = "allowCredentials")]
    pub allow_credentials: Vec<AllowCredential>,
    #[serde(rename = "userVerification")]
    pub user_verification: &'static str,
    #[serde(rename = "timeout")]
    pub timeout: u32,
}

#[derive(Debug, Serialize)]
pub struct AllowCredential {
    #[serde(rename = "type")]
    pub type_: &'static str,
    pub id: String,
    pub transports: Vec<&'static str>,
}

#[derive(Debug, Deserialize)]
pub struct VerifyRequest {
    #[serde(rename = "challengeToken")]
    pub challenge_token: String,
    pub credential: BrowserAssertion,
}

#[derive(Debug, Deserialize)]
pub struct BrowserAssertion {
    pub id: String,
    pub response: AssertionResponse,
}

#[derive(Debug, Deserialize)]
pub struct AssertionResponse {
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    #[serde(rename = "authenticatorData")]
    pub authenticator_data: String,
    pub signature: String,
}

#[derive(Debug, Serialize)]
pub struct SessionResponse {
    pub token: String,
    pub expires_at: i64,
    pub authenticated: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct ChallengePayload {
    challenge: String,
    exp: i64,
}

#[derive(Debug, Deserialize)]
struct ClientData {
    type_: String,
    challenge: String,
    origin: String,
}

impl ClientData {
    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid clientDataJSON: {e}"))?;
        Ok(Self {
            type_: value
                .get("type")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "clientDataJSON missing type".to_string())?
                .to_string(),
            challenge: value
                .get("challenge")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "clientDataJSON missing challenge".to_string())?
                .to_string(),
            origin: value
                .get("origin")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "clientDataJSON missing origin".to_string())?
                .to_string(),
        })
    }
}
