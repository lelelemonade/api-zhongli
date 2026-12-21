use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use hmac::{Hmac, KeyInit, Mac};
use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
use p256::PublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use worker::*;

type HmacSha256 = Hmac<Sha256>;

const CHALLENGE_TTL_SECS: i64 = 300;
const SESSION_TTL_SECS: i64 = 60 * 60 * 24 * 14; // 14 days
const DEFAULT_RP_ID: &str = "zhongli.dev";
const DEFAULT_ORIGINS: &str = "https://zhongli.dev,https://lelelemonade.github.io,http://localhost:5173";

// Split across files for readability; include! keeps a single module namespace
// so private helpers stay shared without pub(super) churn.
include!("types.rs");
include!("crypto.rs");
include!("webauthn.rs");
include!("session.rs");
include!("register.rs");
