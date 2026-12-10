//! The Ollama endpoint, below every layer that reaches it: agent detection
//! probes it (KT-2336) and the runner and the health probe call it.

/// True when `host` is a bind-all address: the instance is reachable from
/// other machines (LAN / Tailscale), not just localhost.
pub fn is_exposed_host(host: &str) -> bool {
    host == "0.0.0.0" || host == "::"
}

/// Resolve the Ollama API base URL.
/// Priority: OLLAMA_HOST env var > Docker heuristic > localhost.
pub fn ollama_base_url() -> String {
    if let Ok(host) = crate::core::child_env::var("OLLAMA_HOST") {
        if !host.is_empty() && !is_exposed_host(&host) {
            if host.starts_with("http://") || host.starts_with("https://") {
                return host;
            }
            return format!("http://{}", host);
        }
    }
    if crate::core::env::is_docker() {
        "http://host.docker.internal:11434".to_string()
    } else {
        "http://localhost:11434".to_string()
    }
}
