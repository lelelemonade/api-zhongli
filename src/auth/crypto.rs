pub fn load_stored_credential(env: &Env) -> Result<StoredCredential, String> {
    let raw = env
        .secret("WEBAUTHN_CREDENTIAL_JSON")
        .map_err(|_| "missing secret WEBAUTHN_CREDENTIAL_JSON".to_string())?
        .to_string();
    serde_json::from_str(&raw).map_err(|e| format!("invalid WEBAUTHN_CREDENTIAL_JSON: {e}"))
}

fn session_secret(env: &Env) -> Result<String, String> {
    env.secret("SESSION_SECRET")
        .map(|s| s.to_string())
        .map_err(|_| "missing secret SESSION_SECRET".to_string())
}

fn rp_id(env: &Env) -> String {
    env.var("WEBAUTHN_RP_ID")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| DEFAULT_RP_ID.to_string())
}

fn allowed_origins(env: &Env) -> Vec<String> {
    env.var("WEBAUTHN_ORIGINS")
        .map(|v| v.to_string())
        .unwrap_or_else(|_| DEFAULT_ORIGINS.to_string())
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn now_secs() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

fn b64url_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn b64url_decode(input: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(input.trim())
        .or_else(|_| STANDARD.decode(input.trim()))
        .map_err(|e| format!("base64 decode failed: {e}"))
}

fn hmac_sign(secret: &str, message: &str) -> Result<String, String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| "invalid HMAC key".to_string())?;
    mac.update(message.as_bytes());
    Ok(b64url_encode(&mac.finalize().into_bytes()))
}

fn hmac_verify(secret: &str, message: &str, signature: &str) -> Result<(), String> {
    let expected = hmac_sign(secret, message)?;
    if expected != signature {
        return Err("invalid signature".to_string());
    }
    Ok(())
}

fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| format!("rng failed: {e}"))?;
    Ok(buf)
}
