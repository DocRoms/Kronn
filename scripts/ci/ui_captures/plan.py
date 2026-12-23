"""The read-only capture job and trusted publisher derive the same plan independently."""

import hashlib
import json
import os
import re
from pathlib import Path

# Keep one plan under 32 screenshots, including the two revisions and themes.
MAX_VIEWS = 8
PAGES = {
    "discussions": "discussion|message|conversation|chat|debate|taskexecution",
    "planning": "planning|taskboard|taskdetail",
    "workflows": "workflow|automation|quick(prompt|exec|api)|stepeditor",
    "pages": "artifact|livepage|pagesroute|pagespage",
    "plugins": "plugin|mcp",
    "config": "setting|config|preference",
    "projects": "project|audit|repository|gitpanel",
}
BLOCK = re.compile(r"^```ui-captures[ \t]*\n(.*?)^```[ \t]*$", re.M | re.S)
FIELD = re.compile(r"(?:^|[ \t]+)(route|name|state|mobile):[ \t]*")


def declared(body):
    matches = BLOCK.findall(body)
    if not matches:
        if re.search(r"^```ui-captures\b", body, re.M):
            raise ValueError("Close the ui-captures fence.")
        return []
    if len(matches) != 1:
        raise ValueError("Use one ui-captures block per PR.")
    screens = []
    for line in matches[0].strip().splitlines():
        if not line.strip():
            continue
        if line.startswith("- "):
            screens.append({})
            line = line[2:]
        line = line.strip()
        fields = list(FIELD.finditer(line))
        if not screens or not fields or fields[0].start():
            raise ValueError("Each screen starts with '- route: /…'.")
        for index, field in enumerate(fields):
            key = field[1]
            end = fields[index + 1].start() if index + 1 < len(fields) else len(line)
            value = line[field.end():end].strip()
            if key in screens[-1] or not value:
                raise ValueError("Empty or repeated ui-captures field.")
            screens[-1][key] = value
    if not screens:
        raise ValueError("Declare a screen or remove the empty block.")
    for screen in screens:
        route = screen.get("route", "")
        if not re.fullmatch(r"/[a-zA-Z0-9][a-zA-Z0-9/_?&=#.-]{0,159}", route) or ".." in route:
            raise ValueError("Expected a local application route.")
        if route.split("/")[1].split("?")[0].split("#")[0] not in PAGES:
            raise ValueError("Unknown dashboard route.")
        if not re.fullmatch(r"[a-z][a-z0-9-]{0,63}", screen.setdefault("state", "default")):
            raise ValueError("Use a lowercase scenario name.")
        if not re.fullmatch(r"[\w .()'’/-]{1,72}", screen.setdefault("name", route.split("/")[1].split("?")[0].split("#")[0])):
            raise ValueError("Use a short plain-text screen name.")
        if screen.get("mobile", "false") not in ("true", "false"):
            raise ValueError("mobile must be true or false.")
        screen["mobile"] = screen.get("mobile") == "true"
    return screens


def plan(body, paths):
    visible = [path for path in paths
               if re.match(r"^frontend/(src/|public/|index\.html$)", path)
               and not re.search(r"(__tests__/|/types/|\.(test|spec|d)\.[jt]sx?$)", path)]
    if not visible:
        return None
    body = re.sub(r"<!--.*?-->", "", (body or "").replace("\r", ""), flags=re.S)
    screens = declared(body)
    inferred = not screens
    if inferred:
        if re.search(r"^[ \t]*(\*\*|)(?:N/A [—-] no UI change|Manual captures)\1[ \t]*$", body, re.I | re.M):
            return None
        routes = [key for key, pattern in PAGES.items()
                  if any(re.search(pattern, path, re.I) for path in visible)]
        screens = [{"name": route.capitalize(), "route": "/" + route,
                    "state": "default", "mobile": False} for route in routes or ["projects"]]
    views = []
    for screen in screens:
        for device in (["desktop", "mobile"] if screen["mobile"] else ["desktop"]):
            views.append({**screen, "device": device})
    if len(views) > MAX_VIEWS:
        raise ValueError("Use at most eight views, counting mobile separately.")
    return {"inferred": inferred, "views": views}


def for_pr(api, pr):
    captures = plan(pr["body"], api.paths(pr["number"]))
    if captures:
        # Match the three-dot diff, even when main advances without a rebase.
        base, head = pr["base"]["sha"], pr["head"]["sha"]
        result = api.request(f"/compare/{base}...{head}?per_page=1")
        before = result["merge_base_commit"]["sha"]
        if not re.fullmatch("[0-9a-f]{40}", before):
            raise ValueError("Invalid merge base.")
        captures["before"] = before
    return captures


def artifact_name(pr, captures, attempt):
    digest = hashlib.sha256(json.dumps(captures, sort_keys=True).encode()).hexdigest()
    return f"ui-{captures['before']}-{pr['head']['sha']}-{attempt}-{digest}"


def images(captures):
    for index, view in enumerate(captures["views"]):
        for theme in ("light", "dark"):
            for side in ("before", "after"):
                yield f"{index}-{theme}-{side}.png", view["device"]


if __name__ == "__main__":
    from github_api import GitHub

    pr = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())["pull_request"]
    captures = for_pr(GitHub(), pr)
    if captures:
        name = artifact_name(pr, captures, os.environ["GITHUB_RUN_ATTEMPT"])
        with open(os.environ["GITHUB_OUTPUT"], "a") as out:
            print(f"artifact={name}", file=out)
            print("before=" + captures["before"], file=out)
            print("plan=" + json.dumps(captures), file=out)
    else:
        print("No visible frontend changes to capture.")
