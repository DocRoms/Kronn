"""Publish only the expected screenshots using the default branch's code."""

import base64
import json
import os
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlencode

from github_api import GitHub
from plan import artifact_name, for_pr
from png import MAX_ARCHIVE, screenshots

BRANCH = "pr-screenshots"
MARKER = "<!-- kronn-ui-captures -->"


def matches(pr, run):
    head = pr["head"]
    repo = head.get("repo")
    return (repo and repo["id"] == run["head_repository"]["id"]
            and head["ref"] == run["head_branch"] and head["sha"] == run["head_sha"])


def associated_pr(api, run):
    # Fork runs can have an empty pull_requests list. Never take a number
    # from an artifact, a branch name, a label or the pull request body.
    if (run["event"] != "pull_request" or run["conclusion"] != "success"
            or run["path"] != ".github/workflows/ui-captures.yml"
            or run["repository"]["full_name"] != api.repo or not run.get("head_repository")):
        print("Skipping publication. The run is not an eligible UI capture run.")
        return None
    owner = run["head_repository"]["full_name"].split("/")[0]
    query = urlencode({"head": owner + ":" + run["head_branch"], "state": "open"})
    linked = {item["number"] for item in run["pull_requests"]}
    candidates = [pr for pr in api.pages("/pulls?" + query)
                  if matches(pr, run) and (not linked or pr["number"] in linked)]
    if len(candidates) == 1:
        return candidates[0]
    print(f"Skipping publication. Expected one open PR for this revision, found {len(candidates)}.")
    return None


def current(api, number, run, name):
    pr = api.request(f"/pulls/{number}")
    if pr["state"] != "open" or not matches(pr, run):
        print(f"Skipping update. PR #{number} closed or moved to another head.")
        return False
    captures = for_pr(api, pr)
    latest = artifact_name(pr, captures, run["run_attempt"]) if captures else None
    if latest != name:
        print(f"Skipping update. The merge base or capture plan changed for PR #{number}.")
        return False
    return True


def snapshot(api):
    try:
        latest = api.request("/git/ref/heads/" + BRANCH)
    except HTTPError as error:
        if error.code == 404:
            error.close()
            return None, None
        raise
    sha = latest["object"]["sha"]
    return sha, api.request("/git/commits/" + sha)["tree"]["sha"]


def folders(api, tree):
    if not tree:
        return {}
    items = api.request("/git/trees/" + tree)
    if items["truncated"]:
        raise ValueError("Incomplete tree.")
    return {item["path"]: item["sha"] for item in items["tree"] if item["type"] == "tree"}


def subtree(api, tree, path):
    return folders(api, tree).get(path)


def write_images(api, number, files, still_current):
    # Replace the entire managed subtree. Manual images and other PRs stay put.
    prefix = f"{number}/ci"
    replacement = None
    if files:
        entries = []
        for filename, image in files.items():
            blob = api.request("/git/blobs", "POST", {
                "content": base64.b64encode(image).decode("ascii"), "encoding": "base64",
            })
            entries.append({"path": filename, "mode": "100644", "type": "blob", "sha": blob["sha"]})
        replacement = api.request("/git/trees", "POST", {"tree": entries})["sha"]
    for attempt in range(4):
        parent, tree = snapshot(api)
        existing = subtree(api, subtree(api, tree, str(number)), "ci")
        if existing == replacement:
            return parent
        data = {"tree": [{"path": prefix, "mode": "040000", "type": "tree", "sha": replacement}]}
        if tree:
            data["base_tree"] = tree
        root = api.request("/git/trees", "POST", data)
        commit = api.request("/git/commits", "POST", {
            "message": f"UI captures for PR #{number}" if files else f"Clean up UI captures for PR #{number}",
            "parents": [parent] if parent else [], "tree": root["sha"],
        })
        if not still_current():
            return None
        try:
            if parent:
                api.request("/git/refs/heads/" + BRANCH, "PATCH", {"sha": commit["sha"], "force": False})
            else:
                api.request("/git/refs", "POST", {"ref": "refs/heads/" + BRANCH, "sha": commit["sha"]})
            return commit["sha"]
        except HTTPError as error:
            # Another PR may have advanced the branch. Rebuild on its new tip.
            if error.code not in (409, 422) or attempt == 3:
                raise
            error.close()
    raise RuntimeError("Could not update the screenshots branch.")


def comment(repo, pr, captures, commit):
    before, after = captures["before"][:10], pr["head"]["sha"][:10]
    source = "Inferred from changed files" if captures["inferred"] else "Declared in the PR"
    lines = [MARKER, "## UI captures", "", f"{source} · mock data · refreshed on each push",
             "", f"| Screen | Before (`{before}`) | After (`{after}`) |", "| --- | --- | --- |"]
    for index, view in enumerate(captures["views"]):
        for theme in ("light", "dark"):
            label = f"{view['name']} · {view['device']} · {theme}"
            root = f"https://raw.githubusercontent.com/{repo}/{commit}/{pr['number']}/ci/{index}-{theme}"
            lines.append(f"| {label} | ![Before]({root}-before.png) | ![After]({root}-after.png) |")
    return "\n".join(lines)


def update_comment(api, number, body, fresh):
    path = f"/issues/{number}/comments"
    for item in api.pages(path):
        if item["user"]["login"] == "github-actions[bot]" and item["body"].startswith(MARKER):
            if not fresh():
                return
            if body is None:
                api.request(f"/issues/comments/{item['id']}", "DELETE")
            elif item["body"] != body:
                api.request(f"/issues/comments/{item['id']}", "PATCH", {"body": body})
            return
    if body is not None and fresh():
        api.request(path, "POST", {"body": body})


def publish(api, run):
    pr = associated_pr(api, run)
    if not pr:
        return
    number = pr["number"]
    captures = for_pr(api, pr)
    name = artifact_name(pr, captures, run["run_attempt"]) if captures else None

    def fresh():
        return current(api, number, run, name)

    if not captures:
        # The author may have opted out after an earlier automatic capture.
        print(f"No captures needed for PR #{number}. Checking for an earlier comparison.")
        write_images(api, number, {}, fresh)
        update_comment(api, number, None, fresh)
        return
    raw = api.artifact(run["id"], name, MAX_ARCHIVE)
    if raw is None:
        print(f"No matching artifact for PR #{number}. Check the capture run or rerun it on the current PR.")
        return
    files = screenshots(raw, captures)

    sha = write_images(api, number, files, fresh)
    if sha:
        update_comment(api, number, comment(api.repo, pr, captures, sha), fresh)


def cleanup(api, number):
    def closed():
        if api.request(f"/pulls/{number}")["state"] != "closed":
            print(f"Skipping cleanup. PR #{number} is open.")
            return False
        return True

    if closed():
        write_images(api, number, {}, closed)


def sweep(api):
    _, tree = snapshot(api)
    for name, sha in folders(api, tree).items():
        if name.isdecimal() and subtree(api, sha, "ci"):
            cleanup(api, int(name))


if __name__ == "__main__":
    if os.environ["GITHUB_EVENT_NAME"] == "workflow_run":
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
        publish(GitHub(), event["workflow_run"])
    else:
        sweep(GitHub())
