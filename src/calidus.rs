//! Calidus signing key load + Ed25519 challenge signature.

use anyhow::{anyhow, Context, Result};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::Value;
use std::path::Path;

pub fn parse_key_file(path: &Path) -> Result<Value> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("Path not found: {}", path.display()))?;
    Ok(serde_json::from_str(&raw)?)
}

/// Extract 32-byte Ed25519 seed from Cardano extended signing key CBOR hex.
///
/// Matches the Python path: CBOR-decode `cborHex`, then take the first 32 bytes
/// of the extended private key material.
pub fn extract_signing_key_from_cbor(cbor_hex: &str) -> Result<SigningKey> {
    let bytes = hex::decode(cbor_hex.trim()).context("cborHex is not valid hex")?;
    let value: ciborium::Value =
        ciborium::from_reader(bytes.as_slice()).context("cborHex is not valid CBOR")?;
    let raw = match value {
        ciborium::Value::Bytes(b) => b,
        _ => return Err(anyhow!("expected CBOR bytes for signing key")),
    };
    if raw.len() < 32 {
        return Err(anyhow!("signing key material too short ({})", raw.len()));
    }
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&raw[..32]);
    Ok(SigningKey::from_bytes(&seed))
}

pub fn sign_challenge(signing_key: &SigningKey, challenge: &str) -> String {
    let sig = signing_key.sign(challenge.as_bytes());
    hex::encode(sig.to_bytes())
}

pub fn sign_challenge_from_skey_file(path: &Path, challenge: &str) -> Result<String> {
    let doc = parse_key_file(path)?;
    let cbor_hex = doc
        .get("cborHex")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("skey missing cborHex"))?;
    let key = extract_signing_key_from_cbor(cbor_hex)?;
    Ok(sign_challenge(&key, challenge))
}

/// Verify an Ed25519 signature hex against a challenge using a verifying key.
pub fn verify_challenge_signature(
    verifying_key: &ed25519_dalek::VerifyingKey,
    challenge: &str,
    signature_hex: &str,
) -> Result<()> {
    use ed25519_dalek::{Signature, Verifier};
    let bytes = hex::decode(signature_hex.trim()).context("signature is not valid hex")?;
    let sig = Signature::from_slice(&bytes).context("signature length invalid")?;
    verifying_key
        .verify(challenge.as_bytes(), &sig)
        .map_err(|e| anyhow!("signature verify failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    /// Deterministic disposable seed (test-only; never use on-chain).
    const FIXTURE_SEED: [u8; 32] = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10,
    ];

    fn disposable_extended_cbor_hex() -> String {
        // CBOR major type 2 (bytes), 64-byte extended material: seed || zeros.
        let mut raw = vec![0u8; 64];
        raw[..32].copy_from_slice(&FIXTURE_SEED);
        let mut cbor = Vec::new();
        ciborium::into_writer(&ciborium::Value::Bytes(raw), &mut cbor).unwrap();
        hex::encode(cbor)
    }

    #[test]
    fn disposable_key_signs_and_verifies() {
        let cbor_hex = disposable_extended_cbor_hex();
        let key = extract_signing_key_from_cbor(&cbor_hex).unwrap();
        let expected = SigningKey::from_bytes(&FIXTURE_SEED);
        assert_eq!(key.to_bytes(), expected.to_bytes());
        let challenge = "aabbccddeeff00112233445566778899";
        let sig = sign_challenge(&key, challenge);
        verify_challenge_signature(&expected.verifying_key(), challenge, &sig).unwrap();
        // Independent verifier from public key bytes.
        let vk = expected.verifying_key();
        verify_challenge_signature(&vk, challenge, &sig).unwrap();
        assert!(verify_challenge_signature(&vk, "tampered", &sig).is_err());
    }

    #[test]
    fn skey_file_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disposable.skey");
        let doc = serde_json::json!({
            "type": "PaymentSigningKeyShelley_ed25519_extended",
            "description": "Disposable test key — not for production",
            "cborHex": disposable_extended_cbor_hex()
        });
        std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let challenge = "0123456789abcdef0123456789abcdef";
        let sig = sign_challenge_from_skey_file(&path, challenge).unwrap();
        let key = SigningKey::from_bytes(&FIXTURE_SEED);
        verify_challenge_signature(&key.verifying_key(), challenge, &sig).unwrap();
    }
}
