//! Shared files and assertions for config-copy and migration tests.
use crate::core::crypto;
use crate::core::keyvault::{KeyVault, SidecarFile};
use std::path::Path;

/// A data directory whose key file holds a key, as an installed Kronn's does.
pub fn dir_with_key() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let key = crypto::generate_secret();
    SidecarFile::in_dir(dir.path()).store(&key).unwrap();
    (dir, key)
}

pub fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// The files of `dir` (hidden temp files included, `skip` aside) whose bytes
/// hold one of `needles`.
pub fn files_holding(dir: &Path, needles: &[&str], skip: &[&str]) -> Vec<String> {
    names(dir)
        .into_iter()
        .filter(|n| !skip.contains(&n.as_str()))
        .filter(|n| {
            let bytes = std::fs::read(dir.join(n)).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            needles.iter().any(|needle| text.contains(needle))
        })
        .collect()
}

/// Credentials in the shapes a list of names misses: unusual names, values in
/// arrays, URLs, name/value tables.
pub const LEAKY: &str = "language = \"fr\"\n\
    pat = \"pat-clear\"\n\
    github_pat = \"ghpat-clear\"\n\
    cookie = \"cookie-clear\"\n\
    accesstoken = \"acc-clear\"\n\
    privatekey = \"pk-clear\"\n\
    OpenAIKey = \"oai-clear\"\n\
    database_url = \"postgres://user:dbpass-clear@db/app\"\n\
    webhook_url = \"https://hooks.example/T000/B000/hook-clear\"\n\n\
    [future]\n\
    args = [\"--api-key\", \"argkey-clear\"]\n\
    header = \"Authorization: Bearer bearer-clear\"\n\
    note = \"token ghp_tokenclear\"\n\
    endpoint = \"https://api.example/v1?api_key=query-clear\"\n\
    headers = [{ name = \"X-Api-Key\", value = \"nv-clear\" }]\n\n\
    [tokens]\nmistral = \"sk-mistral-clear\"\n";

/// A broken section whose multi-line string carries a credential line.
pub const BROKEN: &str =
    "language = \"fr\"\n[server\nnote = \"\"\"\napi_key = \"multi-clear\"\n\"\"\"\n\
    [[tokens.keys]]\nvalue = \"sk-broken-clear\"\n";

pub const NEEDLES: &[&str] = &[
    "pat-clear",
    "ghpat-clear",
    "cookie-clear",
    "acc-clear",
    "pk-clear",
    "oai-clear",
    "dbpass-clear",
    "hook-clear",
    "argkey-clear",
    "bearer-clear",
    "ghp_tokenclear",
    "query-clear",
    "nv-clear",
    "sk-mistral-clear",
    "multi-clear",
    "sk-broken-clear",
];

/// A data directory whose key file cannot be read (a directory stands where it
/// is): the stores hold a key that cannot be told from "no key".
pub fn dir_with_unreadable_key_store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(crate::core::keyvault::SIDECAR_FILENAME)).unwrap();
    dir
}
