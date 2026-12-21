pub fn build_assertion_options(env: &Env) -> Result<AssertionOptions, String> {
    let stored = load_stored_credential(env)?;
    let secret = session_secret(env)?;
    let challenge_bytes = random_bytes(32)?;
    let challenge = b64url_encode(&challenge_bytes);
    let exp = now_secs() + CHALLENGE_TTL_SECS;
    let payload = ChallengePayload {
        challenge: challenge.clone(),
        exp,
    };
    let payload_json =
        serde_json::to_string(&payload).map_err(|e| format!("challenge encode: {e}"))?;
    let payload_b64 = b64url_encode(payload_json.as_bytes());
    let sig = hmac_sign(&secret, &payload_b64)?;
    let challenge_token = format!("{payload_b64}.{sig}");

    Ok(AssertionOptions {
        challenge,
        challenge_token,
        rp_id: rp_id(env),
        allow_credentials: vec![AllowCredential {
            type_: "public-key",
            id: stored.credential_id,
            transports: vec!["internal", "hybrid", "usb", "nfc", "ble"],
        }],
        user_verification: "preferred",
        timeout: 60_000,
    })
}

fn parse_challenge_token(secret: &str, token: &str) -> Result<String, String> {
    let (payload_b64, sig) = token
        .split_once('.')
        .ok_or_else(|| "malformed challenge token".to_string())?;
    hmac_verify(secret, payload_b64, sig)?;
    let payload_bytes = b64url_decode(payload_b64)?;
    let payload: ChallengePayload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("invalid challenge payload: {e}"))?;
    if payload.exp < now_secs() {
        return Err("challenge expired".to_string());
    }
    Ok(payload.challenge)
}

fn verifying_key_from_jwk(jwk: &PublicKeyJwk) -> Result<VerifyingKey, String> {
    let x = b64url_decode(&jwk.x)?;
    let y = b64url_decode(&jwk.y)?;
    if x.len() != 32 || y.len() != 32 {
        return Err("public key coordinates must be 32 bytes".to_string());
    }
    let mut uncompressed = Vec::with_capacity(65);
    uncompressed.push(0x04);
    uncompressed.extend_from_slice(&x);
    uncompressed.extend_from_slice(&y);
    let public = PublicKey::from_sec1_bytes(&uncompressed)
        .map_err(|_| "public key point not on curve".to_string())?;
    Ok(VerifyingKey::from(public))
}

pub fn verify_assertion(env: &Env, body: &VerifyRequest) -> Result<SessionResponse, String> {
    let stored = load_stored_credential(env)?;
    let secret = session_secret(env)?;

    if body.credential.id != stored.credential_id {
        return Err("unknown credential".to_string());
    }

    let expected_challenge = parse_challenge_token(&secret, &body.challenge_token)?;
    let client_data_bytes = b64url_decode(&body.credential.response.client_data_json)?;
    let client_data = ClientData::from_bytes(&client_data_bytes)?;

    if client_data.type_ != "webauthn.get" {
        return Err("unexpected clientData type".to_string());
    }
    if client_data.challenge != expected_challenge {
        return Err("challenge mismatch".to_string());
    }
    if !allowed_origins(env).iter().any(|o| o == &client_data.origin) {
        return Err(format!("origin not allowed: {}", client_data.origin));
    }

    let auth_data = b64url_decode(&body.credential.response.authenticator_data)?;
    if auth_data.len() < 37 {
        return Err("authenticatorData too short".to_string());
    }

    let rp_hash = Sha256::digest(rp_id(env).as_bytes());
    if auth_data[..32] != rp_hash[..] {
        return Err("rpId hash mismatch".to_string());
    }

    let flags = auth_data[32];
    if flags & 0x01 == 0 {
        return Err("user presence required".to_string());
    }

    let client_data_hash = Sha256::digest(&client_data_bytes);
    let mut signed = Vec::with_capacity(auth_data.len() + 32);
    signed.extend_from_slice(&auth_data);
    signed.extend_from_slice(&client_data_hash);

    let signature_bytes = b64url_decode(&body.credential.response.signature)?;
    let signature = Signature::from_der(&signature_bytes)
        .or_else(|_| {
            signature_bytes
                .as_slice()
                .try_into()
                .map_err(|_| p256::ecdsa::Error::new())
        })
        .map_err(|_| "invalid assertion signature encoding".to_string())?;

    let verifying_key = verifying_key_from_jwk(&stored.public_key_jwk)?;
    verifying_key
        .verify(&signed, &signature)
        .map_err(|_| "assertion signature verification failed".to_string())?;

    issue_session_token(&secret, &stored.credential_id)
}
