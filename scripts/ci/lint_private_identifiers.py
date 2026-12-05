#!/usr/bin/env python3
"""CI lint (KT-1413, KT-2250): no private third-party identifier in the public tree.

Kronn is public. Its audit benches ran against private repositories, and test
fixtures, comments and prompts must not carry those repositories' names or the
paths of the secrets committed in them. Use neutral stand-ins (`.ssh/deploy-key`,
`keys/service-key`, "a Node service", "a PHP site").

The deny-list is a set of SHA-256 digests, so this file does not re-publish what it
guards. Every tracked text file is split into tokens (lowercased; whitespace, quotes,
backticks, brackets, `:` and `,` separate them). Each token is checked as is, then
per run of path components, then per word (runs of letters and digits), so a name is caught
inside a path, a snake_case identifier or a possessive. A token whose digest is listed
fails the run; the report gives file, line and a digest prefix, never the token.

To deny a new identifier, add the hex digest of its lowercase form:
`python3 -c "import hashlib;print(hashlib.sha256(b'<token>').hexdigest())"`.
Since KT-2250 a client's name (`CLIENT_WORD_DIGESTS`) is refused inside any compound
token: a host (`x.<name>.com`), a repository (`front_<name>`, `<name>-tech`), a scope
(`@<name>`), a constant (`<NAME>_WEB`). The bare word stays allowed (an interface theme
bears it), and so do the files of `CLIENT_WORD_EXEMPT` (a demo reading a public feed).

It also refuses, without a list, a host name under a non-public suffix
(`.internal`, `.corp`, `.lan`, `.intra`, `.local`) that names an environment (`stg`,
`staging`, `preprod`, `uat`, `prod`…): that is a real network's host, never a stand-in.
Generic stand-ins (`db.internal`, `proxy.corp`, `host.docker.internal`) and any host
with an `example` label stay accepted.

Run from anywhere: `python3 scripts/ci/lint_private_identifiers.py [root]`. With
`--pre-push` it reads a pre-push hook's stdin and checks only what the push publishes;
`make hooks` installs `scripts/git-hooks/pre-push`, which does that before every push,
since a pushed branch is public before CI can refuse it."""
import hashlib
import pathlib
import re
import subprocess
import sys

DENY_DIGESTS = frozenset({
    # Names of two private repositories used as audit benches.
    "8d3aa1a6f227d714692a9d5a7fbbda496fb09f17f7207a11ffd0a4cca6cf35b7",
    "500af7989bd1856cb3c49be3c60094dd01b39d69d79171a3c3a726b0e2c86d47",
    # Host name of a private-key path committed in one of them.
    "0856fd1953de31f9ea06e896883bc1f08f4dd31c05bf4a79b1de535c0e632779",
    # Directory holding the private keys committed in the other.
    "2686205ae18e28351fd89dac780e9354394e2a56530df39042c82a977a4dcbdf",
    # KT-2250: a client's repository and organisation names, its package scope,
    # internal and local host names, issue tracker, an analytics property, an enum
    # constant of its code and a work address.
    "d238d97d26af9043bc074436c230d420ba589875260f1e93ab375a9c9af9ce93",
    "7cf303190521d6435bb4f886aee9ed68529d8ebe35f93223f5f67d17a93c39a5",
    "45887240ab8c494b7f1ed729ff78a242f74e7f406b211c2b0696e919fa972984",
    "34099303062d0534b45aad4f8b4eadc1adbc7d144af105e54a4a1a05c59b7720",
    "b2dcd1629acfb5b6960dc4abd2d71a57abb63f60aa25ae07b9969f9bb6b69134",
    "cf6accdcdad33852e153136aede10861fd6400895e5585066bc98bc887e7a766",
    "7e689cdf091c43ba76ca6500ddb19318baf6e15da93bd814ef09dbb5d32fec99",
    "10f51a3035fa21b085809c1927dee89e1bbdbbe3d38831ef665d8fca307b51e0",
    "8960f6b1de035da415117bc4a7efa8fbee7890aef555091bf1a1084f8cbca532",
    "040866b45532cf038f5594d94286e174fb7a6ab084adc7c7946b9dbcfa99c64a",
    "f7f4ac2eb55ebe71591fa18bdaab3e70c379f75cff0ee2e3497331c437ded428",
})

# A client's name, refused inside any compound token (see the module docstring).
CLIENT_WORD_DIGESTS = frozenset({
    "ac680be5de3697109dc51357d766c669bef67bcbc549e921a0615b7594a1000d",
})
# Owner decision: the public RSS demo of the live board and the site's caption of it.
CLIENT_WORD_EXEMPT = frozenset({
    "scripts/seed-demo-liveboard.sh",
    "scripts/demo-liveboard-page.html",
})

NON_PUBLIC_SUFFIXES = frozenset({"internal", "corp", "lan", "intra", "local"})
ENVIRONMENT_LABELS = frozenset({
    "stg", "stage", "staging", "preprod", "pprod", "uat", "prod", "production", "int", "rec",
})
_HOST = re.compile(r"^[a-z0-9-]+(\.[a-z0-9-]+)+$")

_COARSE = re.compile(r"""[\s"'`()\[\]{}<>:,;]+""")
_WORDS = re.compile(r"[^a-z0-9]+")

SKIP_NAMES = {"Cargo.lock", "pnpm-lock.yaml", "package-lock.json", "yarn.lock"}
MAX_BYTES = 2_000_000


def digest(token):
    return hashlib.sha256(token.encode("utf-8")).hexdigest()


def _variants(token):
    """The token, each run of consecutive path components, and the words."""
    yield token
    parts = token.split("/")
    for i in range(len(parts)):
        for j in range(i + 1, len(parts) + 1):
            yield "/".join(parts[i:j])
        yield from _WORDS.split(parts[i])


def is_environment_host(token):
    """A host under a non-public suffix with an environment label: real infrastructure."""
    host = token.rsplit("@", 1)[-1]  # `user@host`
    if not _HOST.match(host):
        return False
    labels = host.split(".")
    if "example" in labels:
        return False  # a documented stand-in (RFC 2606 style), e.g. `stage.example.internal`
    return labels[-1] in NON_PUBLIC_SUFFIXES and any(l in ENVIRONMENT_LABELS for l in labels[:-1])


def client_compounds(coarse, client_words):
    """Digests of the client words a component of `coarse` holds as part of a compound."""
    for component in coarse.split("/"):
        component = component.strip(".")
        for word in _WORDS.split(component):
            if word and word != component and (d := digest(word)) in client_words:
                yield d  # the bare word alone is allowed


def violations(text, digests=DENY_DIGESTS, client_words=CLIENT_WORD_DIGESTS):
    """(line, digest) for each denied token, environment host or client compound of `text`."""
    found = set()
    for number, line in enumerate(text.splitlines(), 1):
        for coarse in _COARSE.split(line.lower()):
            coarse = coarse.strip(".")
            for token in _variants(coarse):
                if token and ((d := digest(token)) in digests or is_environment_host(token)):
                    found.add((number, d))
            for d in client_compounds(coarse, client_words):
                found.add((number, d))
    return sorted(found)


def tracked_files(root):
    """Tracked files under `root` (relative posix paths); a plain walk outside git."""
    try:
        out = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z"],
            check=True, capture_output=True,
        ).stdout.decode("utf-8", "replace")
        return [p for p in out.split("\0") if p]
    except (OSError, subprocess.CalledProcessError):
        return [
            p.relative_to(root).as_posix()
            for p in sorted(pathlib.Path(root).rglob("*"))
            if p.is_file() and ".git" not in p.relative_to(root).parts
        ]


def _report(rel, text, digests, client_words):
    client = frozenset() if rel in CLIENT_WORD_EXEMPT else client_words
    return [f"{rel}:{line}: private identifier or environment host (sha256 {d[:12]})"
            for line, d in violations(text, digests, client)]


def scan(root, digests=DENY_DIGESTS, client_words=CLIENT_WORD_DIGESTS):
    bad = []
    for rel in tracked_files(root):
        path = pathlib.Path(root, rel)
        if path.name in SKIP_NAMES or not path.is_file():
            continue
        try:
            if path.stat().st_size > MAX_BYTES:
                continue
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        bad.extend(_report(rel, text, digests, client_words))
    return bad


ZERO_SHA = "0" * 40


def _git(root, *args):
    return subprocess.run(["git", "-C", str(root), *args], capture_output=True, check=False)


def _push_base(root, local, remote):
    """What the remote already has: its old tip, else the merge-base with the main branch."""
    if remote != ZERO_SHA and _git(root, "cat-file", "-e", f"{remote}^{{commit}}").returncode == 0:
        return remote
    for main in ("origin/main", "main"):
        out = _git(root, "merge-base", local, main)
        if out.returncode == 0:
            return out.stdout.decode().strip()
    return None


def scan_push(root, lines, digests=DENY_DIGESTS, client_words=CLIENT_WORD_DIGESTS):
    """Check what a `git push` publishes, from the pre-push hook's stdin lines: the
    content of every file the pushed commits change, as committed (not the work tree)."""
    bad = []
    for line in lines:
        parts = line.split()
        if len(parts) != 4 or parts[1] == ZERO_SHA:
            continue  # malformed, or a deleted ref: it publishes nothing
        local, remote = parts[1], parts[3]
        base = _push_base(root, local, remote)
        listing = (_git(root, "diff", "--name-only", "--diff-filter=d", "-z", base, local)
                   if base else _git(root, "ls-tree", "-r", "--name-only", "-z", local))
        for rel in filter(None, listing.stdout.decode("utf-8", "replace").split("\0")):
            if pathlib.PurePosixPath(rel).name in SKIP_NAMES:
                continue
            blob = _git(root, "show", f"{local}:{rel}").stdout
            if len(blob) > MAX_BYTES:
                continue
            try:
                text = blob.decode("utf-8")
            except UnicodeDecodeError:
                continue
            bad.extend(_report(rel, text, digests, client_words))
    return sorted(set(bad))


def _verdict(bad):
    if bad:
        print("Private third-party identifier or environment host in the public tree"
              " (use a neutral stand-in such as example.com, example.test or acme):")
        print("\n".join(bad))
        return 1
    print("No private third-party identifier or environment host found.")
    return 0


def main(root=None, digests=DENY_DIGESTS, client_words=CLIENT_WORD_DIGESTS):
    root = pathlib.Path(root) if root else pathlib.Path(__file__).resolve().parents[2]
    return _verdict(scan(root, digests, client_words))


def main_push(stdin=sys.stdin, root=None):
    """Pre-push hook entry: `scripts/git-hooks/pre-push` pipes git's stdin here."""
    root = pathlib.Path(root) if root else pathlib.Path(__file__).resolve().parents[2]
    return _verdict(scan_push(root, stdin.read().splitlines()))


if __name__ == "__main__":
    if sys.argv[1:2] == ["--pre-push"]:
        sys.exit(main_push())
    sys.exit(main(*sys.argv[1:2]))
