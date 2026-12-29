//! Cryptography helpers: secret encryption, password hashing, signed tokens.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

fn aes_key(secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"orbicrew:v1:");
    hasher.update(secret.as_bytes());
    hasher.finalize().into()
}

/// Encrypt a JSON value (secrets dict) with AES-256-GCM. Output: base64(nonce || ciphertext).
pub fn encrypt_json(secret: &str, value: &Value) -> Result<String, String> {
    let key = aes_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let plaintext = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), plaintext.as_ref())
        .map_err(|e| format!("encrypt: {e}"))?;
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(STANDARD.encode(out))
}

pub fn decrypt_json(secret: &str, encoded: &str) -> Result<Value, String> {
    let raw = STANDARD
        .decode(encoded)
        .map_err(|e| format!("decode: {e}"))?;
    if raw.len() < 13 {
        return Err("ciphertext too short".into());
    }
    let key = aes_key(secret);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    let (nonce, ct) = raw.split_at(12);
    let pt = cipher
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|e| format!("decrypt: {e}"))?;
    serde_json::from_slice(&pt).map_err(|e| e.to_string())
}

// ---------- passwords (PBKDF2-HMAC-SHA256) ----------

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, 60_000, &mut out);
    format!("pbkdf2$60000${}${}", hex::encode(salt), hex::encode(out))
}

const PBKDF2_MAX_ITERATIONS: u32 = 10_000_000;

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2" {
        return false;
    }
    let Ok(iter) = parts[1].parse::<u32>() else {
        return false;
    };
    if iter == 0 || iter > PBKDF2_MAX_ITERATIONS {
        return false;
    }
    let Ok(salt) = hex::decode(parts[2]) else {
        return false;
    };
    let Ok(expected) = hex::decode(parts[3]) else {
        return false;
    };
    // `hash_password` always emits a 16-byte salt and a 32-byte SHA-256
    // digest. Rejecting other shapes prevents malformed rows with an empty
    // digest from trivially accepting every password.
    if salt.len() < 8 || salt.len() > 64 || expected.len() != 32 {
        return false;
    }
    let mut out = vec![0u8; expected.len()];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, iter, &mut out);
    constant_time_eq(&out, &expected)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------- signed bearer tokens (HMAC-SHA256) ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub role: String,
    pub exp: i64,
}

fn hmac_sign(secret: &str, data: &[u8]) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(data);
    URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

pub fn make_token(secret: &str, username: &str, role: &str, ttl_secs: i64) -> String {
    let claims = Claims {
        sub: username.to_string(),
        role: role.to_string(),
        exp: chrono::Utc::now().timestamp() + ttl_secs,
    };
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap_or_default());
    let sig = hmac_sign(secret, payload.as_bytes());
    format!("{payload}.{sig}")
}

pub fn verify_token(secret: &str, token: &str) -> Option<Claims> {
    let (payload, sig) = token.split_once('.')?;
    let expected = hmac_sign(secret, payload.as_bytes());
    if !constant_time_eq(expected.as_bytes(), sig.as_bytes()) {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: Claims = serde_json::from_slice(&bytes).ok()?;
    if claims.exp < chrono::Utc::now().timestamp() {
        return None;
    }
    Some(claims)
}

pub fn new_id(prefix: &str) -> String {
    let s = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}_{}", &s[..12])
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_roundtrip() {
        let v = serde_json::json!({"api_key": "sk-test-123"});
        let enc = encrypt_json("master-secret", &v).unwrap();
        assert!(!enc.contains("sk-test"));
        let dec = decrypt_json("master-secret", &enc).unwrap();
        assert_eq!(dec, v);
        assert!(decrypt_json("wrong-secret", &enc).is_err());
    }

    #[test]
    fn password_and_token() {
        let h = hash_password("hunter2");
        assert!(verify_password("hunter2", &h));
        assert!(!verify_password("wrong", &h));
        let t = make_token("s3cret", "admin", "admin", 3600);
        let c = verify_token("s3cret", &t).unwrap();
        assert_eq!(c.sub, "admin");
        assert_eq!(c.role, "admin");
        assert!(verify_token("other", &t).is_none());
    }

    #[test]
    fn malformed_password_hash_cannot_verify_any_password() {
        // Empty digest + empty salt used to make constant_time_eq(&[], &[])
        // return true for every password.
        assert!(!verify_password("anything", "pbkdf2$1$00$"));
        assert!(!verify_password(
            "anything",
            "pbkdf2$60000$00112233445566778899aabbccddeeff$"
        ));
        // A digest with an unexpected length must not be accepted either.
        assert!(!verify_password(
            "anything",
            "pbkdf2$60000$00112233445566778899aabbccddeeff$00"
        ));
        // Zero/absurd iteration counts and short salts are rejected cheaply.
        assert!(!verify_password(
            "anything",
            "pbkdf2$0$00112233445566778899aabbccddeeff$00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
        ));
        assert!(!verify_password(
            "anything",
            "pbkdf2$4294967295$00112233445566778899aabbccddeeff$00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
        ));
        assert!(!verify_password(
            "anything",
            "pbkdf2$60000$00$00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
        ));
        // Correctly shaped hashes still verify normally.
        let hash = hash_password("hunter2");
        assert!(verify_password("hunter2", &hash));
    }
}
