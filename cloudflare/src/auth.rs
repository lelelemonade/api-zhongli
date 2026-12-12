use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use hmac::{Hmac, Mac};
use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
use p256::elliptic_curve::sec1::FromEncodedPoint;
use p256::{EncodedPoint, PublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use worker::*;

type HmacSha256 = Hmac<Sha256>;

const CHALLENGE_TTL_SECS: i64 = 300;
const SESSION_TTL_SECS: i64 = 60 * 60 * 24 * 14; // 14 days
const DEFAULT_RP_ID: &str = "zhongli.dev";
const DEFAULT_ORIGINS: &str = "https://zhongli.dev,https://lelelemonade.github.io,http://localhost:5173";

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
    getrandom::getrandom(&mut buf).map_err(|e| format!("rng failed: {e}"))?;
    Ok(buf)
}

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
    let point = EncodedPoint::from_bytes(&uncompressed)
        .map_err(|_| "invalid public key point".to_string())?;
    let public = PublicKey::from_encoded_point(&point);
    if bool::from(public.is_none()) {
        return Err("public key point not on curve".to_string());
    }
    Ok(VerifyingKey::from(public.unwrap()))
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

pub fn register_page_html(env: &Env) -> String {
    let rp = rp_id(env);
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Register zhongli.dev passkey</title>
  <style>
    :root {{ font-family: ui-sans-serif, system-ui, sans-serif; color: #111; }}
    body {{ max-width: 42rem; margin: 2rem auto; padding: 0 1rem; line-height: 1.45; }}
    code, textarea {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; }}
    textarea {{ width: 100%; min-height: 12rem; }}
    button {{ font: inherit; padding: 0.55rem 0.9rem; cursor: pointer; }}
    .muted {{ color: #555; }}
    .err {{ color: #b00020; white-space: pre-wrap; }}
  </style>
</head>
<body>
  <h1>Register passkey</h1>
  <p class="muted">Creates a WebAuthn credential for <strong>{rp}</strong>. The private key stays on your device. Copy the JSON below into GitHub Actions secret <code>WEBAUTHN_CREDENTIAL_JSON</code> (and Worker secret of the same name).</p>
  <p><button id="register" type="button">Create passkey</button></p>
  <p class="err" id="error"></p>
  <label for="out">WEBAUTHN_CREDENTIAL_JSON</label>
  <textarea id="out" readonly placeholder="Click Create passkey…"></textarea>
  <script>
    const RP_ID = {rp_json};
    const RP_NAME = 'zhongli.dev';
    const $ = (id) => document.getElementById(id);
    const b64url = (buf) => {{
      const bytes = buf instanceof ArrayBuffer ? new Uint8Array(buf) : buf;
      let str = '';
      bytes.forEach((b) => {{ str += String.fromCharCode(b); }});
      return btoa(str).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
    }};
    $('register').onclick = async () => {{
      $('error').textContent = '';
      try {{
        if (!window.PublicKeyCredential) throw new Error('WebAuthn not supported in this browser');
        const userId = crypto.getRandomValues(new Uint8Array(16));
        const challenge = crypto.getRandomValues(new Uint8Array(32));
        const cred = await navigator.credentials.create({{
          publicKey: {{
            challenge,
            rp: {{ id: RP_ID, name: RP_NAME }},
            user: {{ id: userId, name: 'zhongli', displayName: 'Zhongli' }},
            pubKeyCredParams: [{{ type: 'public-key', alg: -7 }}],
            authenticatorSelection: {{
              residentKey: 'preferred',
              requireResidentKey: false,
              userVerification: 'preferred',
            }},
            timeout: 60000,
            attestation: 'none',
          }},
        }});
        if (!cred || cred.type !== 'public-key') throw new Error('No public-key credential returned');
        const att = cred.response;
        const spki = att.getPublicKey();
        if (!spki) throw new Error('Browser did not expose getPublicKey(); use a Chromium/Safari recent build');
        const key = await crypto.subtle.importKey(
          'spki',
          spki,
          {{ name: 'ECDSA', namedCurve: 'P-256' }},
          true,
          ['verify'],
        );
        const jwk = await crypto.subtle.exportKey('jwk', key);
        const payload = {{
          credentialId: cred.id,
          publicKeyJwk: {{ kty: 'EC', crv: 'P-256', x: jwk.x, y: jwk.y }},
        }};
        $('out').value = JSON.stringify(payload, null, 2);
      }} catch (err) {{
        $('error').textContent = String(err && err.message ? err.message : err);
      }}
    }};
  </script>
</body>
</html>
"#,
        rp = rp,
        rp_json = serde_json::to_string(&rp).unwrap_or_else(|_| "\"zhongli.dev\"".to_string()),
    )
}
