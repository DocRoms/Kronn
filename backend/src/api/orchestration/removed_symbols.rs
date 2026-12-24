//! KT-1775 — what a delivery removed and did not add back since it left its
//! target, shown before its review. A reading of the diff's lines, not of the
//! language: it draws attention, it refuses nothing.

use super::RoomLang;
use crate::core::lane_git;
use crate::models::{RemovedSymbol, RemovedSymbolKind as Kind};
use std::collections::HashMap;
use std::path::Path;

/// Names written out in a room message; the stored delivery holds them all.
const SHOWN: usize = 30;
/// Characters of a name, title or path written out.
const LABEL_CHARS: usize = 120;

/// The symbols `head` removed since it left `target`; `None` when Git cannot say.
pub(super) async fn since(
    repo: std::path::PathBuf,
    target: String,
    head: String,
) -> Option<Vec<RemovedSymbol>> {
    tokio::task::spawn_blocking(move || read(&repo, &target, &head))
        .await
        .ok()
        .flatten()
}

fn read(repo: &Path, target: &str, head: &str) -> Option<Vec<RemovedSymbol>> {
    // Three dots: from the merge base, so what the target removed is not counted.
    let range = format!("{target}...{head}");
    let raw = lane_git::git_output_without_drivers(
        repo,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "-U0",
            "--end-of-options",
            &range,
            "--",
        ],
        b"",
    )?;
    Some(in_diff(&String::from_utf8_lossy(&raw)))
}

struct Definition {
    kind: Kind,
    name: String,
}

/// One side of the diff, `-` or `+`.
#[derive(Default)]
struct Side {
    found: Vec<RemovedSymbol>,
    left_in_hunk: usize,
    first_of_hunk: Option<usize>,
    test_attribute: bool,
}

impl Side {
    fn open(&mut self, lines: usize) {
        self.left_in_hunk = lines;
        self.first_of_hunk = None;
        self.test_attribute = false;
    }

    fn read(&mut self, path: &str, text: &str) {
        self.left_in_hunk = self.left_in_hunk.saturating_sub(1);
        if is_test_attribute(text) {
            self.test_attribute = true;
        } else if let Some(mut found) = definition(path, text) {
            if std::mem::take(&mut self.test_attribute) {
                found.kind = Kind::Test;
            }
            self.first_of_hunk.get_or_insert(self.found.len());
            self.found.push(RemovedSymbol {
                kind: found.kind,
                name: found.name,
                path: path.to_string(),
            });
        }
        // Git may start the hunk after the first test's attribute, which then
        // shows at its end.
        if self.left_in_hunk == 0 && self.test_attribute {
            if let Some(first) = self.first_of_hunk {
                self.found[first].kind = Kind::Test;
            }
        }
    }
}

fn in_diff(diff: &str) -> Vec<RemovedSymbol> {
    let (mut old, mut new) = (Side::default(), Side::default());
    let mut path = String::new();
    for line in diff.lines() {
        // Inside a hunk, a removed `-- x` is not a header.
        if old.left_in_hunk == 0 && new.left_in_hunk == 0 {
            if let Some((removed, added)) = line.strip_prefix("@@ ").and_then(hunk_lengths) {
                old.open(removed);
                new.open(added);
            } else if let Some(name) = line
                .strip_prefix("--- ")
                .or_else(|| line.strip_prefix("+++ "))
            {
                let name = name.trim_matches('"').trim_end_matches('\t');
                if let Some(name) = name.strip_prefix("a/").or_else(|| name.strip_prefix("b/")) {
                    path = name.to_string();
                }
            }
        } else if let Some(text) = line.strip_prefix('+') {
            new.read(&path, text);
        } else if let Some(text) = line.strip_prefix('-') {
            old.read(&path, text);
        }
    }
    // A test and a function of one name are two things.
    let key = |symbol: &RemovedSymbol| (symbol.kind == Kind::Test, symbol.name.clone());
    let mut added: HashMap<(bool, String), usize> = HashMap::new();
    for symbol in &new.found {
        *added.entry(key(symbol)).or_default() += 1;
    }
    let mut removed = old.found;
    removed.retain(|symbol| match added.get_mut(&key(symbol)) {
        Some(left) if *left > 0 => {
            *left -= 1;
            false
        }
        _ => true,
    });
    removed.sort_by_key(|symbol| symbol.kind != Kind::Test);
    removed
}

/// `-12,3 +12,0 @@ …` as `(3, 0)`.
fn hunk_lengths(header: &str) -> Option<(usize, usize)> {
    let mut ranges = header.split(' ');
    let mut length = |sign: char| {
        let range = ranges.next()?.strip_prefix(sign)?;
        match range.split_once(',') {
            Some((_, length)) => length.parse().ok(),
            None => Some(1),
        }
    };
    Some((length('-')?, length('+')?))
}

fn is_test_attribute(line: &str) -> bool {
    let line = line.trim_start();
    line.strip_prefix("#[")
        .and_then(|rest| rest.split(['(', ']']).next())
        .is_some_and(|name| name.ends_with("test"))
}

/// The function, test or public item a line of code defines.
fn definition(path: &str, line: &str) -> Option<Definition> {
    let extension = path.rsplit('/').next()?.rsplit_once('.')?.1;
    let javascript = matches!(
        extension,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte"
    );
    let known = javascript
        || matches!(
            extension,
            "rs" | "py"
                | "go"
                | "php"
                | "kt"
                | "kts"
                | "swift"
                | "rb"
                | "java"
                | "cs"
                | "scala"
                | "bats"
        );
    if !known {
        return None;
    }
    let mut rest = line.trim_start();
    if extension == "bats" {
        return quoted(rest.strip_prefix("@test ")?).map(|name| Definition {
            kind: Kind::Test,
            name,
        });
    }
    if javascript {
        for call in ["it", "test"] {
            let title = rest
                .strip_prefix(call)
                .map(|after| {
                    after
                        .strip_prefix(".only")
                        .or_else(|| after.strip_prefix(".skip"))
                        .unwrap_or(after)
                })
                .and_then(|after| after.strip_prefix('('))
                .and_then(quoted);
            if let Some(name) = title {
                return Some(Definition {
                    kind: Kind::Test,
                    name,
                });
            }
        }
    }
    let mut public = false;
    loop {
        if let Some(after) = rest.strip_prefix("pub(") {
            public = true;
            rest = after.split_once(')')?.1.trim_start();
            continue;
        }
        let (word, after) = rest.split_once(char::is_whitespace)?;
        let after = after.trim_start();
        match word {
            "pub" | "export" | "public" | "open" => public = true,
            "async" | "unsafe" | "default" | "declare" | "abstract" | "private" | "protected"
            | "internal" | "final" | "override" | "suspend" | "inline" | "sealed" | "data"
            | "partial" | "mutating" => {}
            "extern" => {
                rest = match after.strip_prefix('"') {
                    Some(abi) => abi.split_once('"')?.1.trim_start(),
                    None => after,
                };
                continue;
            }
            "static" | "const"
                if ["fn ", "function ", "func ", "async ", "unsafe ", "extern "]
                    .iter()
                    .any(|next| after.starts_with(next)) => {}
            "fn" | "function" | "function*" | "def" | "func" | "fun" => {
                // A Go method names its receiver first.
                let after = match after.strip_prefix('(') {
                    Some(receiver) if extension == "go" => receiver.split_once(')')?.1,
                    _ => after,
                };
                let name = identifier(after.trim_start())?;
                let test = match extension {
                    "py" => name.starts_with("test_"),
                    "go" => name.starts_with("Test") && path.ends_with("_test.go"),
                    "php" | "rb" | "swift" => name.starts_with("test"),
                    _ => false,
                };
                return Some(Definition {
                    kind: if test { Kind::Test } else { Kind::Function },
                    name,
                });
            }
            "struct" | "enum" | "trait" | "union" | "type" | "class" | "interface" | "record"
            | "mod" | "const" | "static" | "let" | "var" => {
                let name = identifier(after)?;
                let shown = match extension {
                    "go" => name.starts_with(char::is_uppercase) && !line.starts_with([' ', '\t']),
                    "py" | "rb" | "php" | "kt" | "swift" | "scala" => {
                        matches!(word, "class" | "struct" | "enum" | "trait" | "interface")
                    }
                    _ => public,
                };
                let function = javascript && word == "const" && after.contains("=>");
                return (shown || function).then_some(Definition {
                    kind: if function { Kind::Function } else { Kind::Item },
                    name,
                });
            }
            _ => return None,
        }
        rest = after;
    }
}

fn identifier(text: &str) -> Option<String> {
    let name: String = text
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
        .collect();
    (!name.is_empty()).then_some(name)
}

fn quoted(text: &str) -> Option<String> {
    let mark = text
        .chars()
        .next()
        .filter(|c| matches!(c, '\'' | '"' | '`'))?;
    let title = text[1..].split(mark).next()?;
    (!title.is_empty()).then(|| title.to_string())
}

/// `test `name` (path)`. Both come from the repository: shown as plain text,
/// they mention nobody and format nothing.
fn label(symbol: &RemovedSymbol) -> String {
    let kind = match symbol.kind {
        Kind::Test => "test",
        Kind::Function => "function",
        Kind::Item => "public item",
    };
    format!("{kind} `{}` ({})", plain(&symbol.name), plain(&symbol.path))
}

fn plain(text: &str) -> String {
    let mut shown: String = text
        .chars()
        .take(LABEL_CHARS)
        .map(|c| match c {
            '`' | '<' | '>' | '[' | ']' | '*' => '\'',
            // A full-width sign reads the same and names no one.
            '@' => '＠',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    if text.chars().nth(LABEL_CHARS).is_some() {
        shown.push('…');
    }
    shown
}

/// The first symbols, then how many more there are.
pub fn labels(removed: &[RemovedSymbol]) -> Vec<String> {
    let mut lines: Vec<String> = removed.iter().take(SHOWN).map(label).collect();
    if removed.len() > SHOWN {
        lines.push(format!("… +{}", removed.len() - SHOWN));
    }
    lines
}

/// The review request's paragraph; `None` when nothing was removed.
pub(super) fn notice(removed: Option<&[RemovedSymbol]>, lang: RoomLang) -> Option<String> {
    let Some(removed) = removed else {
        return Some(
            lang.pick(
                "⚠️ Les suppressions de cette livraison n'ont pas pu être relevées : cherchez-les dans le diff.",
                "⚠️ What this delivery removed could not be listed: look for it in the diff.",
                "⚠️ No se pudo listar lo que esta entrega elimina: búscalo en el diff.",
                "⚠️ 无法列出此交付删除的内容：请在 diff 中查找。",
            )
            .to_string(),
        );
    };
    if removed.is_empty() {
        return None;
    }
    let total = removed.len();
    let tests = removed.iter().filter(|s| s.kind == Kind::Test).count();
    let mut text = lang.pick(
        format!("⚠️ Supprimés depuis la branche cible et non rajoutés ({total}, dont {tests} test(s)) ; vérifiez que chacun relève du ticket :"),
        format!("⚠️ Removed since the target branch and not added back ({total}, {tests} test(s) among them); check that each belongs to the ticket:"),
        format!("⚠️ Eliminados desde la rama de destino y no añadidos de nuevo ({total}, {tests} prueba(s) entre ellos); comprueba que cada uno corresponde al ticket:"),
        format!("⚠️ 自目标分支以来已删除且未重新添加（共 {total} 个，其中 {tests} 个测试）；请确认每一项都属于该任务："),
    );
    for line in labels(removed) {
        text.push_str("\n- ");
        text.push_str(&line);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(diff: &str) -> Vec<String> {
        in_diff(diff).iter().map(label).collect()
    }

    #[test]
    fn removals_are_listed_tests_first_and_a_move_is_not() {
        let diff = "\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,9 +0,0 @@
-pub(crate) async fn probe_auth(x: u8) {
--- not a header
-}
-pub struct Preflight {
-struct Hidden;
-fn moved() {}
-// fn in_a_comment() {}
-#[tokio::test(flavor = \"current_thread\")]
-async fn checks_auth() {}
@@ -30 +20,2 @@ mod x
-pub const LIMIT: u8 = 1;
+pub const LIMIT: u8 = 2;
+    fn moved() {}
";
        assert_eq!(
            names(diff),
            [
                "test `checks_auth` (src/a.rs)",
                "function `probe_auth` (src/a.rs)",
                "public item `Preflight` (src/a.rs)",
            ]
        );
    }

    #[test]
    fn a_function_of_the_same_name_does_not_replace_a_test() {
        let diff = "\
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,4 +1,3 @@
-#[test]
-fn login() {}
-#[test]
-fn moved() {}
+fn login() {}
+#[test]
+fn moved() {}
";
        assert_eq!(names(diff), ["test `login` (src/a.rs)"]);
    }

    #[test]
    fn a_title_from_the_repository_stays_plain_and_short() {
        let title = format!("asks @codex-cli `now` <b>\u{7}{}", "x".repeat(400));
        let diff = format!(
            "--- a/ui/a.test.ts\n+++ b/ui/a.test.ts\n@@ -1 +0,0 @@\n-it(\"{title}\", () => {{\n"
        );
        let shown = names(&diff).remove(0);
        assert!(
            shown.starts_with("test `asks ＠codex-cli 'now' 'b' xxx"),
            "{shown}"
        );
        assert!(shown.ends_with("x…` (ui/a.test.ts)"), "{shown}");
        assert!(shown.chars().count() < 160, "{shown}");
    }

    #[test]
    fn a_hunk_that_ends_on_the_next_test_attribute_removed_a_test() {
        let diff = "\
--- a/src/a.rs
+++ b/src/a.rs
@@ -5,4 +4,0 @@
-fn first() {
-}
-
-    #[test]
";
        assert_eq!(names(diff), ["test `first` (src/a.rs)"]);
    }

    #[test]
    fn a_deleted_file_and_other_languages_are_read() {
        let diff = "\
--- a/tests/test_x.py
+++ /dev/null
@@ -1,3 +0,0 @@
-async def test_login(client):
-    def helper():
-class Client:
--- a/ui/a.test.tsx
+++ b/ui/a.test.tsx
@@ -1,4 +0,0 @@
-  it('keeps the draft', async () => {
-export const save = async () => {
-const local = 3;
-  function* walk() {
--- a/pkg/a_test.go
+++ b/pkg/a_test.go
@@ -1,2 +0,0 @@
-func TestOpen(t *testing.T) {
-func (s *Store) Close() error {
--- a/README.md
+++ b/README.md
@@ -1 +0,0 @@
-function of the page
";
        assert_eq!(
            names(diff),
            [
                "test `test_login` (tests/test_x.py)",
                "test `keeps the draft` (ui/a.test.tsx)",
                "test `TestOpen` (pkg/a_test.go)",
                "function `helper` (tests/test_x.py)",
                "public item `Client` (tests/test_x.py)",
                "function `save` (ui/a.test.tsx)",
                "function `walk` (ui/a.test.tsx)",
                "function `Close` (pkg/a_test.go)",
            ]
        );
    }

    #[test]
    fn the_notice_says_nothing_only_when_nothing_was_removed() {
        assert_eq!(notice(Some(&[]), RoomLang::En), None);
        assert!(notice(None, RoomLang::En)
            .unwrap()
            .contains("could not be listed"));
        let many: Vec<_> = (0..SHOWN + 2)
            .map(|n| RemovedSymbol {
                kind: Kind::Function,
                name: format!("f{n}"),
                path: "a.rs".into(),
            })
            .collect();
        let text = notice(Some(&many), RoomLang::Fr).unwrap();
        assert!(
            text.contains("`f0` (a.rs)") && text.ends_with("… +2"),
            "{text}"
        );
    }
}
