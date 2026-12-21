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
