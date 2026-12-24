#!/usr/bin/env python3
r"""CI lint (KT-1413, KT-2250): no private third-party identifier in the public tree.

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

It also refuses, without a list, any host name under a non-public suffix (`.internal`,
`.corp`, `.lan`, `.intra`, `.localdomain`, `.home.arpa`), in a URL, an email address or
bare: that is a private network's host, never a stand-in, whatever its labels. Under
`.local`, which also ends i18n keys (`projects.git.local`) and file names (`.env.local`),
only a host with an environment word (`stg`, `staging1`, `préprod-app`, `qa-api`…,
accents folded) is refused, and never a dotenv file name (`.env.<name>.local`, exactly).

Hosts are read in a pass of their own, so the digest tokens above stay as they are. A
host is a run of word characters, dots and hyphens: any other character or two dots
(`...`) end it, so no punctuation (a guillemet, a Markdown `_`) can hide one. Each run is
also read cut at two hyphens (`->`, `--`, never the `xn--` of a punycode label), and with
ASCII letters, digits, dots and hyphens only, so neither an arrow nor CJK, Hangul or
Cyrillic text glued to a host hides it. Each line is read as written and with its string
escapes (`\n`, `\x0A`, `\u000a`, `\U0000000a`) read, in the case written and lowercased,
each percent-decoded up to twice and its escapes read again (`%5cn`); Unicode dots are
folded, zero-width and combining marks dropped. Lock files get this pass only. `ALLOWED_HOSTS` lists the well-known infrastructure names that are no
network's own (`host.docker.internal`…). A stand-in goes under `example.test` or
`example.com`.

Known limits: a dot written as an escape (`\x2e`, `&#46;`) and a UTF-16 file still pass.
A property chain that ends in a non-public suffix (`config` then `.internal`) is refused
on purpose: rename the property.

Run from anywhere: `python3 scripts/ci/lint_private_identifiers.py [root]`. With
`--pre-push` it reads a pre-push hook's stdin and checks only what the push publishes;
`make hooks` installs `scripts/git-hooks/pre-push`, which does that before every push,
since a pushed branch is public before CI can refuse it."""
import hashlib
import pathlib
import re
import subprocess
import sys
import unicodedata
import urllib.parse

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

# A host under these suffixes belongs to a private network, whatever its labels.
NON_PUBLIC_SUFFIXES = frozenset({"internal", "corp", "lan", "intra", "localdomain"})
# The same, two labels long: never `.arpa` alone, which also ends reverse DNS names.
NON_PUBLIC_PAIRS = frozenset({"home.arpa"})  # RFC 8375, a home network's domain
# `.local` also ends i18n keys and file names: only an environment-named host is refused.
ENVIRONMENT_ONLY_SUFFIXES = frozenset({"local"})
ALLOWED_HOSTS = frozenset({
    "host.docker.internal",  # Docker Desktop's name for the host machine, in every install
    "gateway.docker.internal",  # Docker Desktop's name for its gateway, in every install
    "host.containers.internal",  # Podman's name for the host machine, in every install
    "localhost.localdomain",  # the loopback alias Linux distributions ship in /etc/hosts
})
ENVIRONMENT_LABELS = frozenset({
    "stg", "stage", "staging", "preprod", "pprod", "preproduction", "uat", "prod",
    "production", "int", "integration", "rec", "recette", "qa",
})
# Unicode word labels: a resolver IDNA-encodes `café`; `_ldap._tcp` names an SRV record.
_HOST = re.compile(r"^[\w-]+(\.[\w-]+)+$")
_LETTER_RUNS = re.compile(r"[^\W\d_]+")
# An allow-list: a host is made of these, and any other character or two dots end it.
_HOST_SPLIT = re.compile(r"[^\w.-]+|\.{2,}")
# Two hyphens end a host in a reading of its own: `staging--api` stays whole in the first.
_HYPHEN_RUNS = re.compile(r"(?<!\bxn)-{2,}")
# `\w` also holds CJK, Hangul and Cyrillic letters, which a host glued to them hides behind.
_ASCII_SPLIT = re.compile(r"[^a-z0-9_.-]+")
# A string escape written in a literal (`\n`, `\x0A`, `\u000a`, `\U0000000a`): it ends a host
# too. Case tells `\U0000000a` from `\u000a` followed by hex letters.
_ESCAPES = re.compile(
    r"\\(?:[nrtbfv0]|[xX][0-9a-fA-F]{2}|u[0-9a-fA-F]{4}|U00(?:0[0-9a-fA-F]|10)[0-9a-fA-F]{4})"
)
_DOTS = str.maketrans({"\u3002": "."})  # NFKC leaves the ideographic full stop
# Zero-width marks, and combining marks `\w` does not hold but a resolver keeps.
_DROPPED = frozenset({"Cf", "Mn", "Mc"})

_COARSE = re.compile(r"""[\s"'`()\[\]{}<>:,;]+""")
_WORDS = re.compile(r"[^a-z0-9]+")
# An embedded image or font: no readable name, and its thousands of `/` make every run of
# path components take hours. Only the payload is dropped, the text around it is read.
_EMBEDDED = re.compile(r"(;base64,)[A-Za-z0-9+/]{1024,}={0,2}")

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


def _folded(word):
    """`word` without its accents: `préprod` is `preprod`."""
    return "".join(c for c in unicodedata.normalize("NFKD", word) if unicodedata.category(c) != "Mn")


def is_private_host(host, dotenv=False):
    """A host under a non-public suffix (under `.local`, one with an environment word and
    not a dotenv file name): a private network's host. An `example` label is no
    exemption: stand-ins use `.test`."""
    if not _HOST.match(host) or host in ALLOWED_HOSTS:
        return False
    *labels, suffix = host.split(".")
    if suffix in NON_PUBLIC_SUFFIXES or any(host.endswith("." + p) for p in NON_PUBLIC_PAIRS):
        return True
    # `.env.production.local`: a dotenv file name, never a longer host that starts so.
    if suffix not in ENVIRONMENT_ONLY_SUFFIXES or (dotenv and len(labels) == 2):
        return False
    return any(_folded(w) in ENVIRONMENT_LABELS
               for label in labels for w in _LETTER_RUNS.findall(label))


def _escapes_read(text):
    """`text` with its string escapes read, as written and lowercased (`\\N` as `\\n`)."""
    if "\\" not in text:
        return set()
    return {_ESCAPES.sub(" ", text), _ESCAPES.sub(" ", text.lower())}


def _readings(line):
    """`line` as written and with its string escapes read (`\\n` may also start a UNC
    host), each as is and percent-decoded once and twice (`%252e` is a dot), each
    decoding with its escapes read again (`%5cn` is `\\n`)."""
    for text in (line, *_escapes_read(line)):
        yield text
        for _ in range(2 if "%" in text else 0):
            text = urllib.parse.unquote(text, errors="replace")
            yield text
            yield from _escapes_read(text)


def private_hosts(line):
    """Each private network host of `line` (lowercased), read as a resolver would."""
    for text in set(_readings(line)):
        # NFKC and the categories leave ASCII as it is: most lines skip them.
        if text.isascii():
            text = text.lower()
        else:
            text = unicodedata.normalize("NFKC", text).lower().translate(_DOTS)
            text = "".join(c for c in text if unicodedata.category(c) not in _DROPPED)
        for part in _HOST_SPLIT.split(text):
            for run in {part, *_ASCII_SPLIT.split(part), *_HYPHEN_RUNS.split(part)}:
                # A DNS label never starts nor ends with `-`: an arrow's `-` is no part of it.
                host = run.strip("._-")
                if host and is_private_host(host, dotenv=run.startswith(".env.")):
                    yield host


def client_compounds(coarse, client_words):
    """Digests of the client words a component of `coarse` holds as part of a compound."""
    for component in coarse.split("/"):
        component = component.strip(".")
        for word in _WORDS.split(component):
            if word and word != component and (d := digest(word)) in client_words:
                yield d  # the bare word alone is allowed


def violations(text, digests=DENY_DIGESTS, client_words=CLIENT_WORD_DIGESTS):
    """(line, digest) for each denied token, private network host or client compound of `text`."""
    found = set()
    for number, line in enumerate(_EMBEDDED.sub(r"\1", text).splitlines(), 1):
        # Hosts are read in the case written: it tells `\U0000000a` from `\u000a` + `dc01`.
        for host in private_hosts(line):
            found.add((number, digest(host)))
        line = line.lower()
        for coarse in _COARSE.split(line):
            coarse = coarse.strip(".")
            for token in _variants(coarse):
                if token and (d := digest(token)) in digests:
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
    if pathlib.PurePosixPath(rel).name in SKIP_NAMES:
        # A lock file is full of hashes and package names: only its hosts are read.
        digests, client_words = frozenset(), frozenset()
    client = frozenset() if rel in CLIENT_WORD_EXEMPT else client_words
    return [f"{rel}:{line}: private identifier or private network host (sha256 {d[:12]})"
            for line, d in violations(text, digests, client)]


def scan(root, digests=DENY_DIGESTS, client_words=CLIENT_WORD_DIGESTS):
    bad = []
    for rel in tracked_files(root):
        path = pathlib.Path(root, rel)
        if not path.is_file():
            continue
        try:
            if path.stat().st_size > MAX_BYTES:
                continue
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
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
            blob = _git(root, "show", f"{local}:{rel}").stdout
            if len(blob) > MAX_BYTES:
                continue
            bad.extend(_report(rel, blob.decode("utf-8", "replace"), digests, client_words))
    return sorted(set(bad))


def _verdict(bad):
    if bad:
        print("Private third-party identifier or private network host in the public tree"
              " (use a neutral stand-in such as example.com, example.test or acme):")
        print("\n".join(bad))
        return 1
    print("No private third-party identifier or private network host found.")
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
