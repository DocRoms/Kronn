#!/usr/bin/env python3
"""Fixture tests for the private-identifier CI lint (KT-1413).

They run against a synthetic deny-list (digests of made-up tokens), so no real
private name appears here either."""
import importlib.util
import io
import pathlib
import contextlib
import tempfile
import unittest

_spec = importlib.util.spec_from_file_location(
    "lint_pi", pathlib.Path(__file__).parent / "lint_private_identifiers.py")
_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_mod)

WORD = "zzword"
PATH = "example/secret-dir"
DENY = frozenset({_mod.digest(WORD), _mod.digest(PATH)})

REFUSED = [
    f"// {WORD} step 10: the key\n",
    f"// {WORD.capitalize()}'s glossary\n",
    f"let p = \"front_{WORD}/plugins\";\n",
    f"let p = \"front-{WORD}\";\n",
    f"const {WORD.upper()}_PACKAGE: &str = \"\";\n",
    f"fn {WORD}_matrix() {{}}\n",
    f"[src: file: {PATH}:1]\n",
    f"let key = \"{PATH}/id\";\n",
    f"see `{WORD}`, then `{PATH}`.\n",
]

ACCEPTED = [
    "// an audit matrix repository, a Node service, a PHP site\n",
    "[src: file: .ssh/deploy-key]\n",
    "[src: file: keys/service-key:exists]\n",
    "let key = \".ssh/id_ed25519\";\n",
    f"let glued = \"x{WORD}y\";\n",  # glued to letters: not the bare word
    "// other dirs: example/other-dir, secret-dir\n",
]


class LintPrivateIdentifiers(unittest.TestCase):
    def test_denied_tokens_are_refused(self):
        for src in REFUSED:
            with self.subTest(src=src):
                self.assertGreaterEqual(len(_mod.violations(src, DENY)), 1)

    def test_neutral_text_is_accepted(self):
        for src in ACCEPTED:
            with self.subTest(src=src):
                self.assertEqual(_mod.violations(src, DENY), [])

    def test_reports_the_line_and_the_digest_only(self):
        found = _mod.violations("ok\nok\n" + REFUSED[0], DENY)
        self.assertEqual(found, [(3, _mod.digest(WORD))])

    def test_scan_fails_on_a_reintroduced_identifier(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "clean.rs").write_text("let k = \".ssh/deploy-key\";\n", encoding="utf-8")
            self.assertEqual(_mod.scan(root, DENY), [])
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(_mod.main(root, DENY), 0)
            (root / "dirty.rs").write_text(f"let k = \"{PATH}\";\n", encoding="utf-8")
            found = _mod.scan(root, DENY)
            self.assertEqual(len(found), 1)
            self.assertTrue(found[0].startswith("dirty.rs:1: private identifier"))
            self.assertNotIn(WORD, found[0])
            self.assertNotIn(PATH, found[0])
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(_mod.main(root, DENY), 1)
            self.assertNotIn(PATH, out.getvalue())

    def test_environment_hosts_are_refused_without_a_list(self):
        # KT-2250: an environment-qualified host under a non-public suffix is real
        # infrastructure, whatever its name.
        # Built at run time so this file passes the lint itself.
        def host(*labels):
            return ".".join(labels)
        for src in [
            f"codec.image_url(\"http://{host('llm', 'stg', 'zzcorp', 'internal')}\")\n",
            f"URL=https://{host('api', 'preprod', 'zzcorp', 'corp')}/v1\n",
            f"see `{host('cache', 'uat', 'lan')}:6379`\n",
            f"ssh deploy@{host('build', 'prod', 'intra')}\n",
        ]:
            with self.subTest(src=src):
                self.assertGreaterEqual(len(_mod.violations(src, frozenset())), 1)

    def test_generic_internal_stand_ins_are_accepted(self):
        for src in [
            "endpoint: \"http://db.internal:5432\"\n",
            "proxy.corp, host.docker.internal, ollama.lan:11434\n",
            "Le déploiement est sur https://stage.example.internal port 8443.\n",
            "workflows.staging.inputs.environment\n",
            "https://staging.example.com and prod.example.test\n",
        ]:
            with self.subTest(src=src):
                self.assertEqual(_mod.violations(src, frozenset()), [])

    def test_a_client_name_is_refused_inside_any_compound(self):
        client = frozenset({_mod.digest("zzclient")})
        for src in [
            "URLS_BASE=local.zzclient.com\n",
            "let repo = \"front_zzclient\";\n",
            "git@github.com:Zzclient-tech/front_site.git\n",
            "\"@zzclient/eslint-config-js\": \"3\"\n",
            "Signed-off-by: Dev <dev@zzclient.com>\n",
            "const ZZCLIENT_WEB = 1;\n",
            "a migration (Acme News→Zzclient multi-brand)\n",
        ]:
            with self.subTest(src=src):
                self.assertGreaterEqual(len(_mod.violations(src, frozenset(), client)), 1)

    def test_the_bare_client_word_is_accepted(self):
        client = frozenset({_mod.digest("zzclient")})
        for src in [
            "const THEMES = ['dark', 'sakura', 'zzclient'];\n",
            "[data-theme=\"zzclient\"] { --bg: #fff; }\n",
            "arcade/matrix/sakura/zzclient\n",
            "the zzclient theme, unlocked by kronnZzclient\n",
        ]:
            with self.subTest(src=src):
                self.assertEqual(_mod.violations(src, frozenset(), client), [])

    def test_an_exempt_file_may_name_the_client_in_a_compound(self):
        client = frozenset({_mod.digest("zzclient")})
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "feed.sh").write_text("curl https://fr.zzclient.com/rss\n", encoding="utf-8")
            self.assertEqual(len(_mod.scan(root, frozenset(), client)), 1)
            exempt = _mod.CLIENT_WORD_EXEMPT
            try:
                _mod.CLIENT_WORD_EXEMPT = frozenset({"feed.sh"})
                self.assertEqual(_mod.scan(root, frozenset(), client), [])
            finally:
                _mod.CLIENT_WORD_EXEMPT = exempt

    def test_pre_push_checks_only_what_the_push_publishes(self):
        import subprocess
        def git(root, *args):
            subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True)
        def rev(root, ref="HEAD"):
            return subprocess.run(["git", "-C", str(root), "rev-parse", ref], check=True,
                                  capture_output=True).stdout.decode().strip()
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            git(root, "init", "-q", "-b", "main")
            git(root, "config", "user.email", "dev@example.com")
            git(root, "config", "user.name", "Dev")
            (root / "old.rs").write_text(f"let k = \"{PATH}\";\n", encoding="utf-8")
            git(root, "add", "."); git(root, "commit", "-q", "-m", "old")
            old = rev(root)
            (root / "clean.rs").write_text("let k = 1;\n", encoding="utf-8")
            git(root, "add", "."); git(root, "commit", "-q", "-m", "clean")
            clean = rev(root)
            line = f"refs/heads/x {clean} refs/heads/x {old}"
            # The remote already holds old.rs: only clean.rs is published.
            self.assertEqual(_mod.scan_push(root, [line], DENY), [])
            git(root, "checkout", "-q", "-b", "feature")
            (root / "dirty.rs").write_text(f"see `{WORD}`\n", encoding="utf-8")
            git(root, "add", "."); git(root, "commit", "-q", "-m", "dirty")
            # Fixed in the work tree but not committed: the commit is what leaves.
            (root / "dirty.rs").write_text("see nothing\n", encoding="utf-8")
            line = f"refs/heads/x {rev(root)} refs/heads/x {old}"
            found = _mod.scan_push(root, [line], DENY)
            self.assertEqual(len(found), 1)
            self.assertTrue(found[0].startswith("dirty.rs:1:"))
            self.assertNotIn(WORD, found[0])
            # A deleted ref publishes nothing; a new branch is compared with main.
            self.assertEqual(_mod.scan_push(root, [f"(delete) {_mod.ZERO_SHA} refs/heads/x {old}"], DENY), [])
            new = f"refs/heads/y {rev(root)} refs/heads/y {_mod.ZERO_SHA}"
            self.assertEqual(len(_mod.scan_push(root, [new], DENY)), 1)

    def test_the_pre_push_hook_runs_the_lint(self):
        hook = pathlib.Path(__file__).resolve().parents[1] / "git-hooks" / "pre-push"
        self.assertTrue(hook.stat().st_mode & 0o111, "pre-push must be executable")
        self.assertIn("lint_private_identifiers.py\" --pre-push", hook.read_text(encoding="utf-8"))

    def test_real_deny_list_is_hashes_only(self):
        self.assertTrue(_mod.DENY_DIGESTS)
        self.assertTrue(_mod.CLIENT_WORD_DIGESTS)
        for d in _mod.DENY_DIGESTS | _mod.CLIENT_WORD_DIGESTS:
            self.assertRegex(d, r"^[0-9a-f]{64}$")

    def test_the_repository_tree_is_clean(self):
        root = pathlib.Path(__file__).resolve().parents[2]
        self.assertEqual(_mod.scan(root), [])


if __name__ == "__main__":
    unittest.main()
