//! Calidus signing key load + Ed25519 challenge signature.
//!
//! Cardano text-envelope skeys come in several shapes:
//! - 32-byte `PaymentSigningKeyShelley_ed25519`: RFC8032 seed
//! - 64-byte `*_ed25519_extended`: seed || pubkey (cryptonite)
//! - 128-byte `*_ed25519_bip32`: xprv (kL||kR) || pubkey || chaincode
//!
//! BIP32 material stores an already-expanded secret. Feeding kL into
//! `SigningKey::from_bytes` re-hashes it (RFC8032) and yields a different
//! pubkey/signature than Koios / cardano-cli. That surfaces as HTTP 400
//! "Invalid Calidus signature" after the backend finds the on-chain pubkey.

use anyhow::{anyhow, Context, Result};
use ed25519_dalek::hazmat::{raw_sign, ExpandedSecretKey};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde_json::Value;
use sha2_dalek::Sha512;
use std::path::Path;

/// How the on-disk skey bytes were interpreted for signing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalidusKeyKind {
    /// CBOR payload length 32: RFC8032 seed.
    Seed32,
    /// CBOR payload length 64: seed || pubkey.
    SeedPub64,
    /// CBOR payload length 64: treated as expanded kL||kR (no embedded pk match).
    Expanded64,
    /// CBOR payload length 128: BIP32 xprv || pubkey || chaincode.
    Bip32_128,
}

impl CalidusKeyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Seed32 => "seed32",
            Self::SeedPub64 => "seed_pub64",
            Self::Expanded64 => "expanded64",
            Self::Bip32_128 => "bip32_128",
        }
    }
}

/// Loaded Calidus key ready to sign challenge UTF-8 bytes.
pub struct CalidusSigningKey {
    kind: CalidusKeyKind,
    verifying_key: VerifyingKey,
    inner: InnerKey,
}

enum InnerKey {
    Seed(SigningKey),
    Expanded(ExpandedSecretKey),
}

impl CalidusSigningKey {
    pub fn kind(&self) -> CalidusKeyKind {
        self.kind
    }

    pub fn verifying_key(&self) -> &VerifyingKey {
        &self.verifying_key
    }

    pub fn public_key_hex(&self) -> String {
        hex::encode(self.verifying_key.as_bytes())
    }

    /// Sign `challenge` as raw UTF-8 bytes (backend verify uses the same).
    pub fn sign_challenge(&self, challenge: &str) -> String {
        let msg = challenge.as_bytes();
        let sig = match &self.inner {
            InnerKey::Seed(sk) => sk.sign(msg),
            InnerKey::Expanded(esk) => raw_sign::<Sha512>(esk, msg, &self.verifying_key),
        };
        hex::encode(sig.to_bytes())
    }
}

pub fn parse_key_file(path: &Path) -> Result<Value> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("Path not found: {}", path.display()))?;
    Ok(serde_json::from_str(&raw)?)
}

fn cbor_bytes_from_hex(cbor_hex: &str) -> Result<Vec<u8>> {
    let bytes = hex::decode(cbor_hex.trim()).context("cborHex is not valid hex")?;
    let value: ciborium::Value =
        ciborium::from_reader(bytes.as_slice()).context("cborHex is not valid CBOR")?;
    match value {
        ciborium::Value::Bytes(b) => Ok(b),
        _ => Err(anyhow!("expected CBOR bytes for signing key")),
    }
}

/// Build a signing key from Cardano text-envelope `cborHex` payload.
pub fn load_signing_key_from_cbor(cbor_hex: &str) -> Result<CalidusSigningKey> {
    let raw = cbor_bytes_from_hex(cbor_hex)?;
    match raw.len() {
        32 => {
            let mut seed = [0u8; 32];
            seed.copy_from_slice(&raw);
            let sk = SigningKey::from_bytes(&seed);
            Ok(CalidusSigningKey {
                kind: CalidusKeyKind::Seed32,
                verifying_key: sk.verifying_key(),
                inner: InnerKey::Seed(sk),
            })
        }
        64 => {
            let mut left = [0u8; 32];
            let mut right = [0u8; 32];
            left.copy_from_slice(&raw[..32]);
            right.copy_from_slice(&raw[32..]);
            let as_seed = SigningKey::from_bytes(&left);
            if as_seed.verifying_key().as_bytes() == &right {
                // cryptonite / cardano-cli extended: seed || pubkey
                Ok(CalidusSigningKey {
                    kind: CalidusKeyKind::SeedPub64,
                    verifying_key: as_seed.verifying_key(),
                    inner: InnerKey::Seed(as_seed),
                })
            } else {
                // Expanded secret without matching seed derivation (rare).
                let mut expanded = [0u8; 64];
                expanded.copy_from_slice(&raw);
                let esk = ExpandedSecretKey::from_bytes(&expanded);
                let vk = VerifyingKey::from(&esk);
                Ok(CalidusSigningKey {
                    kind: CalidusKeyKind::Expanded64,
                    verifying_key: vk,
                    inner: InnerKey::Expanded(esk),
                })
            }
        }
        128 => {
            // BIP32-Ed25519 xprv: (kL||kR) || pubkey || chaincode
            let mut expanded = [0u8; 64];
            expanded.copy_from_slice(&raw[..64]);
            let mut pk = [0u8; 32];
            pk.copy_from_slice(&raw[64..96]);
            let esk = ExpandedSecretKey::from_bytes(&expanded);
            let derived = VerifyingKey::from(&esk);
            let embedded = VerifyingKey::from_bytes(&pk)
                .map_err(|e| anyhow!("BIP32 embedded pubkey invalid: {e}"))?;
            if derived.as_bytes() != embedded.as_bytes() {
                return Err(anyhow!(
                    "BIP32 skey pubkey mismatch: derived {} vs embedded {}",
                    hex::encode(derived.as_bytes()),
                    hex::encode(embedded.as_bytes())
                ));
            }
            Ok(CalidusSigningKey {
                kind: CalidusKeyKind::Bip32_128,
                verifying_key: embedded,
                inner: InnerKey::Expanded(esk),
            })
        }
        n => Err(anyhow!(
            "unsupported calidus skey payload length {n} (expected 32, 64, or 128)"
        )),
    }
}

/// Legacy helper: extract as RFC8032 seed from the first 32 bytes only.
/// Prefer [`load_signing_key_from_cbor`] for BIP32 Calidus keys.
pub fn extract_signing_key_from_cbor(cbor_hex: &str) -> Result<SigningKey> {
    let raw = cbor_bytes_from_hex(cbor_hex)?;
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
    let loaded = load_calidus_skey_file(path)?;
    Ok(loaded.sign_challenge(challenge))
}

pub fn load_calidus_skey_file(path: &Path) -> Result<CalidusSigningKey> {
    let doc = parse_key_file(path)?;
    let cbor_hex = doc
        .get("cborHex")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("skey missing cborHex"))?;
    load_signing_key_from_cbor(cbor_hex)
}

/// Verify an Ed25519 signature hex against a challenge using a verifying key.
pub fn verify_challenge_signature(
    verifying_key: &VerifyingKey,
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
    use sha2_dalek::{Digest, Sha512};

    /// Deterministic disposable seed (test-only; never use on-chain).
    const FIXTURE_SEED: [u8; 32] = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10,
    ];

    fn cbor_hex_for_bytes(raw: &[u8]) -> String {
        let mut cbor = Vec::new();
        ciborium::into_writer(&ciborium::Value::Bytes(raw.to_vec()), &mut cbor).unwrap();
        hex::encode(cbor)
    }

    fn disposable_extended_cbor_hex() -> String {
        // 64-byte extended material: seed || zeros (zeros are not a real pk).
        let mut raw = vec![0u8; 64];
        raw[..32].copy_from_slice(&FIXTURE_SEED);
        cbor_hex_for_bytes(&raw)
    }

    fn seed_pub64_cbor_hex() -> (String, VerifyingKey) {
        let sk = SigningKey::from_bytes(&FIXTURE_SEED);
        let vk = sk.verifying_key();
        let mut raw = vec![0u8; 64];
        raw[..32].copy_from_slice(&FIXTURE_SEED);
        raw[32..].copy_from_slice(vk.as_bytes());
        (cbor_hex_for_bytes(&raw), vk)
    }

    /// Synthetic BIP32-shaped payload: SHA512(seed) as expanded || derived pk || chaincode.
    fn bip32_128_cbor_hex() -> (String, VerifyingKey) {
        let hash = Sha512::digest(FIXTURE_SEED);
        let mut expanded = [0u8; 64];
        expanded.copy_from_slice(&hash);
        let esk = ExpandedSecretKey::from_bytes(&expanded);
        let vk = VerifyingKey::from(&esk);
        let mut raw = vec![0u8; 128];
        raw[..64].copy_from_slice(&expanded);
        raw[64..96].copy_from_slice(vk.as_bytes());
        // deterministic fake chaincode
        raw[96..].copy_from_slice(&[0x42; 32]);
        (cbor_hex_for_bytes(&raw), vk)
    }

    #[test]
    fn disposable_key_signs_and_verifies() {
        let cbor_hex = disposable_extended_cbor_hex();
        // zeros as "pubkey" do not match seed derivation → Expanded64 path
        let loaded = load_signing_key_from_cbor(&cbor_hex).unwrap();
        assert_eq!(loaded.kind(), CalidusKeyKind::Expanded64);
        let challenge = "aabbccddeeff00112233445566778899";
        let sig = loaded.sign_challenge(challenge);
        verify_challenge_signature(loaded.verifying_key(), challenge, &sig).unwrap();
        assert!(verify_challenge_signature(loaded.verifying_key(), "tampered", &sig).is_err());
    }

    #[test]
    fn seed_pub64_roundtrip() {
        let (cbor_hex, vk) = seed_pub64_cbor_hex();
        let loaded = load_signing_key_from_cbor(&cbor_hex).unwrap();
        assert_eq!(loaded.kind(), CalidusKeyKind::SeedPub64);
        assert_eq!(loaded.verifying_key().as_bytes(), vk.as_bytes());
        let challenge = "0123456789abcdef0123456789abcdef";
        let sig = loaded.sign_challenge(challenge);
        verify_challenge_signature(&vk, challenge, &sig).unwrap();
    }

    #[test]
    fn bip32_128_signs_with_embedded_pubkey() {
        let (cbor_hex, vk) = bip32_128_cbor_hex();
        let loaded = load_signing_key_from_cbor(&cbor_hex).unwrap();
        assert_eq!(loaded.kind(), CalidusKeyKind::Bip32_128);
        assert_eq!(loaded.public_key_hex(), hex::encode(vk.as_bytes()));
        let challenge = "5f5dac9b-challenge-fixture";
        let sig = loaded.sign_challenge(challenge);
        verify_challenge_signature(&vk, challenge, &sig).unwrap();
    }

    #[test]
    fn bip32_first32_as_seed_diverges_from_embedded_pubkey() {
        let (cbor_hex, vk) = bip32_128_cbor_hex();
        let wrong = extract_signing_key_from_cbor(&cbor_hex).unwrap();
        assert_ne!(
            wrong.verifying_key().as_bytes(),
            vk.as_bytes(),
            "treating BIP32 kL as RFC8032 seed must diverge from Cardano pubkey"
        );
        let challenge = "5f5dac9b-challenge-fixture";
        let bad_sig = sign_challenge(&wrong, challenge);
        assert!(
            verify_challenge_signature(&vk, challenge, &bad_sig).is_err(),
            "backend-style verify against Koios pubkey must reject seed-misinterpreted sig"
        );
    }

    #[test]
    fn skey_file_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disposable.skey");
        let (cbor_hex, vk) = seed_pub64_cbor_hex();
        let doc = serde_json::json!({
            "type": "PaymentSigningKeyShelley_ed25519_extended",
            "description": "Disposable test key - not for production",
            "cborHex": cbor_hex
        });
        std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let challenge = "0123456789abcdef0123456789abcdef";
        let loaded = load_calidus_skey_file(&path).unwrap();
        let sig = loaded.sign_challenge(challenge);
        verify_challenge_signature(&vk, challenge, &sig).unwrap();
        let sig2 = sign_challenge_from_skey_file(&path, challenge).unwrap();
        assert_eq!(sig, sig2);
    }
}
