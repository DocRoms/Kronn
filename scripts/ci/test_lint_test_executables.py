"""KT-2381: keep direct writes out of executable test fixtures."""
import unittest
from pathlib import Path

from lint_test_executables import findings


class TestExecutableWrites(unittest.TestCase):
    def check(self, code, lines, path="backend/src/fixture_test.rs"):
        self.assertEqual(list(findings(Path(path), code)), lines)

    def test_planted_executable_in_an_inline_module(self):
        self.check(r'''
#[cfg(all(unix, test))]
mod tests {
    fn stub(path: &Path) {
        std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
''', [5], "backend/src/tool.rs")

    def test_multiline_write_and_separate_mode(self):
        self.check(r'''
fn stub() {
    fs::write(
        bin.join("npx"), r#"#!/bin/sh
echo "ok"
"#,
    ).unwrap();
    let mode = fs::Permissions::from_mode(0o700);
    fs::set_permissions(bin.join("npx"), mode).unwrap();
}
''', [3], "backend/tests/cli.rs")

    def test_create_and_mutated_permissions(self):
        self.check(r'''
#[tokio::test]
async fn fixture() {
    let mut file = File::create(&path).unwrap();
    file.write_all(script).unwrap();
    let mut perms = file.metadata().unwrap().permissions();
    perms.set_mode(0o751);
    fs::set_permissions(&path, perms).unwrap();
}
''', [4], "backend/src/cli.rs")

    def test_in_place_rewrites_inherit_the_mode(self):
        self.check(r'''
fn stub() {
    let path = fake_cli(dir, "3.1");
    fs::write(&path, script).unwrap();
    write_executable(&tool, initial);
    fs::write(&tool, changed).unwrap();
    write_executable_with_mode(&private_tool, initial, 0o700);
    fs::write(&private_tool, changed).unwrap();
}
''', [4, 6, 8])

    def test_write_and_chmod_with_an_independent_mode(self):
        self.check(r'''
fn stub() {
    std::fs::write(bin.join("cli"), script).unwrap();
    let mode = Permissions::from_mode(0o700);
    std::fs::set_permissions(bin.join("cli"), mode).unwrap();
}
''', [3], "backend/tests/cli.rs")

    def test_open_options_with_executable_mode(self):
        self.check(r'''
fn stub() {
    File::options().create(true).write(true).mode(0o755).open(&script).unwrap();
}
''', [3])

    def test_permission_test_that_never_runs_its_file(self):
        self.check(r'''
#[test]
fn copy_preserves_src_mode_and_stays_create_only() {
    fs::write(&src, text).unwrap();
    fs::set_permissions(&src, Permissions::from_mode(0o755)).unwrap();
    fs::write(&other, text).unwrap();
    fs::set_permissions(&other, Permissions::from_mode(0o755)).unwrap();
}
''', [6], "backend/src/core/fs_guard.rs")

    def test_ignore_unrelated_files_nonexecutables_and_literals(self):
        self.check(r'''
fn fixture() {
    fs::write(dir.join("notes"), "hello").unwrap();
    fs::set_permissions(dir.join("notes"), Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(dir.join("other"), Permissions::from_mode(0o755)).unwrap();
    crate::core::test_mode::write_executable(&tool, "#!/bin/sh");
    // fs::write(&tool, script).unwrap();
    let comment = r#"fs::write(&tool, script).unwrap();"#;
    fs::set_permissions(&tool, Permissions::from_mode(0o700)).unwrap();
}
''', [])

    def test_a_production_writer_is_out_of_scope(self):
        self.check(r'''
fn install(path: &Path) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
}
#[test]
fn smoke() { install(path); }
''', [], "backend/src/install.rs")


if __name__ == "__main__":
    unittest.main()
