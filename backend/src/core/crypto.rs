use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};

const NONCE_LEN: usize = 12;
type Nonce = aes_gcm::aead::Nonce<Aes256Gcm>;

/// Fill `buf` from the OS random source. Panics when the OS cannot supply
/// randomness, as `OsRng::fill_bytes` did before aes-gcm 0.11 dropped it.
pub fn fill_random(buf: &mut [u8]) {
    getrandom::fill(buf).expect("the OS random source failed");
}

/// The nonce at the head of a sealed message; `bytes` is `NONCE_LEN` long.
fn nonce_of(bytes: &[u8]) -> Result<&Nonce, String> {
    bytes
        .try_into()
        .map_err(|_| "Ciphertext too short".to_string())
}

/// AES-GCM refuses a message only beyond its length limit (64 GiB).
fn encryption_failed(e: aes_gcm::Error) -> String {
    format!("Encryption failed: {}", e)
}

/// Encrypt a plaintext string using AES-256-GCM.
/// Returns a base64-encoded string: nonce || ciphertext.
pub fn encrypt(plaintext: &str, key: &[u8; 32]) -> Result<String, String> {
    let cipher = Aes256Gcm::new(key.into());
    let mut nonce_bytes = [0u8; NONCE_LEN];
    fill_random(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);

    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(encryption_failed)?;

    let mut combined = nonce_bytes.to_vec();
    combined.extend_from_slice(&ciphertext);
    Ok(B64.encode(combined))
}

/// Decrypt a base64-encoded string (nonce || ciphertext) back to plaintext.
pub fn decrypt(encoded: &str, key: &[u8; 32]) -> Result<String, String> {
    let combined = B64
        .decode(encoded)
        .map_err(|e| format!("Base64 decode failed: {}", e))?;

    if combined.len() < NONCE_LEN + 1 {
        return Err("Ciphertext too short".into());
    }

    let (nonce_bytes, ciphertext) = combined.split_at(NONCE_LEN);
    let nonce = nonce_of(nonce_bytes)?;
    let cipher = Aes256Gcm::new(key.into());

    let plaintext = cipher
        .decrypt(nonce, ciphertext)
        .map_err(|e| format!("Decryption failed: {}", e))?;

    String::from_utf8(plaintext).map_err(|e| format!("UTF-8 decode failed: {}", e))
}

/// Encrypt raw bytes with AES-256-GCM, binding `aad` (associated data, not
/// stored) to the ciphertext: it opens only with the same `aad`. Same layout as
/// [`encrypt`]: base64 of nonce || ciphertext.
pub(crate) fn encrypt_bytes_aad(
    plaintext: &[u8],
    key: &[u8; 32],
    aad: &[u8],
) -> Result<String, String> {
    let cipher = Aes256Gcm::new(key.into());
    let mut nonce_bytes = [0u8; NONCE_LEN];
    fill_random(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);

    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(encryption_failed)?;

    let mut combined = nonce_bytes.to_vec();
    combined.extend_from_slice(&ciphertext);
    Ok(B64.encode(combined))
}

/// Decrypt what [`encrypt_bytes_aad`] wrote, to the exact bytes; fails when
/// `aad` differs from the one it was sealed with.
pub(crate) fn decrypt_bytes_aad(
    encoded: &str,
    key: &[u8; 32],
    aad: &[u8],
) -> Result<Vec<u8>, String> {
    let combined = B64
        .decode(encoded)
        .map_err(|e| format!("Base64 decode failed: {}", e))?;

    if combined.len() < NONCE_LEN + 1 {
        return Err("Ciphertext too short".into());
    }

    let (nonce_bytes, ciphertext) = combined.split_at(NONCE_LEN);
    let nonce = nonce_of(nonce_bytes)?;
    let cipher = Aes256Gcm::new(key.into());

    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|e| format!("Decryption failed: {}", e))
}

/// Generate a random 32-byte key, returned as hex string (64 chars).
pub fn generate_secret() -> String {
    let mut key = [0u8; 32];
    fill_random(&mut key);
    hex::encode(&key)
}

/// Parse a hex-encoded secret string into a 32-byte key.
pub fn parse_secret(hex_str: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(hex_str).map_err(|e| format!("Invalid hex secret: {}", e))?;
    if bytes.len() != 32 {
        return Err(format!("Secret must be 32 bytes, got {}", bytes.len()));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(key)
}

/// The one spelling of a key: trimmed, parsed, re-encoded as lower-case hex.
/// Compare, de-duplicate and fingerprint keys only in this form, so `ABCD…`
/// and `abcd…` are one key.
pub fn canonical_secret(hex_str: &str) -> Result<String, String> {
    parse_secret(hex_str.trim()).map(|key| hex::encode(&key))
}

/// Mask a string for display: show first 2 and last 2 chars, counted in
/// chars (never bytes). Values under 12 chars are fully masked so the hint
/// never reveals a meaningful share of a short secret.
pub fn mask_value(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() < 12 {
        return "*".repeat(chars.len());
    }
    let head: String = chars[..2].iter().collect();
    let tail: String = chars[chars.len() - 2..].iter().collect();
    format!("{head}...{tail}")
}

/// `keyed_digest` under a key derived from the instance key's bytes for this
/// `domain`, so a digest of secrets is no offline oracle (KT-2333). Empty when
/// there is no valid key: such a digest never matches.
pub fn secret_keyed_digest(secret: &str, domain: &[u8], message: &[u8]) -> String {
    let Ok(master) = parse_secret(secret.trim()) else {
        return String::new();
    };
    let derived = keyed_digest(&master, b"kronn-derived-key", domain);
    let mut key = [0u8; 32];
    for (byte, pair) in key.iter_mut().zip(derived.as_bytes().chunks(2)) {
        *byte = std::str::from_utf8(pair)
            .ok()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .unwrap_or_default();
    }
    keyed_digest(&key, domain, message)
}

/// Domain-separated fingerprint ("KID") of a 32-byte encryption key.
///
/// Lets us record *which* key encrypted a row and later check a candidate key
/// against it WITHOUT storing or exposing the key itself. Returns 16 lowercase
/// hex chars (first 8 bytes of SHA-256 over a fixed domain tag + the key).
/// One-way and collision-resistant for our purpose — telling two 256-bit keys
/// apart — and the truncation keeps it compact for a DB column.
pub(crate) fn key_fingerprint(key: &[u8; 32]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"kronn-kid-v1");
    hasher.update(key);
    let result = hasher.finalize();
    // sha2 0.11 returns `hybrid_array::Array` (no `LowerHex`) — manual hex, as
    // in `core::checksums`. First 8 bytes are ample to distinguish keys.
    result
        .iter()
        .take(8)
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// KID from a hex-encoded secret string — convenience for the config / keystore
/// call sites that hold the hex form. Errors if the hex isn't a valid 32-byte key.
pub fn key_fingerprint_hex(hex_secret: &str) -> Result<String, String> {
    let key = parse_secret(hex_secret.trim())?;
    Ok(key_fingerprint(&key))
}

/// HMAC-SHA-256 with an explicit domain prefix. Used for equality-only
/// fingerprints of encrypted payloads: unlike a bare plaintext hash, an
/// offline reader cannot test guesses without the active installation key.
pub fn keyed_digest(key: &[u8; 32], domain: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    use sha2::{Digest, Sha256};
    let mut padded = [0u8; BLOCK];
    padded[..key.len()].copy_from_slice(key);
    let mut inner_pad = [0x36u8; BLOCK];
    let mut outer_pad = [0x5cu8; BLOCK];
    for index in 0..BLOCK {
        inner_pad[index] ^= padded[index];
        outer_pad[index] ^= padded[index];
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(domain);
    inner.update([0]);
    inner.update(message);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_hash);
    outer
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// hex encode/decode (tiny, no extra dep needed)
mod hex {
    pub fn encode(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{:02x}", b)).collect()
    }

    /// Strict hex over bytes: any non-hex byte (multi-byte UTF-8, `+`, spaces)
    /// is an error, never a slice panic.
    pub fn decode(s: &str) -> Result<Vec<u8>, String> {
        let bytes = s.as_bytes();
        if !bytes.len().is_multiple_of(2) {
            return Err("Odd-length hex string".into());
        }
        let nibble = |b: u8, i: usize| -> Result<u8, String> {
            (b as char)
                .to_digit(16)
                .filter(|_| b.is_ascii_hexdigit())
                .map(|d| d as u8)
                .ok_or_else(|| format!("Invalid hex at {i}"))
        };
        bytes
            .chunks(2)
            .enumerate()
            .map(|(n, pair)| Ok((nibble(pair[0], 2 * n)? << 4) | nibble(pair[1], 2 * n + 1)?))
            .collect()
    }
}

// 0.8.7 — P0-1 of the QA roadmap. The whole MCP env-secret pipeline rests
// on this 91-LOC module (Aes256Gcm + base64 framing). Zero tests until now
// would mean any silent regression here loses every user's saved API keys
// without a peep. The suite below pins the contract end-to-end :
// roundtrip, AEAD tamper detection, wrong-key rejection, malformed input
// rejection, generate_secret uniqueness + parse_secret validation.

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn an_encryption_failure_is_named_without_the_plaintext() {
        assert_eq!(
            encryption_failed(aes_gcm::Error),
            "Encryption failed: aead::Error"
        );
    }

    #[test]
    fn decrypt_refuses_a_plaintext_that_is_not_utf8() {
        let key = [7u8; 32];
        let sealed = encrypt_bytes_aad(&[0xff, 0xfe, 0xfd], &key, b"").unwrap();
        let error = decrypt(&sealed, &key).unwrap_err();
        assert!(error.starts_with("UTF-8 decode failed"), "{error}");
    }

    #[test]
    fn parse_secret_rejects_non_ascii_and_signs_without_panicking() {
        // 64 bytes of which a multi-byte char straddles a pair boundary.
        let mut tricky = "a".repeat(61);
        tricky.push('é');
        tricky.push('b');
        assert_eq!(tricky.len(), 64);
        assert!(parse_secret(&tricky).is_err());
        assert!(parse_secret("é").is_err());
        assert!(parse_secret(&format!("+f{}", "0".repeat(62))).is_err());
        assert!(parse_secret(&"日本".repeat(16)).is_err());
    }

    #[test]
    fn canonical_secret_folds_case_and_whitespace_into_one_key() {
        let key = generate_secret();
        let upper = key.to_uppercase();
        assert_eq!(canonical_secret(&upper).unwrap(), key);
        assert_eq!(canonical_secret(&format!("  {key}\n")).unwrap(), key);
        assert_eq!(
            key_fingerprint_hex(&upper).unwrap(),
            key_fingerprint_hex(&key).unwrap()
        );
        assert!(canonical_secret("not a key").is_err());
    }

    fn make_key(seed: u8) -> [u8; 32] {
        let mut k = [0u8; 32];
        for (i, b) in k.iter_mut().enumerate() {
            *b = seed.wrapping_add(i as u8);
        }
        k
    }

    #[test]
    fn keyed_digest_is_key_and_domain_bound() {
        let first = keyed_digest(&make_key(1), b"snapshot", b"low-entropy");
        assert_eq!(
            first,
            keyed_digest(&make_key(1), b"snapshot", b"low-entropy")
        );
        assert_ne!(
            first,
            keyed_digest(&make_key(2), b"snapshot", b"low-entropy")
        );
        assert_ne!(first, keyed_digest(&make_key(1), b"other", b"low-entropy"));
        assert_ne!(first, keyed_digest(&make_key(1), b"snapshot", b"different"));
    }

    #[test]
    fn bytes_aad_roundtrip_opens_only_with_the_same_key_and_aad() {
        let key = make_key(7);
        let bytes = [0u8, 0xff, 0x80, b'\n', 0x7f];
        let ct = encrypt_bytes_aad(&bytes, &key, b"mcp-config").unwrap();
        assert_eq!(
            decrypt_bytes_aad(&ct, &key, b"mcp-config").unwrap(),
            bytes.to_vec()
        );
        // A copy sealed for one file never opens as another, nor under another key.
        assert!(decrypt_bytes_aad(&ct, &key, b"agent-config")
            .unwrap_err()
            .contains("Decryption failed"));
        assert!(decrypt_bytes_aad(&ct, &key, b"").is_err());
        assert!(decrypt_bytes_aad(&ct, &make_key(8), b"mcp-config").is_err());
        // The nonce is fresh each time, the content still opens.
        let again = encrypt_bytes_aad(&bytes, &key, b"mcp-config").unwrap();
        assert_ne!(ct, again);
        assert_eq!(
            decrypt_bytes_aad(&again, &key, b"mcp-config").unwrap(),
            bytes.to_vec()
        );
    }

    #[test]
    fn bytes_aad_rejects_malformed_input_without_panicking() {
        let key = make_key(9);
        assert!(decrypt_bytes_aad("not base64 !!", &key, b"a")
            .unwrap_err()
            .contains("Base64"));
        // A nonce alone, with no ciphertext byte, is too short to be a seal.
        let nonce_only = B64.encode([0u8; NONCE_LEN]);
        assert_eq!(
            decrypt_bytes_aad(&nonce_only, &key, b"a").unwrap_err(),
            "Ciphertext too short"
        );
        assert_eq!(
            decrypt_bytes_aad("", &key, b"a").unwrap_err(),
            "Ciphertext too short"
        );
    }

    #[test]
    fn encrypt_decrypt_roundtrip_ascii() {
        let key = make_key(0xA1);
        let pt = "GITHUB_PERSONAL_ACCESS_TOKEN=ghp_abcdefghijklmnop";
        let ct = encrypt(pt, &key).expect("encrypt OK");
        // Ciphertext never leaks the plaintext (Base64 of nonce||ciphertext;
        // the pt would never be embedded verbatim under a real AEAD).
        assert!(!ct.contains("ghp_"));
        let back = decrypt(&ct, &key).expect("decrypt OK");
        assert_eq!(back, pt);
    }

    #[test]
    fn encrypt_decrypt_roundtrip_empty() {
        let key = make_key(0);
        let ct = encrypt("", &key).expect("empty plaintext is valid");
        let back = decrypt(&ct, &key).expect("decrypt OK");
        assert_eq!(back, "");
    }

    #[test]
    fn encrypt_decrypt_roundtrip_utf8_and_emoji() {
        // Real ENV values can carry accented chars (FR labels in custom
        // plugins) and even emoji. UTF-8 must survive the bytes round-trip.
        let key = make_key(0x5A);
        let pt = "clé:été✨ — naïve / accentué — 漢字 — \n\t\0";
        let ct = encrypt(pt, &key).expect("encrypt OK");
        let back = decrypt(&ct, &key).expect("decrypt OK");
        assert_eq!(back, pt);
    }

    #[test]
    fn encrypt_decrypt_roundtrip_large() {
        // Some custom plugins ship JSON schemas in env values (~4-8 KB).
        let key = make_key(0x33);
        let pt: String = (0..8_192).map(|i| ((i % 95) as u8 + 32) as char).collect();
        let ct = encrypt(&pt, &key).expect("encrypt OK");
        let back = decrypt(&ct, &key).expect("decrypt OK");
        assert_eq!(back, pt);
    }

    #[test]
    fn encrypt_produces_different_ciphertext_for_same_plaintext() {
        // Nonce is randomised on every call — two encrypts of the same
        // plaintext under the same key MUST diverge (otherwise a leaked
        // ciphertext could be matched against a known pt).
        let key = make_key(0x77);
        let a = encrypt("same-plaintext", &key).unwrap();
        let b = encrypt("same-plaintext", &key).unwrap();
        assert_ne!(a, b, "nonce reuse would be a hard-security regression");
    }

    #[test]
    fn decrypt_rejects_aead_tag_tampering() {
        // Flip one byte of the ciphertext body — AEAD must refuse, not
        // return garbled plaintext. This is the single most important
        // anti-tampering guarantee of AES-GCM.
        let key = make_key(0x42);
        let ct = encrypt("secret-payload", &key).unwrap();
        let mut bytes = B64.decode(&ct).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        let tampered = B64.encode(&bytes);
        let err = decrypt(&tampered, &key).expect_err("tampering must fail");
        assert!(err.contains("Decryption failed"), "unexpected error: {err}");
    }

    #[test]
    fn decrypt_rejects_wrong_key() {
        let k1 = make_key(0x10);
        let k2 = make_key(0x20);
        let ct = encrypt("payload", &k1).unwrap();
        let err = decrypt(&ct, &k2).expect_err("wrong key must fail");
        assert!(err.contains("Decryption failed"), "unexpected error: {err}");
    }

    #[test]
    fn decrypt_rejects_truncated_ciphertext() {
        // A ciphertext shorter than nonce + 1 byte cannot possibly be
        // valid — caller-friendly explicit error instead of an aead panic.
        let key = make_key(0xFF);
        let err = decrypt(&B64.encode([1u8; 5]), &key).expect_err("too short");
        assert!(err.contains("too short"), "unexpected error: {err}");
    }

    #[test]
    fn decrypt_rejects_invalid_base64() {
        let key = make_key(0x01);
        let err = decrypt("===this-is-not-base64===", &key).expect_err("bad b64");
        assert!(err.contains("Base64"), "unexpected error: {err}");
    }

    #[test]
    fn generate_secret_is_64_hex_chars_and_unique_per_call() {
        let s1 = generate_secret();
        let s2 = generate_secret();
        assert_eq!(s1.len(), 64);
        assert!(s1.chars().all(|c| c.is_ascii_hexdigit()));
        // Collision in 256-bit space is astronomically unlikely. Two calls
        // returning the same value flags an OsRng wiring bug.
        assert_ne!(
            s1, s2,
            "generate_secret must produce fresh entropy each call"
        );
    }

    #[test]
    fn parse_secret_roundtrip_with_generate_secret() {
        let hex = generate_secret();
        let key = parse_secret(&hex).expect("valid hex must parse");
        assert_eq!(key.len(), 32);
        // The parsed key must actually decrypt what its hex twin encrypted.
        let ct = encrypt("token-value", &key).unwrap();
        let pt = decrypt(&ct, &key).unwrap();
        assert_eq!(pt, "token-value");
    }

    /// KT-2333 — the digest key comes from the key's bytes: two spellings of
    /// one key give one digest, and no key gives an empty digest.
    #[test]
    fn a_secret_keyed_digest_reads_the_key_not_its_spelling() {
        let key = generate_secret();
        let digest = secret_keyed_digest(&key, b"d", b"m");
        assert_eq!(digest.len(), 64);
        assert_eq!(secret_keyed_digest(&key.to_uppercase(), b"d", b"m"), digest);
        assert_ne!(secret_keyed_digest(&key, b"other", b"m"), digest);
        assert_eq!(secret_keyed_digest("", b"d", b"m"), "");
        assert_eq!(secret_keyed_digest("not a key", b"d", b"m"), "");
    }

    #[test]
    fn parse_secret_rejects_wrong_length() {
        let short = "deadbeef".to_string();
        let err = parse_secret(&short).expect_err("wrong length must fail");
        assert!(err.contains("32 bytes"), "unexpected error: {err}");
    }

    #[test]
    fn parse_secret_rejects_non_hex() {
        let err = parse_secret("zz".repeat(32).as_str()).expect_err("non-hex must fail");
        assert!(err.contains("Invalid hex"), "unexpected error: {err}");
    }

    #[test]
    fn parse_secret_rejects_odd_length() {
        let err = parse_secret("abc").expect_err("odd-length must fail");
        assert!(err.contains("Odd-length"), "unexpected error: {err}");
    }

    #[test]
    fn mask_value_short_strings_fully_masked() {
        // Display safety : values ≤ 6 chars are entirely masked (otherwise
        // the prefix/suffix tail would dominate and leak the secret).
        assert_eq!(mask_value(""), "");
        assert_eq!(mask_value("a"), "*");
        assert_eq!(mask_value("abcdef"), "******");
    }

    #[test]
    fn mask_value_longer_strings_show_first_two_and_last_two() {
        assert_eq!(mask_value("abcdefghijkl"), "ab...kl");
        assert_eq!(mask_value("ghp_abcdefghijklmnop"), "gh...op");
    }

    #[test]
    fn mask_value_short_secrets_reveal_nothing() {
        assert_eq!(mask_value("abcdefg"), "*******");
        assert_eq!(mask_value("abcdefghijk"), "***********");
    }

    #[test]
    fn mask_value_never_panics_on_multibyte_edges() {
        assert_eq!(mask_value("éé-secret-value-ü€"), "éé...ü€");
        assert_eq!(mask_value("🔑🔑🔑🔑🔑🔑🔑🔑🔑🔑🔑🔑"), "🔑🔑...🔑🔑");
        assert_eq!(mask_value("ééééé"), "*****");
    }

    #[test]
    fn key_fingerprint_is_stable_and_16_hex() {
        let key = parse_secret(&generate_secret()).unwrap();
        let kid = key_fingerprint(&key);
        assert_eq!(kid.len(), 16, "KID is 16 hex chars");
        assert!(kid.chars().all(|c| c.is_ascii_hexdigit()));
        // Deterministic: the same key must yield the same KID across calls.
        assert_eq!(kid, key_fingerprint(&key));
    }

    #[test]
    fn key_fingerprint_differs_for_different_keys() {
        let a = parse_secret(&generate_secret()).unwrap();
        let b = parse_secret(&generate_secret()).unwrap();
        assert_ne!(key_fingerprint(&a), key_fingerprint(&b));
    }

    #[test]
    fn key_fingerprint_is_not_the_key_itself() {
        // A leaked KID must not be the key: different length (16 vs 64 hex).
        let hex = generate_secret();
        let key = parse_secret(&hex).unwrap();
        let kid = key_fingerprint(&key);
        assert_ne!(kid, hex);
        assert_ne!(kid.len(), hex.len());
    }

    #[test]
    fn key_fingerprint_hex_matches_byte_form_and_rejects_bad_hex() {
        let hex = generate_secret();
        let key = parse_secret(&hex).unwrap();
        assert_eq!(key_fingerprint_hex(&hex).unwrap(), key_fingerprint(&key));
        assert!(key_fingerprint_hex("nothex").is_err());
    }
}

/// Messages sealed by Kronn 0.15.4 (aes-gcm 0.10.3), kept verbatim: every
/// crate bump must still open them, so stored secrets survive the upgrade.
#[cfg(all(test, feature = "full-tests"))]
pub(crate) mod fixtures_0_15_4 {
    pub const KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    pub const PLAINTEXT: &str =
        "kronn 0.15.4 fixture: a secret sealed before the aes-gcm 0.11 bump";
    pub const SEALED: &str = "bQ7J6H8sJ+bH3lCpE/5bkvaOhUCPdMDU8WGlGYmoO3QTuPR5HWpUYWZX3cum3lQdgoDU0a1FW3esS6RaSEW6gkbKQKRYjzOt0YVjQdzGQpRXuENV48G4H8F3gOSThw==";
    pub const BYTES: &[u8] = b"fixture bytes \x00\x01\xff";
    pub const AAD: &[u8] = b"kronn-fixture-aad:project/42";
    pub const SEALED_AAD: &str = "CUpQL60cd20MuGjbPIXt96vQHRHIQz47Z39sp3rSFvVj/3djNauBea2Vf54W";
}

#[cfg(all(test, feature = "full-tests"))]
mod format_fixtures {
    use super::fixtures_0_15_4::*;
    use super::*;

    #[test]
    fn messages_sealed_by_0_15_4_still_open() {
        let key = parse_secret(KEY_HEX).unwrap();
        assert_eq!(decrypt(SEALED, &key).unwrap(), PLAINTEXT);
        assert_eq!(decrypt_bytes_aad(SEALED_AAD, &key, AAD).unwrap(), BYTES);
    }

    #[test]
    fn a_0_15_4_message_refuses_another_context() {
        let key = parse_secret(KEY_HEX).unwrap();
        assert!(decrypt_bytes_aad(SEALED_AAD, &key, b"kronn-fixture-aad:project/43").is_err());
        assert!(decrypt_bytes_aad(SEALED_AAD, &key, b"").is_err());
        let mut other = key;
        other[0] ^= 1;
        assert!(decrypt(SEALED, &other).is_err());
    }

    #[test]
    fn new_messages_keep_the_0_15_4_envelope() {
        let key = parse_secret(KEY_HEX).unwrap();
        // Standard base64 of a 12-byte nonce, the ciphertext, a 16-byte tag.
        for (old, new, len) in [
            (SEALED, encrypt(PLAINTEXT, &key).unwrap(), PLAINTEXT.len()),
            (
                SEALED_AAD,
                encrypt_bytes_aad(BYTES, &key, AAD).unwrap(),
                BYTES.len(),
            ),
        ] {
            assert_eq!(B64.decode(old).unwrap().len(), NONCE_LEN + len + 16);
            assert_eq!(B64.decode(&new).unwrap().len(), NONCE_LEN + len + 16);
        }
        let resealed = encrypt_bytes_aad(BYTES, &key, AAD).unwrap();
        assert_eq!(decrypt_bytes_aad(&resealed, &key, AAD).unwrap(), BYTES);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        // No matter the plaintext, encrypt→decrypt is lossless under the same key.
        #[test]
        fn roundtrip_any_plaintext(pt in ".{0,4096}", seed in any::<[u8; 32]>()) {
            let key = seed; // any 32 bytes is a valid AES-256 key
            let ct = encrypt(&pt, &key).unwrap();
            prop_assert_eq!(decrypt(&ct, &key).unwrap(), pt);
        }

        // AEAD integrity: flipping ANY single byte of the base64-decoded
        // (nonce||ct||tag) blob must make decryption FAIL — never yield a
        // different-but-valid plaintext. Generalises the two hand-written tamper
        // tests into "no bit-flip anywhere ever decrypts".
        #[test]
        fn any_single_byte_tamper_is_rejected(
            pt in ".{1,256}", seed in any::<[u8; 32]>(), idx in any::<usize>(), xor in 1u8..=255,
        ) {
            let key = seed;
            let ct_b64 = encrypt(&pt, &key).unwrap();
            let mut raw = B64.decode(&ct_b64).unwrap();
            let i = idx % raw.len();
            raw[i] ^= xor; // guaranteed-different byte
            let tampered = B64.encode(&raw);
            prop_assert!(decrypt(&tampered, &key).is_err());
        }

        // parse_secret accepts exactly well-formed 64-hex strings and the parsed
        // key roundtrips; any other length is rejected, never panics.
        #[test]
        fn parse_secret_accepts_only_valid_64_hex(bytes in any::<[u8; 32]>()) {
            let hex: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
            let key = parse_secret(&hex).unwrap();
            prop_assert_eq!(&key, &bytes);
            let ct = encrypt("x", &key).unwrap();
            prop_assert_eq!(decrypt(&ct, &key).unwrap(), "x".to_string());
        }

        #[test]
        fn parse_secret_rejects_wrong_length_hex(len in (0usize..128).prop_filter("not 64", |n| *n != 64)) {
            let hex = "a".repeat(len);
            prop_assert!(parse_secret(&hex).is_err());
        }
    }
}
