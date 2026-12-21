pub fn issue_session_token(secret: &str, credential_id: &str) -> Result<SessionResponse, String> {
    let exp = now_secs() + SESSION_TTL_SECS;
    let message = format!("v1|{exp}|{credential_id}");
    let sig = hmac_sign(secret, &message)?;
    let token = format!("v1.{exp}.{}.{sig}", b64url_encode(credential_id.as_bytes()));
    Ok(SessionResponse {
        token,
        expires_at: exp,
        authenticated: true,
    })
}

pub fn validate_session_token(env: &Env, authorization: Option<&str>) -> Result<(), String> {
    let stored = load_stored_credential(env)?;
    let secret = session_secret(env)?;
    let header = authorization.ok_or_else(|| "missing Authorization".to_string())?;
    let token = header
        .strip_prefix("Bearer ")
        .ok_or_else(|| "expected Bearer token".to_string())?
        .trim();

    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 4 || parts[0] != "v1" {
        return Err("malformed session token".to_string());
    }
    let exp: i64 = parts[1]
        .parse()
        .map_err(|_| "invalid session expiry".to_string())?;
    if exp < now_secs() {
        return Err("session expired".to_string());
    }
    let credential_id = String::from_utf8(b64url_decode(parts[2])?)
        .map_err(|_| "invalid credential id in session".to_string())?;
    if credential_id != stored.credential_id {
        return Err("session credential mismatch".to_string());
    }
    let message = format!("v1|{exp}|{credential_id}");
    hmac_verify(&secret, &message, parts[3])?;
    Ok(())
}

pub fn session_status(env: &Env, authorization: Option<&str>) -> SessionResponse {
    match validate_session_token(env, authorization) {
        Ok(()) => {
            // Re-parse expiry for response; validation already succeeded.
            if let Some(header) = authorization {
                if let Some(token) = header.strip_prefix("Bearer ") {
                    let parts: Vec<&str> = token.trim().split('.').collect();
                    if parts.len() == 4 {
                        if let Ok(exp) = parts[1].parse::<i64>() {
                            return SessionResponse {
                                token: token.trim().to_string(),
                                expires_at: exp,
                                authenticated: true,
                            };
                        }
                    }
                }
            }
            SessionResponse {
                token: String::new(),
                expires_at: 0,
                authenticated: true,
            }
        }
        Err(_) => SessionResponse {
            token: String::new(),
            expires_at: 0,
            authenticated: false,
        },
    }
}
