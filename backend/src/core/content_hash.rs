//! Byte digests shared by the host and the repository scanner.
use sha2::{Digest, Sha256};

/// Inner helper that computes the hex SHA-256 of a byte slice. Exposed
/// so tests can pin the exact byte-to-hex contract.
pub fn sha256_of_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let result = hasher.finalize();
    // sha2 0.11 returns `hybrid_array::Array<u8, _>` instead of
    // `GenericArray<u8, _>`. The new type does not implement `LowerHex`,
    // so `format!("{:x}", _)` no longer compiles. Use `result.iter()`
    // and a manual hex encoding (no extra dep).
    result.iter().map(|b| format!("{:02x}", b)).collect()
}
