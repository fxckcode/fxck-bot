//! Verification of GitHub's `X-Hub-Signature-256` header.
//!
//! The HMAC is computed over the exact raw bytes of the request body, so the
//! body must never be parsed and re-serialized before verification.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

const PREFIX: &str = "sha256=";

/// Returns `true` only if `header` is a well-formed `sha256=<hex>` value that
/// matches the HMAC-SHA256 of `body` under `secret`. The comparison is done in
/// constant time by `Mac::verify_slice`.
pub fn verify(secret: &[u8], body: &[u8], header: &str) -> bool {
    let Some(hex_sig) = header.strip_prefix(PREFIX) else {
        return false;
    };
    let Ok(expected) = hex::decode(hex_sig) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"It's a Secret to Everybody";
    const BODY: &[u8] = b"Hello, World!";
    // Reference vector from GitHub's "Validating webhook deliveries" docs.
    const GOOD: &str = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";

    #[test]
    fn accepts_github_reference_vector() {
        assert!(verify(SECRET, BODY, GOOD));
    }

    #[test]
    fn rejects_tampered_body() {
        assert!(!verify(SECRET, b"Hello, World?", GOOD));
    }

    #[test]
    fn rejects_wrong_secret() {
        assert!(!verify(b"other", BODY, GOOD));
    }

    #[test]
    fn rejects_missing_prefix_bad_hex_and_empty() {
        assert!(!verify(SECRET, BODY, &GOOD[PREFIX.len()..]));
        assert!(!verify(SECRET, BODY, "sha256=zzzz"));
        assert!(!verify(SECRET, BODY, ""));
    }

    #[test]
    fn reserialized_json_breaks_the_signature() {
        // Why raw bytes matter: same JSON value, different bytes.
        let raw = br#"{"a":  1}"#;
        let reserialized = br#"{"a":1}"#;
        let mut mac = HmacSha256::new_from_slice(SECRET).unwrap();
        mac.update(raw);
        let header = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        assert!(verify(SECRET, raw, &header));
        assert!(!verify(SECRET, reserialized, &header));
    }
}
