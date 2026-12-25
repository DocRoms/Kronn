//! KT-2385 — project folders read with one platform's path rules, as
//! `std::path::Path` reads them there. Pure, so the Windows rules stay
//! testable on any host; callers pass [`PathFlavour::NATIVE`].

/// Which platform's path rules apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathFlavour {
    /// `/` is the only separator; `\` is a file-name character.
    Unix,
    /// `/` and `\` separate; a path may start with `C:` or `\\server\share`.
    Windows,
}

impl PathFlavour {
    /// The host's rules.
    #[cfg(windows)]
    pub const NATIVE: Self = Self::Windows;
    /// The host's rules.
    #[cfg(not(windows))]
    pub const NATIVE: Self = Self::Unix;

    fn is_separator(self, byte: u8) -> bool {
        byte == b'/' || (self == Self::Windows && byte == b'\\')
    }

    fn separator(self) -> char {
        match self {
            Self::Unix => '/',
            Self::Windows => '\\',
        }
    }
}

/// A path split into its root (`/`, `C:\`, `\\server\share\`, empty when
/// relative) and the byte ranges of its named components.
struct Split<'a> {
    path: &'a str,
    root_len: usize,
    components: Vec<(usize, usize)>,
}

impl<'a> Split<'a> {
    fn new(path: &'a str, flavour: PathFlavour) -> Self {
        let bytes = path.as_bytes();
        let root_len = root_len(bytes, flavour);
        let mut components = Vec::new();
        let mut start = root_len;
        for end in root_len..=bytes.len() {
            if end == bytes.len() || flavour.is_separator(bytes[end]) {
                // `.` names the folder it is in, as `Path::components` reads it.
                if end > start && &path[start..end] != "." {
                    components.push((start, end));
                }
                start = end + 1;
            }
        }
        Self {
            path,
            root_len,
            components,
        }
    }

    fn name(&self, index: usize) -> &'a str {
        let (start, end) = self.components[index];
        &self.path[start..end]
    }

    /// The root without its trailing separators, and whether it had one:
    /// `C:` (relative to that drive's folder) is not `C:\`.
    fn root_key(&self, flavour: PathFlavour) -> (String, bool) {
        let root = &self.path[..self.root_len];
        let trimmed =
            root.trim_end_matches(|c: char| c.is_ascii() && flavour.is_separator(c as u8));
        let key = match flavour {
            PathFlavour::Unix => String::new(),
            PathFlavour::Windows => trimmed.replace('/', "\\").to_ascii_lowercase(),
        };
        (key, trimmed.len() != root.len())
    }
}

/// The length of the root `path` starts with.
fn root_len(bytes: &[u8], flavour: PathFlavour) -> usize {
    let is_sep = |byte: u8| flavour.is_separator(byte);
    let skip_separators = |mut pos: usize| {
        while pos < bytes.len() && is_sep(bytes[pos]) {
            pos += 1;
        }
        pos
    };
    let skip_name = |mut pos: usize| {
        while pos < bytes.len() && !is_sep(bytes[pos]) {
            pos += 1;
        }
        pos
    };
    if flavour == PathFlavour::Windows {
        if bytes.len() >= 2 && is_sep(bytes[0]) && is_sep(bytes[1]) {
            // `\\server\share`, `\\?\C:`, `\\?\UNC\server\share`, `\\.\device`.
            let mut pos = 2;
            let mut names = 2;
            if bytes.len() >= 4 && matches!(bytes[2], b'?' | b'.') && is_sep(bytes[3]) {
                pos = 4;
                let next = &bytes[pos..skip_name(pos)];
                names = if next.eq_ignore_ascii_case(b"UNC") {
                    3
                } else {
                    1
                };
            }
            for _ in 0..names {
                pos = skip_separators(skip_name(pos));
            }
            return pos;
        }
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return skip_separators(2);
        }
    }
    skip_separators(0)
}

fn same_root(a: &Split, b: &Split, flavour: PathFlavour) -> bool {
    let (a_key, a_rooted) = a.root_key(flavour);
    let (b_key, b_rooted) = b.root_key(flavour);
    a_key == b_key && a_rooted == b_rooted && (a.root_len > 0) == (b.root_len > 0)
}

/// The folder above every path, compared component by component: never a
/// project's own folder (a lone project, or one holding the others, gives the
/// folder above it) and never a bare root. Spelled as the first path spells it.
pub(crate) fn common_parent(paths: &[&str], flavour: PathFlavour) -> Option<String> {
    let split: Vec<Split> = paths.iter().map(|p| Split::new(p, flavour)).collect();
    let first = split.first()?;
    if first.root_len == 0 || split.iter().any(|s| !same_root(first, s, flavour)) {
        return None;
    }
    let mut len = first.components.len();
    for other in &split[1..] {
        len = len.min(other.components.len());
        len = (0..len)
            .find(|&i| other.name(i) != first.name(i))
            .unwrap_or(len);
    }
    if split.iter().any(|s| s.components.len() == len) {
        len = len.checked_sub(1)?;
    }
    if len == 0 {
        return None;
    }
    Some(first.path[..first.components[len - 1].1].to_string())
}

/// `path` without the separators after its last name; a bare root stays whole.
pub(crate) fn trim_trailing_separators(path: &str, flavour: PathFlavour) -> &str {
    let bytes = path.as_bytes();
    let root = root_len(bytes, flavour);
    let mut end = bytes.len();
    while end > root && flavour.is_separator(bytes[end - 1]) {
        end -= 1;
    }
    &path[..end]
}

/// `parent` joined with one folder name, spelled as `Path::join` spells it.
pub fn join(parent: &str, name: &str, flavour: PathFlavour) -> String {
    let bytes = parent.as_bytes();
    let ends_with_separator = bytes.last().is_some_and(|&b| flavour.is_separator(b));
    // `C:` joins as `C:name`, relative to that drive's current folder.
    let bare_drive =
        flavour == PathFlavour::Windows && root_len(bytes, flavour) == 2 && bytes.len() == 2;
    if parent.is_empty() || ends_with_separator || bare_drive {
        format!("{parent}{name}")
    } else {
        format!("{parent}{}{name}", flavour.separator())
    }
}

/// A folder a hard delete never removes: a root (`/`, `C:\`, `\\server\share`,
/// or no folder at all), one of `homes`, or a folder above one. Compared
/// ignoring case: one refusal too many costs a manual delete, one too few a home.
pub(crate) fn is_protected_folder(path: &str, homes: &[&str], flavour: PathFlavour) -> bool {
    let target = Split::new(path, flavour);
    if target.components.is_empty() {
        return true;
    }
    homes.iter().any(|home| {
        let home = Split::new(home, flavour);
        // A relative home has no fixed folders above it: only itself is refused.
        let reach = if home.root_len > 0 {
            target.components.len() <= home.components.len()
        } else {
            target.components.len() == home.components.len()
        };
        reach
            && same_root(&target, &home, flavour)
            && (0..target.components.len())
                .all(|i| target.name(i).to_lowercase() == home.name(i).to_lowercase())
    })
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::PathFlavour::{Unix, Windows};
    use super::*;

    fn names(path: &str, flavour: PathFlavour) -> Vec<&str> {
        let split = Split::new(path, flavour);
        (0..split.components.len()).map(|i| split.name(i)).collect()
    }

    /// The host's flavour reads and joins paths exactly as `std::path::Path` does.
    #[test]
    fn the_native_flavour_reads_and_joins_as_path_does() {
        let paths = [
            "/home/me/Repos/site",
            "/home/me//Repos/./site/",
            r"/home/me/we\ird",
            "/srv/repos/",
            "relative/dir",
            r"C:\Users\me\Repos",
            "C:/Users/me/Repos/",
            r"\\srv\share\a",
            "C:",
            "",
        ];
        for path in paths {
            let std_names: Vec<String> = std::path::Path::new(path)
                .components()
                .filter_map(|c| match c {
                    std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect();
            assert_eq!(names(path, PathFlavour::NATIVE), std_names, "{path:?}");
            assert_eq!(
                join(path, "site", PathFlavour::NATIVE),
                std::path::Path::new(path).join("site").to_string_lossy(),
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_backslash_separates_only_on_windows() {
        assert_eq!(names(r"/home/me/we\ird", Unix), ["home", "me", r"we\ird"]);
        assert_eq!(
            names(r"/home/me/we\ird", Windows),
            ["home", "me", "we", "ird"]
        );
        assert_eq!(
            common_parent(&[r"/home/me/we\ird"], Unix).as_deref(),
            Some("/home/me")
        );
        assert_eq!(
            common_parent(&[r"/home/me/Repos/a\b", "/home/me/Repos/c"], Unix).as_deref(),
            Some("/home/me/Repos")
        );
    }

    #[test]
    fn windows_paths_have_a_common_parent_in_their_own_spelling() {
        let siblings = [r"C:\Users\me\Repos\a", r"C:\Users\me\Repos\b"];
        assert_eq!(
            common_parent(&siblings, Windows).as_deref(),
            Some(r"C:\Users\me\Repos")
        );
        assert_eq!(
            common_parent(&[r"C:\Users\me\Repos\a\"], Windows).as_deref(),
            Some(r"C:\Users\me\Repos")
        );
        let mixed = [r"C:\Users\me\Repos\a", "c:/Users/me/Repos/b"];
        assert_eq!(
            common_parent(&mixed, Windows).as_deref(),
            Some(r"C:\Users\me\Repos")
        );
        assert_eq!(
            common_parent(&[r"\\srv\share\a", r"\\srv\share\b"], Windows),
            None,
            "a share's root is no parent"
        );
        assert_eq!(common_parent(&[r"C:\a", r"D:\b"], Windows), None);
        assert_eq!(
            common_parent(&[r"C:\a"], Windows),
            None,
            "never a drive root"
        );
        // On Unix the same strings are one folder name each, under no root.
        assert_eq!(common_parent(&siblings, Unix), None);
    }

    #[test]
    fn unix_paths_have_a_common_parent_component_by_component() {
        assert_eq!(
            common_parent(&["/home/me/Repos/site"], Unix).as_deref(),
            Some("/home/me/Repos")
        );
        assert_eq!(common_parent(&["/site"], Unix), None, "never the root");
        assert_eq!(
            common_parent(&["/home/me/Repos/site", "/home/me/Repos/site/blog"], Unix).as_deref(),
            Some("/home/me/Repos")
        );
        assert_eq!(
            common_parent(&["/a//x", "/a//y"], Unix).as_deref(),
            Some("/a")
        );
        assert_eq!(
            common_parent(&["/home/me/Repos", "/home/me/Repos-old/x"], Unix).as_deref(),
            Some("/home/me"),
            "a name prefix is no folder"
        );
        assert_eq!(common_parent(&["relative/a", "relative/b"], Unix), None);
    }

    #[test]
    fn a_join_adds_one_separator_of_the_flavour() {
        assert_eq!(join("/srv/repos", "site", Unix), "/srv/repos/site");
        assert_eq!(join("/srv/repos/", "site", Unix), "/srv/repos/site");
        assert_eq!(join(r"C:\Repos", "site", Windows), r"C:\Repos\site");
        assert_eq!(join("C:/Repos/", "site", Windows), "C:/Repos/site");
        assert_eq!(join(r"\\srv\share", "site", Windows), r"\\srv\share\site");
        assert_eq!(join("C:", "site", Windows), "C:site");
        assert_eq!(join(r"C:\Repos", "site", Unix), r"C:\Repos/site");
    }

    /// Every root a hard delete refuses, in both flavours.
    #[test]
    fn roots_homes_and_their_ancestors_are_protected_in_both_flavours() {
        for flavour in [Unix, Windows] {
            for root in ["/", "//", "", "."] {
                assert!(
                    is_protected_folder(root, &[], flavour),
                    "{root:?} {flavour:?}"
                );
            }
            let home = "/home/me";
            for path in ["/home/me", "/home/me/", "/home", "/HOME/Me"] {
                assert!(
                    is_protected_folder(path, &[home], flavour),
                    "{path:?} {flavour:?}"
                );
            }
            for path in ["/home/me/Repos", "/home/mex", "/srv"] {
                assert!(
                    !is_protected_folder(path, &[home], flavour),
                    "{path:?} {flavour:?}"
                );
            }
        }
        for root in [
            r"C:\",
            "C:",
            "c:/",
            r"\\srv\share",
            r"\\srv\share\",
            r"\\srv",
            r"\\?\C:\",
            r"\\?\UNC\srv\share",
            r"\",
        ] {
            assert!(is_protected_folder(root, &[], Windows), "{root:?}");
        }
        let home = r"C:\Users\me";
        for path in [
            r"C:\Users\me",
            r"c:\users\ME\",
            "C:/Users",
            r"C:\Users\me\.",
        ] {
            assert!(is_protected_folder(path, &[home], Windows), "{path:?}");
        }
        for path in [r"C:\Users\me\Documents", r"D:\Users\me", r"C:\Users\mex"] {
            assert!(!is_protected_folder(path, &[home], Windows), "{path:?}");
        }
        // On Unix a backslash is a name character: `C:\` is one folder name.
        assert!(!is_protected_folder(r"C:\", &[], Unix));
    }

    /// A relative home is refused as itself, as d638668e3 refused it; it names
    /// no fixed folder above it.
    #[test]
    fn a_relative_home_is_refused_as_itself() {
        for flavour in [Unix, Windows] {
            for path in ["me", "me/", "./me", "ME"] {
                assert!(
                    is_protected_folder(path, &["me"], flavour),
                    "{path:?} {flavour:?}"
                );
            }
            assert!(
                is_protected_folder("a/me", &["a/me"], flavour),
                "{flavour:?}"
            );
            for path in ["a", "me/Repos", "/me"] {
                assert!(
                    !is_protected_folder(path, &["a/me", "me"], flavour),
                    "{path:?} {flavour:?}"
                );
            }
        }
    }

    /// Extra separators after the last name go; a root stays whole.
    #[test]
    fn trailing_separators_are_trimmed_down_to_the_root() {
        assert_eq!(trim_trailing_separators("/srv/repos//", Unix), "/srv/repos");
        assert_eq!(trim_trailing_separators("/srv/repos", Unix), "/srv/repos");
        assert_eq!(trim_trailing_separators("/", Unix), "/");
        assert_eq!(trim_trailing_separators("//", Unix), "//");
        assert_eq!(
            trim_trailing_separators(r"C:\Repos\/", Windows),
            r"C:\Repos"
        );
        assert_eq!(trim_trailing_separators(r"C:\", Windows), r"C:\");
        assert_eq!(
            trim_trailing_separators(r"\\srv\share\", Windows),
            r"\\srv\share\"
        );
        assert_eq!(trim_trailing_separators(r"C:\Repos\", Unix), r"C:\Repos\");
    }
}
