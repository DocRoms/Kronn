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


def h(*labels):
    """A host built at run time, so this file passes the lint itself."""
    return ".".join(labels)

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

    def test_an_embedded_image_is_skipped_but_not_the_text_around_it(self):
        image = "data:image/webp;base64," + "ab/cd" * 20_000 + "=="
        self.assertEqual(_mod.violations(f"let a='{image}';\n", DENY), [])
        for src in (f"let a='{image}', b='{WORD}';\n", f"see {WORD} then {image}\n",
                    f";base64,{WORD}\n"):
            with self.subTest(src=src[-40:]):
                self.assertEqual(_mod.violations(src, DENY), [(1, _mod.digest(WORD))])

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
            f"BASE={host('front', 'staging', 'local')}\n",
        ]:
            with self.subTest(src=src):
                self.assertGreaterEqual(len(_mod.violations(src, frozenset())), 1)

    def test_any_host_under_a_non_public_suffix_is_refused(self):
        # KT-2250: no environment label needed, and an `example` label is no stand-in.
        def host(*labels):
            return ".".join(labels)
        for src in [
            f"the database is {host('db', 'internal')}\n",  # the plain suffix, bare
            f"endpoint: \"http://{host('cache', 'lan')}:6379/0\"\n",  # a URL
            f"Signed-off-by: Dev <dev@{host('zzclient', 'corp')}>\n",  # an email domain
            f"ssh {host('build', 'intra')}\n",
            f"ping {host('box', 'localdomain')}\n",
            f"see https://{host('stage', 'example', 'internal')}:8443\n",
            f"curl http://{host('evil', 'host', 'docker', 'internal')}\n",  # not the allowed name
            f"see {host('host', 'docker', 'internal', 'attacker', 'corp')}\n",
            f"see {host('evil', 'localhost', 'localdomain')}\n",
            f"URL={host('HTTPS://API', 'ACME', 'INTERNAL')}/v1\n",  # upper case
        ]:
            with self.subTest(src=src):
                self.assertGreaterEqual(len(_mod.violations(src, frozenset())), 1)

    def refused(self, *sources):
        for src in sources:
            with self.subTest(src=src):
                self.assertGreaterEqual(len(_mod.violations(src + "\n", frozenset())), 1)

    def test_a_host_inside_a_string_escape_is_refused(self):
        # KT-2250 round 2: the original incident's shape, a host in an escaped string.
        stg = h("litellm", "stg", "zz", "internal")
        self.refused(
            'let body = "{\\"base_url\\":\\"https://' + stg + '\\"}";',
            'assert_eq!(out, "proxy: ' + stg + '\\n");',
            "\\\\" + h("fs01", "corp") + "\\share",
        )

    def test_a_host_before_any_other_separator_is_refused(self):
        self.refused(
            f"http://{h('db', 'corp')}?x=1",
            f"http://{h('db', 'corp')}#frag",
            f"NO_PROXY=*.{h('acme', 'corp')}",
            f"server_name *.{h('acme', 'corp')};",
            f"**{h('api', 'acme', 'internal')}**",
            f"DB_HOST={h('db', 'internal')}#comment",
            f"| {h('db', 'internal')}|",
            f"DSN=\"host={h('db', 'internal')}&port=5432\"",
            f"ping {h('db', 'corp')}!",
            f"~{h('db', 'corp')}~",
            f"http://[fe80::1%{h('vpn', 'corp')}]:8080",
            "https%3A%2F%2F" + h("db", "internal"),  # percent-encoded
            "db%2e" + "corp",
        )

    def test_a_host_with_underscores_is_refused(self):
        self.refused(f"http://{h('my_db', 'internal')}:5432", h("_ldap", "_tcp", "dc", "corp"))

    def test_every_part_of_an_at_or_equals_split_is_refused(self):
        self.refused(f"{h('db', 'corp')}=10.0.0.5", f"{h('db', 'corp')}@host.docker.internal")

    def test_an_environment_word_inside_a_local_label_is_refused(self):
        self.refused(h("front-staging", "local"), h("staging1", "local"), h("preprod-app", "local"))

    def test_a_trailing_dot_inside_a_url_is_refused(self):
        self.refused(f"http://{h('db', 'corp')}./api")

    def test_unicode_labels_and_dots_are_refused(self):
        self.refused(
            h("caf\u00e9", "internal"),
            "dev@" + h("pr\u00e9prod", "corp"),
            "db\u3002internal",
            "db\uff0einternal",
            "db\uff61internal",
            "db\u200b" + ".internal",  # a zero-width mark
        )

    def test_any_character_outside_a_host_ends_it(self):
        # KT-2250 round 3: the split is an allow-list, so no punctuation glues to a host.
        db = h("db", "corp")
        self.refused(*[
            f"\u00ab{db}\u00bb", f"\u201c{db}\u201d", f"\u2018{db}\u2019", f"{db}\u2019s",
            f"{db}\u2014x", f"\u2192{db}", f"\u300c{db}\u300d", f"\u3010{db}\u3011",
            f"{db}\u3001", f"\u00b7{db}", f"\u2022{db}", f"\u00a7{db}", f"{db}\u00b0",
            f"\ufffd{db}\ufffd",  # what a byte that is not UTF-8 decodes to
        ])

    def test_a_non_utf8_byte_next_to_a_host_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "notes.txt").write_bytes(b"\xab" + h("db", "internal").encode() + b"\xbb\n")
            self.assertEqual(len(_mod.scan(root, frozenset())), 1)

    def test_markdown_underscores_around_a_host_are_refused(self):
        self.refused(f"see __{h('api', 'acme', 'internal')}__ for", f"_{h('db', 'corp')}_")

    def test_a_label_with_combining_marks_is_refused(self):
        # `\w` holds no combining mark: a label keeping one must not split there.
        devanagari = "\u0926\u0947\u0935\u0928\u093e\u0917\u0930\u0940"
        self.refused(h("q\u0301", "internal"), h(devanagari, "internal"))

    def test_a_unc_host_named_like_an_escape_is_refused(self):
        self.refused("\\\\" + h("n", "internal") + "\\share", "\\\\" + h("t", "lan") + "\\public")

    def test_every_string_escape_before_a_local_host_is_refused(self):
        stg = h("staging", "local")
        self.refused(*[f"\"line1\\{e}{stg}\"" for e in ("f", "v", "b", "x0a", "u000a")])

    def test_a_host_percent_encoded_twice_is_refused(self):
        self.refused("db%252e" + "corp", "https%253A%252F%252F" + h("staging", "local"))

    def test_only_a_dotenv_file_name_is_exempt_under_local(self):
        self.refused("NO_PROXY=" + "." + h("env", "staging", "acme", "local"))

    def test_every_environment_word_under_local_is_refused(self):
        self.refused(h("front-recette", "local"), h("preproduction", "local"),
                     h("integration", "local"), h("qa-api", "local"))

    def test_an_accented_environment_word_under_local_is_refused(self):
        self.refused(h("pr\u00e9prod-app", "local"))

    def test_a_home_network_host_is_refused(self):
        self.refused(h("nas", "home", "arpa"))
        reverse = h("1", "0", "0", "127", "in-addr", "arpa")
        self.assertEqual(_mod.violations(reverse + "\n", frozenset()), [])

    def test_an_arrow_or_a_run_of_hyphens_next_to_a_host_is_refused(self):
        # KT-2250 round 4: a DNS label never starts nor ends with `-`.
        self.refused(h("db", "internal") + "->proxy", h("db", "internal") + "-->proxy",
                     h("staging", "local") + "->cache", h("nas", "home", "arpa") + "->router",
                     h("db", "corp") + "--staging", h("api", "internal") + "---note")

    def test_hyphens_before_an_allowed_host_and_a_punycode_label_are_kept(self):
        self.assertEqual(_mod.violations("--" + h("host", "docker", "internal") + "\n",
                                         frozenset()), [])
        self.assertEqual(_mod.violations(h("xn--bcher-kva", "example") + "\n", frozenset()), [])
        # The `xn--` label is no break: the whole host is the one reported.
        punycode = h("xn--caf-dma", "internal")
        self.assertEqual(_mod.violations(punycode + "\n", frozenset()),
                         [(1, _mod.digest(punycode))])

    def test_an_escape_in_any_case_or_percent_encoded_before_a_local_host_is_refused(self):
        stg = h("staging", "local")
        self.refused(*[f"\"line1\\{e}{stg}\"" for e in ("x0A", "u000A", "U0000000a")])
        self.refused("line1%5cn" + stg, "line1%5Cn" + stg)
        # Read before the line is lowercased, as a direct caller may pass it.
        self.assertGreaterEqual(len(list(_mod.private_hosts("\\x0A" + stg))), 1)

    def test_a_host_glued_to_cjk_hangul_or_cyrillic_text_is_refused(self):
        db, api = h("db", "corp"), h("api", "acme", "internal")
        self.refused(f"\u8bf7\u8bbf\u95ee{db}\u7136\u540e\u91cd\u8bd5",
                     f"\u8fde\u63a5\u5230{api}\u4e0a\u7684\u670d\u52a1",
                     f"{api}\u306b\u30a2\u30af\u30bb\u30b9", f"{api}\uc5d0\uc11c",
                     f"{db}\u043e\u043c")

    def test_an_ellipsis_or_two_dots_before_a_host_are_refused(self):
        db = h("db", "corp")
        self.refused("Connecting..." + db, "Connecting\u2026" + db, "x.." + h("api", "acme", "internal"))

    def test_an_environment_word_before_a_run_of_hyphens_is_refused(self):
        # KT-2250 round 5: two hyphens cut a host in a reading of its own, never the only one.
        self.refused(h("staging--api", "local"), h("qa--web", "local"), h("uat---svc", "local"),
                     "https://" + h("preprod--app", "local") + "/x")

    def test_an_escape_is_read_in_the_case_written_and_lowercased(self):
        dc = h("dc01", "internal")
        line = "line1\\u000a" + dc  # `\u` takes four digits: `dc01` is the host's
        self.assertIn(dc, set(_mod.private_hosts(line)))
        self.assertIn((1, _mod.digest(dc)), _mod.violations(line + "\n", frozenset()))
        stg = h("staging", "local")
        for escape in ("x0A", "u000A"):
            with self.subTest(src=escape):
                self.assertGreaterEqual(len(list(_mod.private_hosts(f"line1\\{escape}{stg}"))), 1)
        # An upper-case escape letter reads as its lower case, as a lowercased line did.
        self.refused("line1\\N" + stg)

    def test_a_lock_file_is_read_for_hosts_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "pnpm-lock.yaml").write_text(
                f"resolution: {{tarball: https://{h('npm', 'acme', 'corp')}/x.tgz}}\n", encoding="utf-8")
            (root / "Cargo.lock").write_text(f"name = \"{WORD}\"\n", encoding="utf-8")
            found = _mod.scan(root, DENY)
            self.assertEqual(len(found), 1, found)
            self.assertTrue(found[0].startswith("pnpm-lock.yaml:1:"))

    def test_a_file_that_is_not_utf8_is_still_read(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "notes.txt").write_bytes(f"caf\u00e9 {h('db', 'internal')}\n".encode("latin-1"))
            self.assertEqual(len(_mod.scan(root, frozenset())), 1)

    def test_the_allowlist_and_public_stand_ins_are_accepted(self):
        for src in [
            "OLLAMA_HOST=http://host.docker.internal:11434\n",
            "gateway.docker.internal and localhost.localdomain\n",
            "podman: http://host.containers.internal:11434\n",
            "cp .env.production.local .env.staging.local\n",  # dotenv file names
            "endpoint: \"http://db.example.test:5432\", proxy.example.test:3128\n",
            "workflows.staging.inputs.environment\n",
            "https://staging.example.com and prod.example.test\n",
            # `.local` without an environment: an i18n key, a file name, a dev host.
            "t('projects.git.local'), .env.local, http://kronn.local:3140\n",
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
