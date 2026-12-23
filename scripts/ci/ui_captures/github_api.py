"""Small GitHub REST client. Never forward the workflow token to blob storage."""

import json
import os
from urllib.error import HTTPError
from urllib.request import HTTPRedirectHandler, Request, build_opener, urlopen


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


class GitHub:
    def __init__(self):
        self.repo = os.environ["GITHUB_REPOSITORY"]
        self.root = "https://api.github.com/repos/" + self.repo
        self.client = build_opener(NoRedirect)

    def request(self, path, method="GET", data=None):
        headers = {"Authorization": "Bearer " + os.environ["GH_TOKEN"],
                   "Accept": "application/vnd.github+json", "Content-Type": "application/json"}
        payload = None if data is None else json.dumps(data).encode()
        request = Request(self.root + path, data=payload, method=method, headers=headers)
        with self.client.open(request, timeout=30) as response:
            return None if response.status == 204 else json.load(response)

    def pages(self, path):
        sep = "&" if "?" in path else "?"
        for page in range(1, 31):
            items = self.request(f"{path}{sep}per_page=100&page={page}")
            yield from items
            if len(items) < 100:
                return
        raise ValueError("Too many results to establish the complete list.")

    def paths(self, number):
        for file in self.pages(f"/pulls/{number}/files"):
            yield file["filename"]
            if file.get("previous_filename"):
                yield file["previous_filename"]

    def artifact(self, run_id, name, limit):
        result = self.request(f"/actions/runs/{run_id}/artifacts?name={name}")
        found = [a for a in result["artifacts"] if a["name"] == name and not a["expired"]]
        if len(found) != 1:
            return None
        artifact = found[0]
        if not 0 < artifact["size_in_bytes"] <= limit:
            raise ValueError("Invalid archive size.")
        try:
            self.request(f"/actions/artifacts/{int(artifact['id'])}/zip")
        except HTTPError as redirect:
            location = redirect.headers.get("Location", "")
            if redirect.code != 302 or not location.startswith("https://"):
                raise
            redirect.close()
            with urlopen(location, timeout=45) as download:
                return download.read(limit + 1)
        raise ValueError("Expected an artifact download redirect.")
