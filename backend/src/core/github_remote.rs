//! Detect GitHub remotes from project metadata or the local Git configuration.
use std::path::{Path, PathBuf};

// ─── Remote detection ───────────────────────────────────────────────────────

/// Normalize a repo URL for comparison (strip .git suffix, lowercase, strip protocol prefix)
pub fn normalize_repo_url(url: &str) -> String {
    url.to_lowercase()
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .replace("https://github.com/", "github:")
        .replace("https://gitlab.com/", "gitlab:")
        .replace("git@github.com:", "github:")
        .replace("git@gitlab.com:", "gitlab:")
        .to_string()
}

/// `owner/name` when `url` points at a repository on github.com (HTTPS, SSH or
/// scp-like form). GitHub Enterprise hosts are not github.com and return `None`.
pub fn github_repo_slug(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "https" | "http" | "ssh" | "git" | "git+ssh"
        ) {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let host = host.split(':').next()?;
        if !is_github_host(host) {
            return None;
        }
        path
    } else {
        // scp-like: [user@]github.com:owner/name.git
        let (authority, path) = url.split_once(':')?;
        let host = authority.rsplit('@').next()?;
        if !is_github_host(host) {
            return None;
        }
        path
    };
    let path = rest.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next().filter(|s| !s.is_empty())?;
    let name = parts.next().filter(|s| !s.is_empty())?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

fn is_github_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "github.com" || host == "www.github.com" || host == "ssh.github.com"
}

/// Remote URLs declared in a repository's git config, worktrees included.
pub fn git_remote_urls(repo: &Path) -> Vec<String> {
    let Some(config) = git_config_path(repo) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(config) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            (key.trim().eq_ignore_ascii_case("url")).then(|| value.trim().to_string())
        })
        .collect()
}

fn git_config_path(repo: &Path) -> Option<PathBuf> {
    let dot_git = repo.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git.join("config"));
    }
    // A worktree or submodule: `.git` is a file pointing at the real git dir.
    let pointer = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir = pointer.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = if Path::new(gitdir).is_absolute() {
        PathBuf::from(gitdir)
    } else {
        repo.join(gitdir)
    };
    let common = std::fs::read_to_string(gitdir.join("commondir"))
        .ok()
        .map(|common| gitdir.join(common.trim()))
        .unwrap_or(gitdir);
    Some(common.join("config"))
}

/// The project's remote is on github.com, read from `repo_url` or else the git config.
pub fn project_is_on_github(path: &str, repo_url: Option<&str>) -> bool {
    if repo_url
        .filter(|url| !url.trim().is_empty())
        .is_some_and(|url| github_repo_slug(url).is_some())
    {
        return true;
    }
    let resolved = crate::core::host_paths::resolve_host_path(path);
    git_remote_urls(&resolved)
        .iter()
        .any(|url| github_repo_slug(url).is_some())
}
