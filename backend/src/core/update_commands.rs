//! The upgrade command shown for RTK and ccusage, read from where their
//! executable resolves (KT-1956). A command for another install method would
//! put a second copy on the machine that the first keeps masking, so an
//! install Kronn cannot place gets no command at all.

use std::path::Path;

/// RTK's own install script; `main` answers 404 (README, 06/12/2026).
pub const RTK_INSTALL_SCRIPT_CMD: &str =
    "curl -fsSL https://raw.githubusercontent.com/rtk-ai/rtk/refs/heads/master/install.sh | sh";

/// The executable's path and, for a symlink, its target: a Homebrew or npm
/// install is a link into the package (dangling in Docker, where the host's
/// Cellar is not mounted, but `read_link` still reads it).
fn install_text(executable: &Path) -> String {
    let mut text = executable.to_string_lossy().into_owned();
    if let Ok(target) = std::fs::read_link(executable) {
        text.push('\n');
        text.push_str(&target.to_string_lossy());
    }
    text.replace('\\', "/")
}

fn is_homebrew(text: &str) -> bool {
    text.contains("/Cellar/") || text.contains("/opt/homebrew/") || text.contains("/.linuxbrew/")
}

/// RTK documents Homebrew (`rtk`, or the tap's `rtk-oss`), WinGet and its
/// script, not cargo: a cargo build gets no command.
pub fn rtk_update_command(executable: Option<&Path>) -> Option<String> {
    let text = executable.map(install_text).unwrap_or_default();
    let command = if text.contains("/Cellar/rtk-oss/") {
        "brew upgrade rtk-oss"
    } else if is_homebrew(&text) {
        "brew upgrade rtk"
    } else if text.to_ascii_lowercase().contains("/microsoft/winget/") {
        "winget upgrade rtk-ai.rtk"
    } else if text.contains("/.cargo/bin/") {
        return None;
    } else {
        RTK_INSTALL_SCRIPT_CMD
    };
    Some(command.to_string())
}

/// `latest` pins the package-runner caches to that exact release: a cached
/// `ccusage@latest` can keep serving the copy it already holds.
pub fn ccusage_update_command(executable: &Path, latest: Option<&str>) -> Option<String> {
    let text = install_text(executable);
    let spec = format!("ccusage@{}", latest.unwrap_or("latest"));
    let command = if is_homebrew(&text) {
        "brew upgrade ccusage".to_string()
    } else if text.contains("/_npx/") {
        format!("npx --yes {spec} --version")
    } else if text.contains("/pnpm/dlx/") {
        format!("pnpm dlx {spec} --version")
    } else if text.contains("/.bun/install/cache/") {
        format!("bunx {spec} --version")
    } else if text.contains("/.bun/") {
        format!("bun add -g {spec}")
    } else if text.contains("/pnpm/") {
        format!("pnpm add -g {spec}")
    } else if text.contains("/node_modules/") || text.contains("/npm/") {
        format!("npm install -g {spec}")
    } else {
        return None;
    };
    Some(command)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn rtk_gets_the_command_of_the_way_it_was_installed() {
        let cases = [
            ("/opt/homebrew/bin/rtk", Some("brew upgrade rtk")),
            (
                "/usr/local/Cellar/rtk/1.2.0/bin/rtk",
                Some("brew upgrade rtk"),
            ),
            (
                "/home/linuxbrew/.linuxbrew/bin/rtk",
                Some("brew upgrade rtk"),
            ),
            (
                "/opt/homebrew/Cellar/rtk-oss/1.2.0/bin/rtk",
                Some("brew upgrade rtk-oss"),
            ),
            (
                r"C:\Users\a\AppData\Local\Microsoft\WinGet\Links\rtk.exe",
                Some("winget upgrade rtk-ai.rtk"),
            ),
            ("/home/a/.cargo/bin/rtk", None),
            ("/home/a/.local/bin/rtk", Some(RTK_INSTALL_SCRIPT_CMD)),
        ];
        for (path, expected) in cases {
            assert_eq!(
                rtk_update_command(Some(Path::new(path))).as_deref(),
                expected,
                "{path}"
            );
        }
        assert_eq!(
            rtk_update_command(None).as_deref(),
            Some(RTK_INSTALL_SCRIPT_CMD)
        );
        // The script lives on `master`: the `main` URL answered 404 (KT-1956).
        assert!(RTK_INSTALL_SCRIPT_CMD.contains("/rtk-ai/rtk/refs/heads/master/install.sh"));
    }

    #[cfg(unix)] // builds a dangling symlink through std::os::unix
    #[test]
    fn a_symlink_into_the_cellar_reads_as_homebrew_even_when_it_dangles() {
        let dir = tempfile::tempdir().expect("tempdir");
        let link = dir.path().join("rtk");
        std::os::unix::fs::symlink("../Cellar/rtk/1.2.0/bin/rtk", &link).expect("symlink");
        assert_eq!(
            rtk_update_command(Some(&link)).as_deref(),
            Some("brew upgrade rtk")
        );
    }

    #[test]
    fn ccusage_gets_the_command_of_the_tool_that_installed_it() {
        let home = PathBuf::from("/Users/a");
        let cases = [
            (
                home.join(".npm/_npx/9f1/node_modules/@ccusage/ccusage-darwin-arm64/bin/ccusage"),
                Some("npx --yes ccusage@20.0.51 --version"),
            ),
            (
                home.join("Library/Caches/pnpm/dlx/abc/node_modules/.bin/ccusage"),
                Some("pnpm dlx ccusage@20.0.51 --version"),
            ),
            (
                home.join(".bun/install/cache/ccusage@20.0.42/bin/ccusage"),
                Some("bunx ccusage@20.0.51 --version"),
            ),
            (
                home.join(".bun/bin/ccusage"),
                Some("bun add -g ccusage@20.0.51"),
            ),
            (
                home.join("Library/pnpm/ccusage"),
                Some("pnpm add -g ccusage@20.0.51"),
            ),
            (
                home.join(".nvm/versions/node/v22.1.0/lib/node_modules/ccusage/dist/index.js"),
                Some("npm install -g ccusage@20.0.51"),
            ),
            (
                PathBuf::from(r"C:\Users\a\AppData\Roaming\npm\ccusage.cmd"),
                Some("npm install -g ccusage@20.0.51"),
            ),
            (
                PathBuf::from("/opt/homebrew/bin/ccusage"),
                Some("brew upgrade ccusage"),
            ),
            (PathBuf::from("/srv/tools/ccusage"), None),
        ];
        for (path, expected) in cases {
            assert_eq!(
                ccusage_update_command(&path, Some("20.0.51")).as_deref(),
                expected,
                "{}",
                path.display()
            );
        }
        assert_eq!(
            ccusage_update_command(&home.join(".npm/_npx/9f1/node_modules/.bin/ccusage"), None)
                .as_deref(),
            Some("npx --yes ccusage@latest --version")
        );
    }
}
