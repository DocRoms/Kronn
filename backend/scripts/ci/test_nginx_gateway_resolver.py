#!/usr/bin/env python3
"""The gateway resolves its upstreams per request (KT-2303).

nginx resolves a literal `proxy_pass http://backend:3140` once, at startup. A
rebuilt backend or frontend comes back on another address, and the gateway
answered 502 until it was restarted (#941). Every upstream goes through a
variable, which nginx resolves with Docker's DNS at request time.
"""

from __future__ import annotations

import pathlib
import re
import unittest

CONF = pathlib.Path(__file__).resolve().parents[3] / ".docker" / "nginx.conf"
UPSTREAMS = {"$kronn_backend": "http://backend:3140", "$kronn_frontend": "http://frontend:80"}


def directives(name: str, text: str) -> list[str]:
    """The arguments of every `name ...;` outside comments."""
    code = "\n".join(line.split("#", 1)[0] for line in text.splitlines())
    return [m.group(1).strip() for m in re.finditer(rf"(?m)^\s*{name}\s+([^;]+);", code)]


class GatewayResolver(unittest.TestCase):
    def setUp(self) -> None:
        self.text = CONF.read_text(encoding="utf-8")

    def test_every_proxy_pass_goes_through_a_resolved_variable(self) -> None:
        targets = directives("proxy_pass", self.text)
        self.assertTrue(targets, "no proxy_pass found: the check reads the wrong file")
        literal = [t for t in targets if not t.startswith(tuple(UPSTREAMS))]
        self.assertEqual(literal, [], "a literal upstream is resolved once, at startup (#941)")

    def test_the_variables_name_the_compose_services_and_docker_dns_resolves_them(self) -> None:
        sets = {}
        for args in directives("set", self.text):
            name, _, value = args.partition(" ")
            sets[name] = value.strip()
        for name, upstream in UPSTREAMS.items():
            self.assertEqual(sets.get(name), upstream)
        resolvers = directives("resolver", self.text)
        self.assertTrue(any(r.split()[0] == "127.0.0.11" for r in resolvers), resolvers)


if __name__ == "__main__":
    unittest.main()
