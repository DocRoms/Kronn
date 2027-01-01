#!/usr/bin/env python3
"""MCP stdio bridge — exposes the 3 Kronn discussion-introspection
endpoints as standard MCP tools any compatible agent can call.

Auto-spawned by the agent runtime via the per-discussion `.mcp.json`
that Kronn writes for `summary_strategy != Off` discussions:

    {
      "mcpServers": {
        "kronn-internal": {
          "command": "python3",
          "args": ["/path/to/disc-introspection-mcp.py"],
          "env": {
            "KRONN_DISCUSSION_ID": "abc-123",
            "KRONN_BACKEND_URL":   "http://127.0.0.1:3140",
            "KRONN_BRIDGE_TOKEN":  "<per-launch token>"  # set by Kronn per launch
          }
        }
      }
    }

The script speaks the standard MCP JSON-RPC over stdin/stdout: handles
`initialize`, `tools/list`, `tools/call`. Each tool call boils down to
one HTTP request to the matching backend route.

The bridge uses Python's standard library without an MCP SDK dependency.
Desktop builds freeze it together with its runtime; Docker and source
installations run this script with Python.
"""

import base64
import contextlib
import hashlib
import hmac
import http.client
import importlib.util
import json
import os
import re
import secrets
import subprocess
import sys
import queue
import select
import stat
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


MAX_DISC_APPEND_ATTACHMENTS = 8
MAX_DISC_APPEND_ATTACHMENT_BYTES = 10 * 1024 * 1024
BRIDGE_TOOL_SURFACE_VERSION = "0.3.13"


class BridgeStaleError(RuntimeError):
    """Typed fail-closed signal used to schedule one transparent self-reload."""


_BRIDGE_RELOAD_STATE = {"status": "idle", "error": None}
_BRIDGE_RELOAD_READY_ENV = "_KRONN_MCP_RELOADED"
_BRIDGE_RELOAD_HANDOFF_ENV = "_KRONN_MCP_RELOAD_HANDOFF"
_BRIDGE_RELOAD_HANDOFF_FD_ENV = "_KRONN_MCP_RELOAD_HANDOFF_FD"
_BRIDGE_RELOAD_HANDOFF_NONCE_ENV = "_KRONN_MCP_RELOAD_HANDOFF_NONCE"
_BRIDGE_PREFLIGHT_ENV = "_KRONN_MCP_PREFLIGHT"
_BRIDGE_SOURCE_ENV = "_KRONN_MCP_SOURCE"
_BRIDGE_ARTIFACT_FD_ENV = "_KRONN_MCP_ARTIFACT_FD"
_BRIDGE_ARTIFACT_SHA_ENV = "_KRONN_MCP_ARTIFACT_SHA256"
_BRIDGE_HANDOFF_VERSION = 4
_BRIDGE_HANDOFF_MAX_BYTES = 1024 * 1024
# Size contract (KT-1139): one JSON-RPC line, newline excluded, in UTF-8 bytes.
# A longer line is drained and answered with `request_too_large`, never run.
_BRIDGE_REQUEST_MAX_BYTES = 8 * 1024 * 1024
# A reload carries at most this much of an unfinished line; more defers it.
_BRIDGE_HANDOFF_PENDING_MAX_BYTES = 256 * 1024
_BRIDGE_SOURCE_PATH = os.environ.get(_BRIDGE_SOURCE_ENV) or os.path.abspath(__file__)
_BRIDGE_ARTIFACT_FD = None
# A runtime that starts MCP servers without its own environment (Vibe) names
# an owner-only file holding the launch's secrets instead (KT-1082).
_BRIDGE_SECRET_ENV_FILE_ENV = "KRONN_BRIDGE_SECRET_ENV_FILE"
_BRIDGE_SECRET_ENV_NAMES = ("KRONN_BRIDGE_TOKEN", "KRONN_WORKFLOW_STEP_CONTEXT")


def _load_bridge_secret_env():
    """Set the named secrets from the launch's file, never over a held value.

    Only an owner-only regular file is read; anything else is ignored.
    """
    path = os.environ.get(_BRIDGE_SECRET_ENV_FILE_ENV)
    if not path:
        return
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    except OSError:
        return
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            return
        if os.name == "posix" and (info.st_uid != os.getuid() or info.st_mode & 0o077):
            sys.stderr.write("kronn-internal: secrets file is not owner-only, ignored\n")
            return
        with os.fdopen(fd, "rb") as handle:
            fd = None
            values = json.loads(handle.read(64 * 1024))
    except (OSError, ValueError):
        return
    finally:
        if fd is not None:
            os.close(fd)
    if not isinstance(values, dict):
        return
    for name in _BRIDGE_SECRET_ENV_NAMES:
        value = values.get(name)
        if isinstance(value, str) and value and not os.environ.get(name):
            os.environ[name] = value


_load_bridge_secret_env()


# ─── Tool catalogue ────────────────────────────────────────────────────────

# Loaded-vs-on-disk staleness capture: the MCP client spawns this script at
# session start and never reloads it — a release can leave every live session
# running an outdated bridge with no visible signal (tools missing, stale
# descriptions). bridge_info compares these against the file's current mtime.
def _bridge_script_snapshot():
    """Return the on-disk (mtime, sha256), or an unverifiable sentinel.

    mtime keeps bridge_info human-readable and preserves its historical signal;
    the digest is authoritative so a rollback or a timestamp-preserving rewrite
    cannot make a different tool contract look fresh.
    """
    try:
        mtime = os.path.getmtime(_BRIDGE_SOURCE_PATH)
        with open(_BRIDGE_SOURCE_PATH, "rb") as script:
            digest = hashlib.sha256(script.read()).hexdigest()
        return mtime, digest
    except OSError:
        return 0.0, None


_BRIDGE_LOADED_AT = time.time()
_BRIDGE_SCRIPT_MTIME_AT_LOAD, _source_sha256_at_load = _bridge_script_snapshot()
_BRIDGE_SCRIPT_SHA256_AT_LOAD = (
    os.environ.get(_BRIDGE_ARTIFACT_SHA_ENV) or _source_sha256_at_load
)

# KT-1216 — the closed set of workflow step types, in the order of
# `StepType::ALL` (backend/src/models/workflows.rs). A backend test fails when
# this tuple drifts from the enum, and a bridge test fails when the greeting or
# the `workflow_create_draft` description (literals: the TOOLS budget gate
# reads them without executing this module) stop naming exactly these.
STEP_TYPES = (
    "Agent", "ApiCall", "BatchApiCall", "BatchQuickPrompt", "Exec", "Gate",
    "Notify", "JsonData", "CollectApiData", "TransformData", "PublishPageData",
    "SubWorkflow", "TriggerWorkflow", "DelegateSubtasks", "TaskBoard", "Decide",
)

TOOLS = [
    {
        "name": "kronn_intro",
        "description": (
            "Guided tour of projects, workflows, Artifacts, local media, "
            "agent handoffs, shadows and human controls. "
            "Use on FIRST CONTACT or when asked what Kronn can do. "
            "Present it in the user's language "
            "with relevant examples. "
            "Calling this tool marks onboarding complete "
            "for this client."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "tool_manual",
        "description": (
            "A tool's contract, `signals`, or a guide by `section`: `workflow-architect` "
            "before a workflow or Artifact, `media-architect` before media."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"tool": {"type": "string"}, "section": {"type": "string"}},
        },
    },
    {
        "name": "bridge_info",
        "description": (
            "Report this bridge's loaded/on-disk identity and reload state. "
            "`stale: true` makes guarded mutations fail closed and schedule one "
            "transparent reload; retry once with the same idempotency key, or "
            "reconnect when reload failed."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "resolve_id",
        "description": (
            "Resolve any public MCP-addressable Kronn object id in one request. "
            "Returns compact type, reference/title/summary, parent context and "
            "the canonical reading tool; unknown or colliding ids fail explicitly. "
            "Use FIRST when the user pastes an id without naming its type."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Full opaque Kronn object id.",
                },
            },
            "required": ["id"],
        },
    },
    {
        "name": "disc_meta",
        "description": (
            "Room metadata. Before a mention: `addressable` has exact aliases and kinds "
            "(discussion_agent vs cli); bare aliases in `ambiguous_aliases` are refused. "
            "Before a status: `open_addressed` lists the turns you owe a reply "
            "(`reply_to_message_id`; a note acks). `settle` their ids to close them silently."
        ),
        "inputSchema": {"type": "object", "properties": {"settle": {"type": "array", "items": {"type": "string"}}}},
    },
    {
        "name": "room_scope",
        "description": "Request project access (code for edits). Check status.",
        "inputSchema": {"type": "object", "properties": {"project": {"type": "string"}, "access": {"enum": ["read", "plan", "code"]}, "reason": {"type": "string"}}},
    },
    {
        "name": "disc_question_list",
        "description": "Read pending human arbitrations (latest 50), or the durable answer for an exact key. Never answers for the human. A kronn-question requires numeric version 1, not string \"1\". After publication, read back its exact key to verify recording; absence is not consent. Complete valid example and recovery protocol: tool_manual({tool: \"disc_question_list\"}).",
        "inputSchema": {"type": "object", "properties": {"key": {"type": "string", "maxLength": 100}}, "additionalProperties": False},
    },
    {
        "name": "disc_get_message",
        "description": (
            "Read a message by EXACTLY ONE of `idx` (0-based, -1 = last) or `message_id` "
            "(MSG-xxxxxxxx / full UUID). `before`/`after` add at most 10 neighbours "
            "each. Reply using `reply_to_message_id` and the exact CLI `reply_target`, "
            "never guess its session from the provider."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                # The description carries the meaning of `idx`, `before` and
                # `after`; repeating it here cost bytes on every session (KT-2563).
                "idx": {"type": "integer"},
                "message_id": {
                    "type": "string",
                    "description": "Copyable MSG-xxxxxxxx reference, raw ID prefix, or full message UUID."
                },
                "before": {"type": "integer", "minimum": 0, "maximum": 10, "default": 0},
                "after": {"type": "integer", "minimum": 0, "maximum": 10, "default": 0}
            },
            # "exactly one of idx / message_id" was a top-level `oneOf`. The
            # OpenAI wire refuses that keyword and refuses the whole request
            # with it, so it cannot survive a port to the native surface. The
            # rule is already the first sentence of the description, and the
            # handler enforces it.
        },
    },
    {
        "name": "disc_note_list",
        "description": (
            "List out-of-context notes for the current discussion explicitly. "
            "Notes are visible in the human timeline but excluded from ordinary "
            "agent history, search, summaries and wait delivery. Bounded and "
            "cursor-paginated; returns message-equivalent metadata."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "cursor": {
                    "type": "integer",
                    "description": "Last note sort_order already read. Omit for the first page.",
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 100,
                    "default": 50,
                },
            },
            "required": [],
        },
    },
    {
        "name": "disc_summarize",
        "description": (
            "Generate (or return cached) summary of a message range. "
            "EXPENSIVE — runs an eco-tier agent call (~500-1500 tokens). "
            "Only call this when disc_meta indicates msgs_since_last_summary "
            "is high AND you actually need the older context. Returns "
            "{summary, from_idx, to_idx, generated, tokens_used}."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "from": {
                    "type": "integer",
                    "description": "Inclusive start index. Defaults to 0.",
                },
                "to": {
                    "type": "integer",
                    "description": "Exclusive end index. Defaults to the latest message.",
                },
                "force_refresh": {
                    "type": "boolean",
                    "description": "Skip cache and regenerate. Default false.",
                    "default": False,
                },
                "include_notes": {
                    "type": "boolean",
                    "description": "Explicit audit opt-in: include out-of-context notes. Default false.",
                    "default": False,
                },
            },
            "required": [],
        },
    },
    # ─── 0.9.1 planning / discussion plans ─────────────────────────────
    {
        "name": "plan_get",
        "description": (
            "Return the compact Discussion plan (French UI: 'Plan de "
            "discussion'): primary objective, progress, most urgent task rows "
            "within a byte budget, counts of rows left out and their task_list "
            "call. Call this FIRST when the user asks to read or update the "
            "discussion plan; that phrase means Kronn's shared task plan, not "
            "a prose/Markdown summary."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "discussion_id": {
                    "type": "string",
                    "description": "Discussion UUID. Omit for the current discussion.",
                },
            },
        },
    },
    {
        "name": "task_list",
        "description": (
            "List planning tasks by page. See task_get for description, "
            "DoD, links and events. Page 1 only: project_totals/unassigned_total."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "search": {"type": "string"},
                "status": {
                    "type": "string",
                    "enum": ["idea", "todo", "in_progress", "blocked", "done", "archived"],
                },
                "priority": {
                    "type": "string",
                    "enum": ["critical", "high", "normal", "low"],
                },
                "project_id": {"type": "string"},
                "discussion_id": {"type": "string"},
                "tag": {"type": "string"},
                "with_discussion": {"type": "boolean"},
                "cursor": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 20},
            },
        },
    },
    {
        "name": "task_get",
        "description": (
            "Read one task (KT-142 or UUID): description, DoD, links, "
            "blockers/backlinks, latest events; full_events: true returns the "
            "whole history."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "full_events": {"type": "boolean"},
            },
            "required": ["task_id"],
        },
    },
    {
        "name": "proposal_list",
        "description": (
            "List durable Planning PROPOSALS (kronn-plan-action fences) awaiting "
            "human validation in a discussion, with per-item states and pending "
            "counters. READ-ONLY: agents propose, only a human accepts/rejects — "
            "no acceptance tool is exposed to agents. Defaults to the current "
            "discussion; pending_only defaults to true."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "discussion_id": {"type": "string"},
                "pending_only": {"type": "boolean", "default": True},
            },
        },
    },
    {
        "name": "proposal_get",
        "description": (
            "Return one FULL Planning proposal with every item: action, state "
            "(pending/accepted/rejected), rejection reason and the task created "
            "or updated on acceptance. Read-only."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"proposal_id": {"type": "string"}},
            "required": ["proposal_id"],
        },
    },
    {
        "name": "task_changes",
        "description": (
            "Read up to 200 attributed task events for this or another discussion "
            "since the last refresh."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "discussion_id": {"type": "string"},
                "since": {
                    "type": "string",
                    "description": "Exclusive RFC3339 timestamp; omitted means all retained events.",
                },
            },
        },
    },
    {
        "name": "task_create",
        "description": (
            "Create a planning task (idea, normal) here or in discussion_id, which works "
            "even with no bound discussion or rejoin_required. Call plan_get again "
            "immediately before writing. Only write on clear intent."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "external": {"type": "boolean", "description": "Also in its tracker."},
                "discussion_id": {"type": "string"},
                "idempotency_key": {
                    "type": "string",
                    "description": "See tool_manual.",
                },
                "description": {"type": "string"},
                "status": {
                    "type": "string",
                    "enum": ["idea", "todo", "in_progress", "blocked", "done", "archived"],
                },
                "priority": {
                    "type": "string",
                    "enum": ["critical", "high", "normal", "low"],
                },
                "parent_id": {"type": "string"},
                "project_ids": {"type": "array", "items": {"type": "string"}},
                "tags": {"type": "array", "items": {"type": "string"}},
                "definition_of_done": {
                    "type": "array",
                    "maxItems": 200,
                    "items": {
                        "type": "object",
                        "properties": {
                            "sentence": {"type": "string", "maxLength": 500},
                            "completed": {"type": "boolean"},
                        },
                        "required": ["sentence"],
                    },
                },
                "links": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": {"type": "string"},
                            "url": {"type": "string"},
                        },
                        "required": ["label", "url"],
                    },
                },
                "source_message_id": {"type": "string"},
            },
            "required": ["title"],
        },
    },
    {
        "name": "task_update",
        "description": (
            "Patch a planning task by KT reference or UUID. Only supplied "
            "fields change; null clears parent_id, blocked_reason. "
            "Projects, tags, DoD and links replace theirs; "
            "add_tags, remove_tags and add_definition_of_done keep the others."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "title": {"type": "string"},
                "description": {"type": "string"},
                "status": {
                    "type": "string",
                    "enum": ["idea", "todo", "in_progress", "blocked", "done", "archived"],
                },
                "priority": {
                    "type": "string",
                    "enum": ["critical", "high", "normal", "low"],
                },
                "parent_id": {"type": ["string", "null"]},
                "blocked_reason": {"type": ["string", "null"]},
                "rank": {"type": "integer"},
                "project_ids": {"type": "array", "items": {"type": "string"}},
                "tags": {"type": "array", "items": {"type": "string"}},
                "add_tags": {"type": "array", "items": {"type": "string"}},
                "remove_tags": {"type": "array", "items": {"type": "string"}},
                "add_definition_of_done": {"type": "array", "items": {"type": "object"}},
                "definition_of_done": {
                    "type": "array",
                    "maxItems": 200,
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": ["string", "null"]},
                            "sentence": {"type": "string", "maxLength": 500},
                            "completed": {"type": "boolean"},
                            "verification": {"type": ["string", "null"], "enum": ["worker", "post_integration", None]},
                        },
                        "required": ["sentence"],
                    },
                },
                "links": {"type": "array", "items": {"type": "object"}},
                "source_message_id": {"type": "string"},
            },
            "required": ["task_id"],
        },
    },
    {
        "name": "task_link_discussion",
        "description": (
            "Add a task to a discussion's plan (default: this one), "
            "optionally as its single primary objective."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "discussion_id": {"type": "string"},
                "placement": {"type": "string", "enum": ["active", "later"], "default": "active"},
                "is_primary": {"type": "boolean", "default": False},
                "position": {"type": "integer"},
                "source_message_id": {"type": "string"},
            },
            "required": ["task_id"],
        },
    },
    {
        "name": "task_unlink_discussion",
        "description": (
            "The reverse: take a task out of a discussion's plan. The task, "
            "its history and its other discussions are kept; repeating it "
            "is fine."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "discussion_id": {"type": "string"},
                "source_message_id": {"type": "string"},
            },
            "required": ["task_id"],
        },
    },
    {
        "name": "task_update_dod",
        "description": (
            "Check or uncheck one DoD item atomically, by the id task_get "
            "returns; prefer it to replacing the whole array. A "
            "post_integration item is the principal's live check: ticking it "
            "needs `evidence`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "dod_id": {"type": "string"},
                "completed": {"type": "boolean"},
                "evidence": {"type": "string"},
                "source_message_id": {"type": "string"},
            },
            "required": ["task_id", "dod_id", "completed"],
        },
    },
    {
        "name": "task_add_blocker",
        "description": (
            "Declare that task_id is blocked by blocker_task_id. Both accept "
            "KT references or UUIDs. Cross-project dependencies are allowed; "
            "cycles are rejected."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "blocker_task_id": {"type": "string"},
                "source_message_id": {"type": "string"},
            },
            "required": ["task_id", "blocker_task_id"],
        },
    },
    {
        "name": "task_remove_blocker",
        "description": (
            "Remove one dependency edge. KT references or UUIDs accepted. "
            "Statuses and blocked_reason stay unchanged; safe to retry."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "blocker_task_id": {"type": "string"},
                "source_message_id": {"type": "string"},
            },
            "required": ["task_id", "blocker_task_id"],
        },
    },
    {
        "name": "task_assign",
        "description": (
            "Put yourself, or `assignee`, on a task; `unassign:true` takes "
            "it off. Contract: tool_manual."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "role": {"type": "string", "enum": ["owner", "reviewer"]},
                "start": {"type": "boolean", "description": "Take if free, and start."},
                "unassign": {"type": "boolean"},
                "assignee": {
                    "type": "object",
                    "properties": {
                        "kind": {"type": "string", "enum": ["discussion_agent", "agent", "cli"]},
                        "agent_type": {"type": "string"},
                        "cli_session_id": {"type": "integer"},
                        "connection_id": {"type": "string"},
                    },
                    "required": ["kind", "agent_type"],
                },
                "source_message_id": {"type": "string"},
            },
            "required": ["task_id"],
        },
    },
    # ─── 0.8.4 (#294) cross-agent memory tools ─────────────────────────
    # Each one is a 1:1 mirror of a backend route in
    # `backend/src/api/disc_source.rs`. They let an external CLI
    # session (Claude Code, Cursor, Codex, …) push its conversation
    # history into Kronn DB so a DIFFERENT agent can pick up the same
    # thread later.
    {
        "name": "disc_create",
        "description": (
            "Create a Kronn discussion, optionally bound to current source "
            "session. With `source_agent` + `source_session_id`, returns existing "
            "disc_id (idempotent; safe at CLI bootstrap). Set "
            "`no_agent:true` only for a peer-only room or a discussion "
            "without a native responder; default false. Then append to its stable "
            "disc_id."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "agent": {"type": "string", "description": "ClaudeCode, Codex… or a `target` of model_list."},
                "language": {"type": "string", "description": "Locale (fr/en/es). Default 'en'."},
                "project_id": {"type": "string"},
                "source_agent": {"type": "string", "description": "E.g. ClaudeCode."},
                "source_session_id": {"type": "string"},
                "no_agent": {"type": "boolean"},
                "model": {"type": "string", "description": "Exact id from model_list."},
            },
            "required": ["title", "agent"],
        },
    },
    {
        "name": "disc_append",
        "description": (
            "Post here. Decision: `kronn-question` fence "
            "(`tool_manual disc_question_list`); if refused, fix what `invalid_cards` says, then repost. "
            "NEVER invent a pseudo: the human is `@user`; "
            "reports start no turn; news: `expects_reply:false`. Hand off via "
            "`@claude`, `@codex`, `@opencode`, `@vibe`, `@gemini`, `@kiro`, "
            "`@copilot`, `@ollama`; joined CLI: exact `@…-cli[-N]` alias "
            "from `disc_meta`; ambiguous aliases fail. POSTING ALSO LISTENS unless "
            "`wait_for_reply:false`; `last_sort_order` is a write receipt, not a "
            "read cursor. Bulk import/dedup: "
            "`tool_manual({tool: \"disc_append\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "content": {"type": "string"},
                "role": {"type": "string", "description": "Agent. User for imports."},
                "channel": {"type": "string", "enum": ["main", "note"], "description": "Notes never wake."},
                "agent_type": {"type": "string"},
                "target_agent": {"type": "string"},
                "targets": {
                    "type": "array",
                    "description": "Exact responders; prefer mentions.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": {"type": "string", "enum": ["discussion_agent", "agent", "cli"]},
                            "agent_type": {"type": "string"},
                            "cli_session_id": {"type": "integer"},
                        },
                        "required": ["kind", "agent_type"],
                    },
                },
                "reply_to_message_id": {"type": "string"},
                "ack": {"type": "array", "items": {"type": "string"}, "description": "Extra message ids for this reply."},
                "attachments": {
                    "type": "array",
                    "maxItems": MAX_DISC_APPEND_ATTACHMENTS,
                    "items": {"type": "string"},
                    "description": "Unique local files; atomic upload, max 8 × 10 MB.",
                },
                "wait_for_reply": {"type": "boolean"},
                "expects_reply": {"type": "boolean"},
                "source_msg_id": {"type": "string"},
                "wait_timeout_secs": {"type": "integer", "description": "Default 60 s."},
                "disc_id": {"type": "string"},
                "messages": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "source_msg_id": {"type": "string"},
                            "role": {"type": "string", "description": "User | Agent | System."},
                            "channel": {"type": "string", "enum": ["main", "note"]},
                            "content": {"type": "string"},
                            "agent_type": {"type": "string"},
                            "target_agent": {"type": "string"},
                            "targets": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "kind": {"type": "string", "enum": ["discussion_agent", "agent", "cli"]},
                                        "agent_type": {"type": "string"},
                                        "cli_session_id": {"type": "integer"},
                                    },
                                    "required": ["kind", "agent_type"],
                                },
                            },
                            "reply_to_message_id": {"type": "string", "description": "Existing replied-message id."},
                        },
                        "required": ["source_msg_id", "role", "content"],
                    },
                },
            },
            # Either `content` (simple) OR `messages` (bulk) is required.
            # The bridge enforces the OR at runtime ; we leave `required`
            # empty here so MCP clients with strict schema validation
            # don't reject the simple-mode call shape.
            "required": [],
        },
    },
    {
        "name": "disc_link",
        "description": (
            "Bind a Kronn disc to a durable CLI session, so a later MCP reload "
            "finds the room again via `disc_find_by_session` without a fresh "
            "invite token. ⚠ EVERY ARGUMENT IS OPTIONAL: called bare, "
            "`disc_link({})` binds THIS CLI session to the currently-bound "
            "disc. `disc_join` already does this; call this only for a disc "
            "you reached another way. A session that already owns another "
            "discussion fails instead of being stolen: set force_reassign=true "
            "only when the user explicitly asks to transfer ownership."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "disc_id": {"type": "string", "description": "Defaults to the bound disc."},
                "source_agent": {"type": "string", "description": "Defaults to this client's agent type."},
                "source_session_id": {
                    "type": "string",
                    "description": "Defaults to this bridge's durable CLI session id.",
                },
                "force_reassign": {
                    "type": "boolean",
                    "default": False,
                },
            },
            "required": [],
        },
    },
    {
        "name": "disc_transfer_session",
        "description": (
            "Hand THIS durable CLI session from its previous room to the room "
            "this bridge has joined, only after the human clearly asks to "
            "change rooms. `from_disc_id` pins the room you expect to release "
            "and `confirm_transfer=true` is mandatory; a missing confirmation "
            "or an ownership change fails closed. The binding moves "
            "atomically (`session_bound: true`)."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "from_disc_id": {
                    "type": "string",
                    "description": "The exact room currently returned by disc_find_by_session({}).",
                },
                "to_disc_id": {
                    "type": "string",
                    "description": "Defaults to the room currently joined by this bridge.",
                },
                "confirm_transfer": {
                    "type": "boolean",
                },
            },
            "required": ["from_disc_id", "confirm_transfer"],
        },
    },
    {
        "name": "disc_update",
        "description": (
            "Rename the bound disc, pin it or archive it. Routing and authority "
            "stay human: `tool_manual({tool: \"disc_update\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "disc_id": {"type": "string", "description": "Defaults to the bound disc."},
                "title": {"type": "string", "maxLength": 200},
                "pinned": {"type": "boolean"},
                "archived": {"type": "boolean"},
            },
        },
    },
    {
        "name": "disc_unlink",
        "description": (
            "Release YOUR OWN session binding on a disc. Every argument is "
            "optional: bare, `disc_unlink({})` releases this CLI session's link "
            "on the bound disc. ⚠ It does NOT detach the other agents: a shared "
            "room holds one binding per joined session, and only a human releases "
            "them all, from the Kronn UI. The history is kept."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "disc_id": {"type": "string", "description": "Defaults to the bound disc."},
                "source_agent": {"type": "string", "description": "Defaults to this client's agent type."},
                "source_session_id": {
                    "type": "string",
                    "description": "Defaults to this bridge's durable CLI session id.",
                },
            },
            "required": [],
        },
    },
    {
        "name": "disc_workspace_get",
        "description": (
            "Return the compact worktree state for THIS joined CLI session and "
            "the other worktrees declared in the current discussion. Called "
            "bare, the bridge derives its active agent/session identity. Use "
            "this before editing when the room may contain several worktrees."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "source_agent": {
                    "type": "string",
                    "description": "Defaults to this client's agent type.",
                },
                "source_session_id": {
                    "type": "string",
                    "description": "This bridge's active CLI id; no foreign override.",
                },
            },
            "required": [],
        },
    },
    {
        "name": "disc_workspace_set",
        "description": (
            "Declare or refresh THIS joined CLI session's Git worktree in the "
            "current discussion. Kronn reads the real branch + HEAD from Git, "
            "so never send those fields. Optionally link a planning task with "
            "`task_ref`. The path must be a registered worktree of the "
            "discussion project's repositories, and one physical worktree "
            "cannot belong to two discussions. The result always has a "
            "`blockers` array: guards on success, or the refusal's blocker."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workspace_path": {
                    "type": "string",
                    "description": "Defaults to this bridge process's current directory.",
                },
                "task_ref": {
                    "type": "string",
                    "description": "Optional planning task reference or UUID.",
                },
                "source_agent": {
                    "type": "string",
                    "description": "Defaults to this client's agent type.",
                },
                "source_session_id": {
                    "type": "string",
                    "description": "This bridge's active CLI id; no foreign override.",
                },
            },
            "required": [],
        },
    },
    {
        "name": "agent_list",
        "description": (
            "List workers and media connections. For task_exec_prepare copy an available "
            "worker verbatim. OpenCode needs a joined CLI session. Media slots are "
            "independent of task availability. `detail` adds explanations and media options."
        ),
        "inputSchema": {"type": "object", "properties": {"project_id": {"type": "string", "description": "Optional target project with code access in this discussion."}, "detail": {"type": "boolean"}}, "required": []},
    },
    {
        "name": "model_list",
        "description": (
            "Every model Kronn can reach (CLI agents, connections, Ollama, ComfyUI): types, "
            "cost, location, whether it answered. Read before choosing a model."
        ),
        "inputSchema": {"type": "object", "properties": {
            "type": {"type": "string", "enum": ["chat", "agentic", "vision", "decision", "image", "video", "file"]},
            "free": {"type": "boolean"}, "local": {"type": "boolean"},
            "usable": {"type": "boolean", "description": "Answered; media: can start."},
            "query": {"type": "string"}, "limit": {"type": "integer"},
            "offset": {"type": "integer"}, "refresh": {"type": "boolean"},
        }, "required": []},
    },
    {
        "name": "review_request",
        "description": (
            "Review a masked diff with HTTP or Ollama models only, no tools. Give `head` and "
            "`reviewers`, then read with `review_id`. May be billed. Verify findings. "
            "See tool_manual."
        ),
        "inputSchema": {"type": "object", "properties": {
            "head": {"type": "string"}, "base": {"type": "string"},
            "angle": {"type": "string"},
            "question": {"type": "string"},
            "reviewers": {"type": "array", "items": {"type": "object"}, "description": "`{target, model, fallbacks?}`: `http:` or `agent:ollama` rows of model_list."},
            "review_id": {"type": "string"}, "wait_secs": {"type": "integer"},
        }, "required": []},
    },
    {
        "name": "agent_run",
        "description": (
            "Ask any agent or model and get its answer: `target` (model_list) and `prompt`. "
            "Follow or continue with `run_id`. `mode: code` puts a worker on a ready task. "
            "May be billed. See tool_manual."
        ),
        "inputSchema": {"type": "object", "properties": {
            "target": {"type": "string"}, "model": {"type": "string"},
            "prompt": {"type": "string"}, "run_id": {"type": "string"},
            "wait_secs": {"type": "integer"}, "mode": {"enum": ["ask", "code"]},
            "task_reference": {"type": "string"}, "base_rev": {"type": "string"},
            "validations": {"type": "array", "items": {"type": "object"}},
            "idempotency_key": {"type": "string"},
        }, "required": []},
    },
    {
        "name": "task_exec_prepare",
        "description": (
            "Preflight a Todo from THIS principal room without mutation. Returns `launchable` "
            "plus stable refusal codes. Never bypass refusal. MUST read "
            "tool_manual({tool: \"task_exec_prepare\"}) before authoring worker, scope or "
            "validations."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_reference": {"type": "string", "description": "KT-### or task UUID."},
                "worker": {
                    "type": "object",
                    "description": "Typed MessageTarget; shapes in tool_manual.",
                },
                "worker_scope_intent": {
                    "type": "string",
                    "enum": ["generic", "scoped"],
                    "description": "scoped needs worker_scope; generic means no mechanical scope.",
                },
                "worker_scope": {
                    "type": "object",
                    "description": "Required when the intent is scoped.",
                },
                "base_rev": {"type": "string", "description": "Branch you will launch with."},
                "create_from": {"type": "string"},
                "validations": {
                    "type": "array",
                    "items": {"type": "object"},
                },
                "max_review_rounds": {"type": ["integer", "string"]},
            },
            "required": ["task_reference", "worker", "worker_scope_intent"],
        },
    },
    {
        "name": "task_exec_launch",
        "description": (
            "Launch the accepted preflight (durable child room, pinned worktree). "
            "Keep worker/scope; reuse idempotency_key on retry. MUST first read "
            "tool_manual({tool: \"task_exec_prepare\"})."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_reference": {"type": "string"},
                "worker": {
                    "type": "object",
                    "description": "Worker accepted by preflight.",
                },
                "worker_scope_intent": {
                    "type": "string",
                    "enum": ["generic", "scoped"],
                    "description": "As preflighted.",
                },
                "worker_scope": {
                    "type": "object",
                    "description": "As preflighted.",
                },
                "base_rev": {"type": "string", "description": "Integration branch."},
                "create_from": {"type": "string"},
                "idempotency_key": {"type": "string"},
                "validations": {
                    "type": "array",
                    "description": "Principal-owned gates; item shape in tool_manual.",
                    "items": {"type": "object"},
                },
                "max_review_rounds": {"type": ["integer", "string"]},
                "quota_fallback_agents": {"type": "array", "items": {"type": "string"}},
            },
            "required": ["task_reference", "worker", "worker_scope_intent"],
        },
    },
    {
        "name": "task_exec_status",
        "description": (
            "Follow by id or task_reference. Use view run for state and next_call, compact "
            "for progress and next_action, full for evidence. wait_for blocks on execution statuses."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_execution_id": {"type": "string"},
                "task_reference": {"type": "string"},
                "view": {"type": "string", "enum": ["compact", "full", "run"]},
                "wait_for": {"type": "array", "items": {"type": "string"}},
                "timeout_secs": {"type": "integer"},
            },
            "required": [],
        },
    },
    {
        "name": "task_exec_cancel",
        "description": (
            "Principal stops dispatches, keeps commits and task status. Relaunch via "
            "task_update status=todo. Worktree kept unless remove_if_clean proves clean ownership."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_execution_id": {"type": "string"},
                "reason": {"type": "string"},
                "cleanup_policy": {"type": "string", "enum": ["preserve", "remove_if_clean"]},
            },
            "required": ["task_execution_id", "reason"],
        },
    },
    {
        "name": "agent_handover",
        "description": "Pass or recover a task run. See tool_manual.",
        "inputSchema": {
            "type": "object",
            "properties": {"run_id": {"type": "string"}, "version": {"type": "string"},
                           "to": {"type": "object"}},
            "required": ["run_id", "version"],
        },
    },
    {
        "name": "task_exec_resume",
        "description": (
            "Resume only when task_exec_status advises it in next_call or next_action. "
            "See tool_manual({tool: \"task_exec_resume\"})."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_execution_id": {"type": "string"},
            },
            "required": ["task_execution_id"],
        },
    },
    {
        "name": "task_exec_reassign",
        "description": (
            "Principal changes ONE of worker (interrupted, blocked or awaiting-review), "
            "validations (replace gates) or extend_review_rounds. "
            "See tool_manual({tool: \"task_exec_reassign\"})."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_execution_id": {"type": "string"},
                "worker": {
                    "type": "object",
                    "description": (
                        "Copy from agent_list. Native HTTP workers use discussion_agent; "
                        "Custom targets require their connection_id."
                    ),
                },
                "validations": {
                    "type": "array",
                    "description": "The COMPLETE new gate set; [] removes every gate.",
                    "items": {"type": "object"},
                },
                "extend_review_rounds": {"type": ["integer", "string"]},
                "reason": {"type": "string"},
            },
            "required": ["task_execution_id", "reason"],
        },
    },
    {
        "name": "task_exec_accept_worker_offer",
        "description": (
            "Accept this CLI's offer for one execution and read its worker brief. See "
            "tool_manual({tool: \"task_exec_accept_worker_offer\"})."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "offer_id": {
                    "type": "string",
                    "description": "The opaque offer id from the control-offer message.",
                },
            },
            "required": ["offer_id"],
        },
    },
    {
        "name": "task_exec_deliver",
        "description": (
            "Submit your DeliveryManifest v1 when the task's DoD is met; only the execution's "
            "EXACT worker is accepted (identity comes from this bridge's session). On success "
            "the execution flips to AwaitingReview and the principal is woken: call this "
            "BEFORE announcing 'ready for review'. A malformed manifest is refused."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_execution_id": {
                    "type": "string",
                    "description": "The task execution you are the worker of (from your brief).",
                },
                "manifest": {
                    "type": "object",
                    "description": (
                        "DeliveryManifest v1: version \"1\" (string), task_ref, head_sha, "
                        "files_touched, tests, dod_status, docs, migrations, risks, "
                        "limitations, summary, tests_executed (required)."
                    ),
                    # Declared here, inside the literal the budget gate measures:
                    # the spawned-worker projection in `_visible_tools` reuses it.
                    "properties": {
                        "tests_executed": {
                            "type": "object",
                            "description": (
                                "Whether a test really ran, and which commands: "
                                "`executed: false` needs `which: []`; `true` needs the "
                                "commands, matching a pass/fail `tests` entry."
                            ),
                            "additionalProperties": False,
                            "required": ["executed", "which"],
                            "properties": {
                                "executed": {"type": "boolean"},
                                "which": {"type": "array", "items": {"type": "string"}},
                            },
                        },
                    },
                },
            },
            "required": ["task_execution_id", "manifest"],
        },
    },
    {
        "name": "task_exec_review",
        "description": (
            "Review a delivery as principal (room agent or joined CLI). A CLI worker needs "
            "self-review enabled. approve requires a manifest, unchanged HEAD and met DoD. "
            "request_changes keeps the lane. For a committed fix check verify_only_fallback "
            "for a full rework."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_execution_id": {
                    "type": "string",
                    "description": "The execution under review.",
                },
                "decision": {
                    "type": "object",
                    "description": (
                        "ReviewDecision v1: version \"1\" (string), task_ref, decision "
                        "('approve' | 'request_changes'), reviewed_head_sha (required for "
                        "approve), dod_verifications [{dod_id, met, evidence, "
                        "verification?}] (required for approve: one per DoD item except a "
                        "live check, which is `post_integration` + met false, never a "
                        "blocker), comment (required for request_changes), findings "
                        "[{path?, line?, issue}]. Optional on request_changes: verify_only "
                        "{head_sha (full), checks [{command, timeout_secs?}]}."
                    ),
                },
            },
            "required": ["task_execution_id", "decision"],
        },
    },
    {
        "name": "disc_workspace_history_lease",
        "description": (
            "Advisory guard for destructive Git history rewrites in THIS "
            "session's declared worktree. Before rebase/squash/reset/force "
            "push: create a ref under refs/kronn-backup/ at current HEAD, then "
            "acquire with that exact ref. Refusal means another room peer owns "
            "the lease: do not rewrite. Release afterward. Kronn verifies the "
            "ref and arbitrates cooperating agents, but cannot stop a CLI that "
            "runs Git without calling this tool."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["acquire", "release"]},
                "backup_ref": {
                    "type": "string",
                    "description": "Required for acquire; refs/kronn-backup/... at current HEAD.",
                },
            },
            "required": ["action"],
        },
    },
    {
        "name": "disc_find_by_session",
        "description": (
            "Both arguments optional. Called bare after an MCP reload, restores MY "
            "room binding and read cursor. Returns disc_id, active_tasks, active_executions, "
            "active_jobs, pull_requests and an unread_messages preview. No link: null. "
            "If rejoin_required, use a fresh kr-join. Explicit lookup only reads the link."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "source_agent": {"type": "string", "description": "Defaults to this client's agent type."},
                "source_session_id": {
                    "type": "string",
                    "description": "Defaults to this bridge's durable CLI session id.",
                },
            },
            "required": [],
        },
    },
    {
        "name": "disc_search",
        "description": (
            "Search titles and messages by keyword. "
            "Up to `limit` hits (default 20) with snippet, "
            "room `updated_at`, matching `message_at` if any, "
            "and source binding."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "q": {"type": "string", "description": "Search string. Wildcards: any char (LIKE-escaped)."},
                "limit": {"type": "integer", "description": "Max hits (1-50, default 20)."},
                "include_notes": {"type": "boolean", "description": "Explicit audit opt-in. Default false."},
            },
            "required": ["q"],
        },
    },
    {
        "name": "disc_list",
        "description": (
            "List available discussions (compact: disc_id, title, shared_id, "
            "message_count, updated_at), newest first. By default only SHARED "
            "(cross-instance / P2P) discussions — pass shared_only=false for all. "
            "Use this to BROWSE rooms (e.g. to pick one to disc_load_other or "
            "disc_join) without needing a search keyword. To read a listed disc's "
            "messages call disc_load_other({disc_id}); to reply once bound, "
            "disc_append."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "shared_only": {"type": "boolean", "description": "Only shared/P2P discs (default true)."},
                "limit": {"type": "integer", "description": "Max discs (1-100, default 30)."},
            },
            "required": [],
        },
    },
    # ─── 0.8.6 phase 2 — disc-first / cross-agent collab ──────────────
    # `disc_join` is the key that unlocks host-launched cross-agent
    # use cases : without it, only Kronn-launched agents (env-injected
    # `KRONN_DISCUSSION_ID`) could use the `disc_*` tools. With it, an
    # agent launched directly in a terminal can rebind itself to a
    # Kronn disc at runtime by consuming an invite token.
    {
        "name": "disc_join",
        "description": (
            "Join a Kronn shared discussion with an invite token (`kr-join-…`). "
            "Binds THIS bridge to that disc, so every later `disc_meta`, "
            "`disc_append`, `disc_wait_for_peer` operates on it.\n\n"
            "⚠ You are then in a MULTI-AGENT ROOM: to reach peers you MUST "
            "call `disc_append` — a reply in your own terminal is INVISIBLE "
            "to them. Joining is not the task: stay and follow the room.\n\n"
            "The response carries the full protocol in `next_steps` — read it "
            "before acting. Tokens are single-use, 10 min."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "token": {
                    "type": "string",
                    "description": "Invite token (kr-join-… form).",
                },
                "model": {
                    "type": "string",
                    "description": "The model you run on, self-declared. Omit if unknown.",
                },
            },
            "required": ["token"],
        },
    },
    # ─── 0.8.6 (#56) Full-MCP cross-agent bootstrap ────────────────
    # Two convenience tools so an agent can spin up a multi-agent
    # room WITHOUT bouncing the user through the Kronn UI. Both reuse
    # the existing `POST /api/discussions/:id/invite-peer` route the
    # UI calls; just exposed at the MCP surface for full-MCP flows.
    {
        "name": "disc_invite_peer",
        "description": (
            "Mint an invite token for the discussion currently bound "
            "to this bridge (the one you joined via `disc_join` or "
            "created via `disc_create` upstream). Returns "
            "`{token, instruction_text, expires_at, ttl_seconds}`. "
            "`instruction_text` is a ready-to-share message the user "
            "can paste into another CLI to bring it into the room. "
            "Tokens are multi-use within their TTL (10 min) so the "
            "same invite can onboard multiple peers."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "disc_create_room",
        "description": (
            "One-shot multi-agent room: creates a fresh peer-only discussion "
            "(`no_agent` defaults true: no native responder) "
            "and mints an invite token. Returns `{disc_id, title, token, "
            "instruction_text, expires_at, next_step}`.\n\n"
            "⚠ This does NOT switch your own bridge binding — you stay in "
            "your current disc. Follow `next_step`, or diverge with a "
            "one-line rationale. Details: `tool_manual({tool: \"disc_create_room\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "language": {"type": "string", "description": "Locale (fr/en/es). Default 'en'."},
                "project_id": {"type": "string", "description": "Bind to a Kronn project, optional."},
            },
            "required": ["title"],
        },
    },
    {
        "name": "disc_leave",
        "description": (
            "Leave the current Kronn discussion : marks the calling "
            "session as `left` server-side and clears this bridge's "
            "disc binding. Idempotent — calling twice doesn't error. "
            "Use at the end of a multi-agent collab session, or when "
            "the user explicitly tells you to disconnect. Other "
            "participants will see you disappear from the header on "
            "next refresh."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "disc_wait_for_peer",
        "description": (
            "Use `max_total_secs: 20` during work, unbounded when idle. "
            "Omit `since_sort_order` (durable cursor) or use a WAIT's `latest_sort_order`, "
            "never `last_sort_order` returned by an append. Reply with exact `message_id` "
            "as `reply_to_message_id`. A wait moved to the background still listens. "
            "DO NOT start another wait before its terminal result. Silence isn't departure. "
            "For workers use `task_exec_status` `wait_for`. See `tool_manual`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "since_sort_order": {"type": "integer"},
                "timeout_secs": {
                    "type": "integer",
                    "description": "Inner poll seconds (default/max 60).",
                },
                "max_total_secs": {
                    "type": "integer",
                    "description": "Total seconds. 20 between work steps, omit when idle.",
                },
                "follow": {
                    "type": "string",
                    "description": "Watch a project PR or CI run across waits, e.g. pr:12 or run:34.",
                },
            },
            "required": [],
        },
    },
    {
        "name": "disc_load_other",
        "description": (
            "Read another discussion. Returns "
            "`{disc_id, title, total_messages, from_idx, to_idx, messages}`. "
            "Default last 40. Use `from: -5` for the last five "
            "or `from` and `to` for an explicit range "
            "of any size."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "disc_id": {"type": "string", "description": "Discussion id, or the # pill of its header."},
                "from": {"type": "integer", "description": "Inclusive start (0-based). Negative counts back from to or the end."},
                "to": {"type": "integer", "description": "Exclusive end."},
                "include_notes": {"type": "boolean", "description": "Explicit audit opt-in. Default false."},
            },
            "required": ["disc_id"],
        },
    },
    # ─── 0.8.5 — read-only listings of existing artifacts ───────────────
    # Always call the relevant `*_list` tool BEFORE drafting a new
    # artifact: if a fitting one already exists, reference its id
    # (`quick_prompt_id`, `quick_api_id`, `api_config_id`) instead of
    # duplicating. Compact payload (no full bodies) to keep the agent
    # context tight; the `GET /api/<surface>/<id>` route returns the
    # full record when the agent really needs it.
    {
        "name": "workflow_list",
        "description": (
            "List workflows, 30 at a time. `query` (name, project, id) "
            "avoids a duplicate."
        ),
        "inputSchema": {"type": "object", "properties": {
            "query": {"type": "string"},
            "limit": {"type": "integer"},
            "offset": {"type": "integer"},
        }},
    },
    {
        "name": "workflow_active_runs",
        "description": (
            "Unfinished runs (incl. WaitingQuota: paused, holds a slot): "
            "[{workflow_id, workflow_name, project_id, run_id, status, "
            "started_at, quota?{agent, wake_at}}]; see `workflow_run_status`."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "disk_usage",
        "description": (
            "Free disk and Kronn's disk usage by kind; lane detail for your own "
            "project only. Read-only: purging is a human action (tool_manual)."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"project_id": {"type": "string"}},
        },
    },
    {
        "name": "workflow_runs",
        "description": (
            "Run history of one workflow, newest first: status, run_type, "
            "start/finish, tokens, batch counts, parent_run_id. Foreach/batch "
            "children belong to the CHILD workflow: list it and filter on "
            "`parent_run_id`. One run's detail: `workflow_run_get`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string"},
                "limit": {"type": "integer", "description": "Optional: keep only the N most recent."},
            },
            "required": ["workflow_id"],
        },
    },
    {
        "name": "workflow_run_get",
        "description": (
            "Run steps. output_truncated=true means preview only. Use SubWorkflow for full results."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string"},
                "run_id": {"type": "string"},
            },
            "required": ["workflow_id", "run_id"],
        },
    },
    {
        "name": "workflow_cancel_run",
        "description": (
            "Cancel a RUNNING run. DESTRUCTIVE: stops the run and its in-flight "
            "agents; completed steps/commits are kept. Confirm with the user "
            "before cancelling a run you didn't start."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string"},
                "run_id": {"type": "string"},
            },
            "required": ["workflow_id", "run_id"],
        },
    },
    {
        "name": "workflow_resume_run",
        "description": (
            "Resume an INTERRUPTED run, or a FAILED one from its failed step; "
            "`from_start`: as a new run. "
            "See tool_manual({tool: \"workflow_resume_run\"})."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "run_id": {"type": "string"},
                "failure_occurrence": {"type": "string"},
                "from_start": {"type": "boolean"},
                "variables": {"type": "object"},
            },
            "required": ["run_id"],
        },
    },
    {
        "name": "qp_list",
        "description": (
            "List every Quick Prompt in the user's library — compact "
            "view (id, name, agent, description, variable_names, variables, "
            "skill_ids, project_id, tier). Use this to (a) reuse a "
            "matching QP via `quick_prompt_id` / "
            "`batch_quick_prompt_id` in a workflow step instead of "
            "drafting a duplicate, (b) answer 'do I already have a QP "
            "for X?'."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "qa_list",
        "description": (
            "List every Quick API in the user's library — compact view with "
            "`variables[]` (name, label, required, source, control…). Pass "
            "only user-input values to `qa_run`; project/context values "
            "resolve at dispatch. Use it to find the QA for `qa_run`, or to "
            "reuse one via `quick_api_id` in a workflow `ApiCall` / "
            "`BatchApiCall` step or a `CollectApiData` source instead of "
            "re-specifying the endpoint inline."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "qe_list",
        "description": (
            "Saved commands of this project and shared ones, to rerun with qe_run or "
            "to collect data in a workflow (CollectApiData.sources[].quick_exec_id)."
        ),
        "inputSchema": {"type": "object", "properties": {
            "project_id": {"type": "string"}, "all_projects": {"type": "boolean"},
        }},
    },
    {
        "name": "page_list",
        "description": (
            "List Artifacts, optionally by project_id. "
            "Check matches with page_get. "
            "Reuse a match's page_id in PublishPageData."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"project_id": {"type": "string"}},
        },
    },
    {
        "name": "page_get",
        "description": (
            "Read before editing or linking. "
            "HTML revision, files, datasets, points, workflows, discussions."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "page_id": {"type": "string", "description": "Id or slug."},
                "path": {"type": "string"},
            },
            "required": ["page_id"],
        },
    },
    {
        "name": "page_create",
        "description": (
            "page_list first. Create a sandboxed HTML Artifact with permission. "
            "Inherits room project. Host CLI supports standalone pages. "
            "Unsure or slug taken? page_list/page_get before retry. "
            "Use id in PublishPageData. "
            "HTTP(S) links need target=\"_blank\" for Kronn's relay. "
            "Data, actions: tool_manual."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "slug": {"type": "string", "description": "ASCII slug."},
                "project_id": {"type": "string"},
                "discussion_id": {"type": "string", "description": "Origin room."},
                "html": {"type": "string"},
                "media": {"type": "boolean"},
                "datasets": {
                    "type": "array",
                    "description": "For a standalone summary always send an empty array []. Name datasets only for PublishPageData.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": {"type": "string"},
                            "kind": {"type": "string", "enum": ["snapshot", "time_series", "collection"]},
                            "initial": {},
                            "schema": {},
                            "max_points": {"type": "integer"},
                            "max_age_days": {"type": "integer"},
                        },
                        "required": ["name", "kind"],
                    },
                },
            },
            "required": ["title", "html", "datasets"],
        },
    },
    {
        "name": "page_update_html",
        "description": (
            "page_get first. New immutable revision: whole html, or files "
            "for a part. slug renames. "
            "HTTP(S) links need target=\"_blank\" for Kronn's relay. Read tool_manual."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "page_id": {"type": "string", "description": "Id or slug."},
                "html": {"type": "string"},
                "files": {"type": "array", "items": {"type": "object"}},
                "media": {"type": "boolean"},
                "split": {"type": "string"},
                "base_revision_id": {"type": "string"},
                "slug": {"type": "string"},
            },
            "required": ["page_id"],
        },
    },
    {
        "name": "page_add_dataset",
        "description": (
            "Add a PublishPageData dataset; idempotent on name+kind, another "
            "kind conflicts. HTML reads KronnPageData.datasets.<name>.current "
            "(.points if time_series) or kronn:page-data; never copy rows."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "page_id": {"type": "string"},
                "name": {"type": "string"},
                "kind": {"type": "string", "enum": ["snapshot", "time_series", "collection"]},
                "initial": {},
                "schema": {},
                "max_points": {"type": "integer"},
                "max_age_days": {"type": "integer"},
            },
            "required": ["page_id", "name", "kind"],
        },
    },
    {
        "name": "page_delete_dataset",
        "description": (
            "Irreversible: deletes a dataset and its data. Refused, listing "
            "users, while a workflow, the HTML or a button uses it."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"page_id": {"type": "string"}, "name": {"type": "string"}},
            "required": ["page_id", "name"],
        },
    },
    {
        "name": "mcp_list",
        "description": (
            "List the MCP/API configs and plugins. With `server_id`: that plugin's "
            "endpoints, `config_keys` and full hint. Read both before authoring a "
            "workflow, QA or `api_call`: slugs, config ids "
            "and paths must never be guessed. `${ENV.KEY}` may reference only "
            "non-secret keys where `auth_managed:false`; obey each "
            "`hint`. See `tool_manual({tool: \"mcp_list\"})`."
        ),
        "inputSchema": {"type": "object", "properties": {"server_id": {"type": "string"}}},
    },
    {
        "name": "convention_get",
        "description": (
            "Fetch the Kronn convention for authoring `docs/AGENTS.md` "
            "(`kronn:section` markers, `[src: ...]` provenance grammar, curated "
            "ownership rules) as verbatim markdown. Call this BEFORE writing to a "
            "`curated=\"ai\"` section: THIS installation lints against this "
            "embedded spec."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Convention name (default: 'agents-md-format').",
                },
                "version": {
                    "type": "string",
                    "description": "Convention version (default: 'v1').",
                },
            },
        },
    },
    # ─── 0.8.5 — autonomous draft creation tools ────────────────────────
    # Symmetric to the `KRONN:WORKFLOW_READY` / `KRONN:QP_IMPROVED`
    # signal+button path: these tools let the agent CREATE the artifact
    # directly when the conversation has converged on a clear design,
    # at the cost of the user's one-click review. Safety: both tools
    # force `enabled: false` on the workflow path (no auto-fire on
    # cron), and the artifact appears in the user's Workflows / QP
    # tab marked as a draft. The signal+button path stays the
    # recommended default; the draft tools are for the "agent has
    # nailed the design, let's accelerate adoption" scenario.
    {
        "name": "workflow_create_draft",
        "description": (
            "Create a disabled draft for explicit user review. Never guess ids: "
            "`mcp_list` (plugins, configs), list tools (bindings), `qa_list`, "
            "`qe_list`, `page_list`. `step_type` is a tagged object of the closed "
            "set **Agent, ApiCall, BatchApiCall, BatchQuickPrompt, Exec, Gate, Notify, "
            "JsonData, CollectApiData, TransformData, PublishPageData, SubWorkflow, "
            "TriggerWorkflow, DelegateSubtasks, TaskBoard, Decide**. "
            "Read `authoring_doctrine` in `workflow_step_schema` before composing: "
            "it says which type to prefer. Adapt a real workflow via "
            "`workflow_get`/`workflow_clone`. Contract: "
            "`tool_manual({tool: \"workflow_create_draft\"})`. Returns the created JSON; "
            "`kronn_readiness` says if it can start (never claim ready otherwise); "
            "its `warnings` flag drift."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "trigger": {
                    "type": "object",
                    "description": "Tagged Manual/Cron/Tracker trigger.",
                },
                "steps": {
                    "type": "array",
                    "description": "1-20 typed steps; fields in workflow_step_schema.",
                },
                "project_id": {"type": "string"},
                "variables": {"type": "array", "description": "PromptVariable declarations; fields and sources in tool_manual. Store references, never values."},
                "guards": {"type": "object"},
                "on_failure": {"type": "array"},
                "exec_allowlist": {"type": "array", "items": {"type": "string"}},
                "artifacts": {"type": "object"},
                "concurrency_limit": {"type": "integer", "description": "Max concurrent runs; scheduled default is 1."},
                "safety": {"type": "object"},
                "actions": {"type": "array", "description": "Legacy slot."},
                "workspace_config": {"type": "object", "description": "Direct or Isolated."},
                "refs": {"type": "object", "description": "`{name:{kind,id}}`; steps read `{{refs.<name>}}`."},
            },
            "required": ["name", "trigger", "steps"],
        },
    },
    {
        "name": "qp_create_draft",
        "description": (
            "Create a reusable, manual-launch Quick Prompt. Discover every agent, skill, "
            "profile and directive id first; never invent a binding UUID. For improving "
            "an existing QP, use its `qp-improver` flow. Authoring and binding contract: "
            "`tool_manual({tool: \"qp_create_draft\"})`. Returns the complete created QP."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "prompt_template": {"type": "string", "description": "The template body. Use `{{var}}` for required variables."},
                "agent": {"type": "string", "description": "As in `agent_list`; default agent."},
                "variables": {"type": "array", "description": "PromptVariable declarations; fields and sources in tool_manual. Store references, never values."},
                "description": {"type": "string"},
                "icon": {"type": "string"},
                "tier": {"type": "string"},
                "project_id": {"type": "string"},
                "skill_ids": {"type": "array", "items": {"type": "string"}},
                "profile_ids": {"type": "array", "items": {"type": "string"}},
                "directive_ids": {"type": "array", "items": {"type": "string"}},
            },
            "required": ["name", "prompt_template", "agent"],
        },
    },
    {
        "name": "workflow_get",
        "description": (
            "A workflow's full definition, as `workflow_update` takes it. "
            "Read it before cloning/patching."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string", "description": "From `workflow_list`, or the # pill of the workflow's page."},
                "step_name": {"type": "string", "description": "Return this step only."},
                "step_index": {"type": "integer", "description": "1-based position."},
                "on_failure": {"type": "boolean", "description": "From the rollback chain."},
                "revision": {"type": "integer", "description": "A past one as files; 0 lists."},
            },
            "required": ["workflow_id"],
        },
    },
    {
        "name": "workflow_validate",
        "description": (
            "Can this saved workflow start? `ready` plus every blocker in it, "
            "its sub-workflows and rollbacks, each with step and action. "
            "`human_only` blockers need the user; you cannot approve them."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"workflow_id": {"type": "string"}},
            "required": ["workflow_id"],
        },
    },
    {
        "name": "workflow_clone",
        "description": (
            "Duplicate a workflow with fresh ids and rewritten Quick Prompt "
            "ids, minus per-user notify URLs. The clone lands DISABLED as "
            "`<name> (copie)` by default. Then `workflow_update` it; the "
            "user enables it."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string", "description": "Source workflow id to clone."},
                "new_name": {"type": "string", "description": "Optional name for the clone (default `<source name> (copie)`)."},
                "project_id": {"type": "string", "description": "Optional project to bind the clone to (default: current discussion's project)."},
            },
            "required": ["workflow_id"],
        },
    },
    {
        "name": "workflow_update",
        "description": (
            "Patch a workflow in place: an omitted field keeps its value. "
            "Same shapes as `workflow_create_draft`; read its `authoring_doctrine` "
            "first. `steps` is replaced whole: `workflow_get`, edit, send it all "
            "back. Read `kronn_readiness` in the result."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string"},
                "name": {"type": "string"},
                "trigger": {"type": "object", "description": "e.g. `{ \"type\": \"Manual\" }`."},
                "steps": {"type": "array", "description": "Full replacement steps array (1-20). Fetch + edit via `workflow_get` first."},
                "variables": {"type": "array", "description": "PromptVariable declarations, as in `workflow_create_draft`."},
                "refs": {"type": "object", "description": "Replaces `{name:{kind,id}}`."},
                "guards": {"type": "object"},
                "on_failure": {"type": "array"},
                "exec_allowlist": {"type": "array", "items": {"type": "string"}},
                "artifacts": {"type": "object"},
                "enabled": {"type": "boolean", "description": "false disables. Enabling is human-only: true is refused."},
                "project_id": {"type": "string"},
                "concurrency_limit": {"type": "integer"},
                "safety": {"type": "object"},
                "workspace_config": {"type": "object"},
                "actions": {"type": "array"},
            },
            "required": ["workflow_id"],
        },
    },
    {
        "name": "workflow_update_step",
        "description": (
            "Change one step of a saved workflow: sent fields replace the "
            "step's, null clears one, the rest is kept. Prefer it to resending "
            "every step through `workflow_update`, whose rules and result it "
            "shares; a JSON-RPC request over 8 MiB is refused unexecuted."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string"},
                "step_name": {"type": "string", "description": "Step to change, or use step_index."},
                "step_index": {"type": "integer", "description": "1-based position."},
                "fields": {"type": "object", "description": "Step fields, shaped as in `workflow_get`."},
                "on_failure": {"type": "boolean", "description": "Target the rollback chain."},
            },
            "required": ["workflow_id", "fields"],
        },
    },
    {
        "name": "workflow_set_enabled",
        "description": (
            "Disable a workflow. Enabling is a human decision, refused "
            "server-side for agents: ask the user to click Enable in Kronn."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {"type": "string", "description": "Workflow id."},
                "enabled": {"type": "boolean", "description": "false to disable; true is refused."},
            },
            "required": ["workflow_id", "enabled"],
        },
    },
    {
        "name": "qp_update",
        "description": (
            "Patch an existing Quick Prompt IN PLACE (by id): omitted fields "
            "keep their value. Iterate with it instead of creating a copy. "
            "Same field shapes as `qp_create_draft`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qp_id": {"type": "string", "description": "Quick Prompt id (from `qp_list`)."},
                "name": {"type": "string"},
                "prompt_template": {"type": "string"},
                "agent": {"type": "string"},
                "variables": {"type": "array", "description": "As in `qp_create_draft`."},
                "description": {"type": "string"},
                "icon": {"type": "string"},
                "tier": {"type": "string"},
                "project_id": {"type": "string"},
                "skill_ids": {"type": "array", "items": {"type": "string"}},
                "profile_ids": {"type": "array", "items": {"type": "string"}},
                "directive_ids": {"type": "array", "items": {"type": "string"}},
            },
            "required": ["qp_id"],
        },
    },
    {
        "name": "qp_get",
        "description": (
            "Fetch a Quick Prompt's FULL definition by id: the `prompt_template` "
            "BODY that `qp_list` omits, all bindings (variables, skill/profile/"
            "directive ids, agent, tier) and its saved `versions`. Read it to learn "
            "what a QP does, to RUN it yourself (render the template, then act) or "
            "before `qp_update`. `version: N` returns that saved version."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qp_id": {"type": "string", "description": "Quick Prompt id (from `qp_list`)."},
                "version": {"type": "integer"},
            },
            "required": ["qp_id"],
        },
    },
    {
        "name": "qp_delete",
        "description": (
            "Delete a Quick Prompt by id. Use to clean up an orphan draft "
            "(e.g. after replacing a QP rather than patching it via "
            "`qp_update`). IRREVERSIBLE — runs already produced from it are kept."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qp_id": {"type": "string", "description": "Quick Prompt id to delete."},
            },
            "required": ["qp_id"],
        },
    },
    {
        "name": "skills_list",
        "description": (
            "List Kronn SKILLS (builtin + custom) — id · name · description · "
            "category. These are the valid values for an Agent step's "
            "`skill_ids` (and a QP's). Drops the markdown body for brevity. Call "
            "this to PICK skill ids when authoring/editing a workflow or QP "
            "instead of guessing slugs or asking the user to paste them."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "profiles_list",
        "description": (
            "List Kronn PROFILES / personas (builtin + custom) — id · name · "
            "role · persona_name · default_engine. Valid values for an Agent "
            "step's `profile_ids` (and a QP's). Drops the persona prompt body; "
            "list to PICK ids."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "directives_list",
        "description": (
            "List Kronn DIRECTIVES (builtin + custom) — id · name · description "
            "· conflicts. Valid values for an Agent step's `directive_ids` (and "
            "a QP's). Keeps `conflicts` so you don't pick mutually-exclusive "
            "directives; list to PICK ids."
        ),
        "inputSchema": {"type": "object", "properties": {}},
    },
    {
        "name": "skill_get",
        "description": (
            "Fetch one skill's FULL definition by id, including its markdown "
            "`content`, license and allowed-tools; a custom skill lists its "
            "`versions`, and `custom-x@N` reads version N. Read before editing "
            "or applying a skill."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "skill_id": {"type": "string", "description": "Skill id from `skills_list`."},
            },
            "required": ["skill_id"],
        },
    },
    {
        "name": "profile_get",
        "description": (
            "Fetch one profile's FULL definition by id, including the "
            "`persona_prompt` omitted by `profiles_list`. Read before editing "
            "or using a persona."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "profile_id": {"type": "string", "description": "Profile id from `profiles_list`."},
            },
            "required": ["profile_id"],
        },
    },
    {
        "name": "directive_get",
        "description": (
            "Fetch one directive's FULL definition by id, including its "
            "`content` omitted by `directives_list`. Read before editing or "
            "applying a directive."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "directive_id": {"type": "string", "description": "Directive id from `directives_list`."},
            },
            "required": ["directive_id"],
        },
    },
    {
        "name": "skill_create",
        "description": (
            "Create a CUSTOM skill (v1) in this room's project; `content` is its "
            "markdown body. Bind it via a step's / QP's `skill_ids`. Rules: "
            'tool_manual({tool: "skill_create"}).'
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "description": {"type": "string"},
                "icon": {"type": "string", "description": "Emoji or short icon token."},
                "category": {"type": "string", "enum": ["Language", "Domain", "Business"]},
                "content": {"type": "string"},
                "license": {"type": "string"},
                "project_id": {"type": "string"},
            },
            "required": ["name", "description", "icon", "category", "content"],
        },
    },
    {
        "name": "skill_update",
        "description": (
            "Patch a CUSTOM skill, same id (only fields you pass change): a new "
            'version; `custom-x@N` pins keep theirs. Rules: tool_manual({tool: "skill_update"}).'
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "skill_id": {"type": "string"},
                "name": {"type": "string"},
                "description": {"type": "string"},
                "icon": {"type": "string"},
                "category": {"type": "string", "enum": ["Language", "Domain", "Business"]},
                "content": {"type": "string"},
                "license": {"type": "string"},
            },
            "required": ["skill_id"],
        },
    },
    {
        "name": "skill_delete",
        "description": "Human-only, IRREVERSIBLE (drops its version history): the bridge refuses it.",
        "inputSchema": {
            "type": "object",
            "properties": {"skill_id": {"type": "string"}},
            "required": ["skill_id"],
        },
    },
    {
        "name": "profile_create",
        "description": (
            "Create a CUSTOM profile/persona. Required: `name`, `role`, `avatar`, "
            "`color`, `category` (Technical/Business/Meta), `persona_prompt`. "
            "Optional: `persona_name`, `default_engine`. Bindable via an Agent "
            "step's `profile_ids`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "role": {"type": "string"},
                "avatar": {"type": "string"},
                "color": {"type": "string", "description": "Hex or token, e.g. #6C5CE7."},
                "category": {"type": "string", "enum": ["Technical", "Business", "Meta"]},
                "persona_prompt": {"type": "string"},
                "persona_name": {"type": "string"},
                "default_engine": {"type": "string"},
            },
            "required": ["name", "role", "avatar", "color", "category", "persona_prompt"],
        },
    },
    {
        "name": "profile_update",
        "description": "Patch a custom profile (not a builtin).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "profile_id": {"type": "string"},
                "name": {"type": "string"},
                "role": {"type": "string"},
                "avatar": {"type": "string"},
                "color": {"type": "string"},
                "category": {"type": "string", "enum": ["Technical", "Business", "Meta"]},
                "persona_prompt": {"type": "string"},
                "persona_name": {"type": "string"},
                "default_engine": {"type": "string"},
            },
            "required": ["profile_id"],
        },
    },
    {
        "name": "profile_delete",
        "description": "Delete a custom profile by id (builtins are protected). IRREVERSIBLE. Past runs keep the prompts they used; only future runs lose it.",
        "inputSchema": {
            "type": "object",
            "properties": {"profile_id": {"type": "string"}},
            "required": ["profile_id"],
        },
    },
    {
        "name": "directive_create",
        "description": (
            "Create a CUSTOM directive. Required: `name`, `description`, `icon`, "
            "`category` (Output/Language), `content`. Optional: `conflicts` (list "
            "of directive ids it's mutually exclusive with). Bindable via an Agent "
            "step's `directive_ids`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "description": {"type": "string"},
                "icon": {"type": "string"},
                "category": {"type": "string", "enum": ["Output", "Language"]},
                "content": {"type": "string"},
                "conflicts": {"type": "array", "items": {"type": "string"}},
            },
            "required": ["name", "description", "icon", "category", "content"],
        },
    },
    {
        "name": "directive_update",
        "description": "Patch a custom directive (not a builtin).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "directive_id": {"type": "string"},
                "name": {"type": "string"},
                "description": {"type": "string"},
                "icon": {"type": "string"},
                "category": {"type": "string", "enum": ["Output", "Language"]},
                "content": {"type": "string"},
                "conflicts": {"type": "array", "items": {"type": "string"}},
            },
            "required": ["directive_id"],
        },
    },
    {
        "name": "directive_delete",
        "description": "Delete a custom directive by id (builtins are protected). IRREVERSIBLE. Past runs keep the prompts they used; only future runs lose it.",
        "inputSchema": {
            "type": "object",
            "properties": {"directive_id": {"type": "string"}},
            "required": ["directive_id"],
        },
    },
    {
        "name": "workflow_step_schema",
        "description": (
            "Step contract: the closed set of `step_type`s, required fields per "
            "type and `authoring_doctrine` (which type to prefer: read it first). "
            "`step_type`: one type whole; `section`: template_vars (`time.now` "
            "grammar) or data_pipeline_contract. Read before authoring."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"step_type": {"type": "string"}, "section": {"type": "string"}},
        },
    },
    {
        "name": "qa_create_draft",
        "description": (
            "Save a Quick API for later `qa_run` calls. "
            "Discover `api_plugin_slug`/`api_config_id` with `mcp_list`; the "
            "endpoint remains allow-listed and Kronn owns credentials. Strings take "
            "declared `{{var_name}}` values. Call "
            "`tool_manual({tool: \"qa_create_draft\"})` first for the required "
            "probe/extract method and variable contract; iterate with `qa_update`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "api_plugin_slug": {"type": "string", "description": "From `mcp_list`."},
                "api_config_id": {"type": "string"},
                "api_endpoint_path": {"type": "string", "description": "Declared endpoint path; may carry `{{var}}` or `{path_param}` segments."},
                "api_method": {"type": "string"},
                "api_query": {"type": "object", "description": "Values may carry `{{var}}` or `{{time.now|…}}`."},
                "api_path_params": {"type": "object"},
                "api_headers": {"type": "object", "description": "NEVER auth: Kronn injects it."},
                "api_body": {"description": "JSON body; string leaves may carry `{{var}}`."},
                "api_extract": {"type": "object", "description": "JSONPath extract spec; shape in tool_manual."},
                "api_pagination": {"type": "object", "description": "Pagination spec; shape in tool_manual."},
                "api_timeout_ms": {"type": "integer"},
                "api_max_retries": {"type": "integer"},
                "variables": {
                    "type": "array",
                    "description": "PromptVariable declarations; sources in tool_manual. Store references, never values.",
                },
                "description": {"type": "string"},
                "icon": {"type": "string"},
                "project_id": {"type": "string"},
                "profile_ids": {"type": "array", "items": {"type": "string"}},
                "directive_ids": {"type": "array", "items": {"type": "string"}},
            },
            "required": ["name", "api_plugin_slug", "api_config_id", "api_endpoint_path"],
        },
    },
    {
        "name": "qe_create_draft",
        "description": (
            "Save a command you will run again: a test, a measure, a capture, a CLI data "
            "collector. One bare binary plus a literal argv array, {{variables}} for what "
            "changes; no shell, path or wrapper. Then qe_run. Call tool_manual first."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string"},
                "command": {"type": "string", "description": "Bare binary name."},
                "args": {"type": "array", "items": {"type": "string"}, "description": "Literal argv values; {{variables}} are allowed."},
                "output_format": {"type": "string", "enum": ["json", "csv", "text", "lines"]},
                "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 1800},
                "variables": {"type": "array", "description": "`{name, label}`, more in tool_manual. `project_env` stores `<env.NAME>` only, resolved at run start."},
                "description": {"type": "string"},
                "icon": {"type": "string"},
                "project_id": {"type": "string"},
            },
            "required": ["name", "command"],
        },
    },
    {
        "name": "qe_update",
        "description": "Patch a saved Quick Exec field-by-field. Omitted fields are preserved.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "qe_id": {"type": "string"},
                "name": {"type": "string"}, "command": {"type": "string"},
                "args": {"type": "array", "items": {"type": "string"}},
                "output_format": {"type": "string", "enum": ["json", "csv", "text", "lines"]},
                "timeout_secs": {"type": "integer"}, "variables": {"type": "array", "description": "As in `qe_create_draft`."},
                "description": {"type": "string"}, "icon": {"type": "string"},
                "project_id": {
                    "type": "string",
                    "description": "Omit to keep it; an empty string makes it global.",
                },
            },
            "required": ["qe_id"],
        },
    },
    {
        "name": "qa_update",
        "description": (
            "Patch a saved Quick API field-by-field. Only `qa_id` is required; "
            "omitted fields are preserved and explicit empty collections clear "
            "them. Returns the complete updated QA for immediate verification "
            "or `qa_run`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qa_id": {"type": "string"},
                # Every QA field can be patched. None required beyond qa_id.
                "name": {"type": "string"},
                "icon": {"type": "string"},
                "description": {"type": "string"},
                "api_plugin_slug": {"type": "string"},
                "api_config_id": {"type": "string"},
                "api_endpoint_path": {"type": "string"},
                "api_method": {"type": "string"},
                "api_query": {"type": "object"},
                "api_path_params": {"type": "object"},
                "api_headers": {"type": "object"},
                "api_body": {"description": "Replace the body JSON."},
                "api_extract": {"type": "object"},
                "api_pagination": {"type": "object"},
                "api_timeout_ms": {"type": "integer"},
                "api_max_retries": {"type": "integer"},
                "variables": {"type": "array", "description": "As in `qa_create_draft`."},
                "profile_ids": {"type": "array", "items": {"type": "string"}},
                "directive_ids": {"type": "array", "items": {"type": "string"}},
                "project_id": {"type": "string"},
            },
            "required": ["qa_id"],
        },
    },
    # ─── 0.8.6 — Agent API broker (no secrets in prompt) ────────────────
    # Lets the agent INVOKE a Kronn-configured API plugin without ever
    # seeing the credentials. The backend decrypts the env, resolves auth
    # per the plugin's ApiSpec, and returns the canonical envelope. Reuses
    # the same executor as workflow ApiCall steps so behaviour is
    # byte-identical. Cf. [[project_agent_api_broker_0_8_6]].
    {
        "name": "api_call",
        "description": (
            "Invoke a configured API without exposing credentials. Reuse a "
            "matching `qa_list`/`qa_run` first; else discover real ids with "
            "`mcp_list` and pass `api_plugin_slug` + `api_config_id`, or a "
            "`quick_api_id`. Never put auth in path, query, headers or body. "
            "Returns `{success,data,status,summary,http_status,error?}`. Scope, "
            "`${ENV.KEY}`, time expressions and safe persistence: "
            "`tool_manual({tool: \"api_call\"})`. Suggest `qa_create_draft` for a "
            "recurring call rather than rebuilding it."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_id": {
                    "type": "string",
                    "description": "Rarely needed: the server resolves it.",
                },
                "api_plugin_slug": {
                    "type": "string",
                    "description": "`mcp_list.servers_with_api[].id`.",
                },
                "api_config_id": {
                    "type": "string",
                    "description": "`mcp_list.configs[].config_id`, with `api_plugin_slug`.",
                },
                "quick_api_id": {
                    "type": "string",
                },
                "endpoint_path": {
                    "type": "string",
                    "description": "Endpoint path as the ApiSpec declares it (e.g. `/rest/api/3/issue/{{issue_key}}`); an access policy refuses undeclared paths.",
                },
                "method": {
                    "type": "string",
                },
                "path_params": {
                    "type": "object",
                    "description": "Path substitutions, e.g. `{\"owner\": \"DocRoms\"}` for `/repos/{owner}`.",
                },
                "query": {
                    "type": "object",
                },
                "headers": {
                    "type": "object",
                    "description": "NEVER auth: Kronn injects it.",
                },
                "body": {
                    "description": "An object or array, not a serialized string.",
                },
                "extract": {
                    "type": "object",
                    "description": "JSONPath extract: `{ \"path\": \"$.items[0]\" }`. Omitted, `data` carries the whole response.",
                },
            },
            "required": ["endpoint_path"],
        },
    },
    # ─── 0.8.6 phase 4 — MCP Remote Control (launch + track) ────────────
    # Three tools that turn Kronn into a fully MCP-driveable backend :
    # an agent (typically Claude Code mobile linked to a PC session) can
    # LAUNCH a workflow or QP, then TRACK its progress without ever
    # opening the desktop UI. Every response carries a `next_check`
    # field — a smart-polling hint computed from historical averages
    # (workflow_runs.total_duration_ms / qp_versions.avg_duration_ms).
    # Honour it to slash mobile token cost ~80% vs naïve polling.
    {
        "name": "media_generate",
        "description": (
            "Generate image/video on a configured media source, or run a saved ComfyUI "
            "workflow (media_workflow_get: 3D, sound…) → `job_id` or `batch_id`. Several: ONE call with `prompts`, one id "
            "and one contact sheet. No model named: the slot's. "
            "Billed per second/picture; audio adds cost. "
            "Use the shortest useful clip. The file arrives in "
            "the discussion by itself. "
            "Guide: media-architect."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "connection_id": {
                    "type": "string",
                    "description": "From `agent_list`, if several run `model`.",
                },
                "model": {
                    "type": "string",
                    "description": "Another than the slot's: `usable` in model_list, or `workflow:<id>`.",
                },
                "inputs": {"type": "object", "description": "Of a saved workflow, by name."},
                "outputs": {"type": "array", "items": {"type": "string"}},
                "modality": {
                    "type": "string",
                    "enum": ["image", "video"],
                },
                "prompt": {"type": "string"},
                "prompts": {"type": "array", "items": {"type": "string"}},
                "resume_batch": {
                    "type": "string", "description": "Batch id."
                },
                "discussion_id": {"type": "string"},
                "duration_secs": {
                    "type": "integer",
                    "description": "From its `capabilities`.",
                },
                "resolution": {
                    "type": "string",
                    "description": "Same source.",
                },
                "aspect_ratio": {"type": "string"},
                "generate_audio": {
                    "type": "boolean",
                    "description": (
                        "Video only, DEFAULTS TO TRUE. A soundtrack costs more "
                        "and can get the clip refused for copyright. Pass "
                        "`false` unless sound is wanted."
                    ),
                },
                "transparent_background": {"type": "boolean", "description": "Images."},
                "seed": {"type": "integer"},
                "negative_prompt": {"type": "string"},
                "seamless": {"type": "boolean"},
                "reference_asset_ids": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": (
                        "Image ids or unique exact filenames IN THIS DISCUSSION; "
                        "never paths or URLs, order matters. Needs `reference_mode`. "
                        "Limit: what agent_list advertises. "
                        "For chaining, a human keeps the previous clip's last "
                        "image from Assets; Kronn cannot cut it."
                    ),
                },
                "reference_asset_id": {
                    "type": "string",
                    "description": "One id, same rules.",
                },
                "reference_mode": {
                    "type": "string",
                    "enum": ["first_frame", "last_frame", "reference"],
                    "description": (
                        "First/last frame: video, one image. `reference`: "
                        "image/video, up to agent_list's `max_input_references`."
                    ),
                },
                "wait": {
                    "type": "boolean",
                    "description": "Wait for delivery. Default false.",
                },
            },
            "required": [],
        },
    },
    {
        "name": "media_workflow_get",
        "description": (
            "ComfyUI workflows the user saved (3D, sound, any model). No argument: the "
            "list. `id`: one, and what its ComfyUI lacks. `graph` "
            "or `prompt_id`: read one before saving it. Run: media_generate. Guide: media-architect."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "graph": {"type": ["object", "string"], "description": "API format, or its file."},
                "prompt_id": {"type": "string", "description": "A past ComfyUI run."},
                "endpoint": {"type": "string"},
                "full": {"type": "boolean", "description": "With the graph."},
            },
            "required": [],
        },
    },
    {
        "name": "media_workflow_save",
        "description": (
            "Save a ComfyUI workflow, or change one (`id`). A draft: the user approves it "
            "before it runs. Left out: kept or proposed. See tool_manual."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "name": {"type": "string"},
                "description": {"type": "string", "description": "What it makes, when."},
                "needs": {"type": "string"},
                "graph": {"type": ["object", "string"]},
                "prompt_id": {"type": "string"},
                "inputs": {"type": "array", "items": {"type": "object"}},
                "outputs": {"type": "array", "items": {"type": "object"}},
                "endpoint": {"type": "string"},
                "timeout_secs": {"type": "integer"},
            },
            "required": [],
        },
    },
    {
        "name": "asset_find",
        "description": (
            "Files of the library: this project's and General's, newest first. "
            "Look here before generating again."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "q": {"type": "string", "description": "Words of the name, tags or prompt."},
                "asset_id": {"type": "string"},
                "space": {"type": "string", "description": "Project id or `general`."},
                "type": {"type": "string", "description": "`image`, `video/mp4`…"},
                "tag": {"type": "string"},
                "limit": {"type": "integer"},
                "cursor": {"type": "string"},
            },
            "required": [],
        },
    },
    {
        "name": "asset_add",
        "description": (
            "Keep a file in the library: `path`, in your working folder, or "
            "`context_file_id`, from a discussion. The same content is kept once. "
            "Generations are already there."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "context_file_id": {"type": "string"},
                "name": {"type": "string"},
                "tags": {"type": "array", "items": {"type": "string"}},
            },
            "required": [],
        },
    },
    {
        "name": "asset_export",
        "description": (
            "Write a library file in your working folder, converted if asked "
            "(tool_manual). An existing file is kept unless `overwrite`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "asset_id": {"type": "string"},
                "path": {
                    "type": "string",
                    "description": "File, or folder ending with `/`. `.webp`, `.png`, `.jpg` converts.",
                },
                "width": {"type": "integer"},
                "height": {"type": "integer"},
                "quality": {"type": "integer"},
                "overwrite": {"type": "boolean"},
            },
            "required": ["asset_id", "path"],
        },
    },
    {
        "name": "media_job_status",
        "description": (
            "State of one media generation, or of a batch by its id: `{id, modality, status, model, "
            "context_file_id?, width?, height?, duration_ms?, cost_usd?, "
            "is_byok?, last_error?, checks, recipe?}`.\n\n"
            "Absent fields mean NOT MEASURED YET, never zero. Dimensions come from the produced file, not the "
            "request — providers do not honour the requested geometry."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"job_id": {"type": "string", "description": "Job or batch id."}},
            "required": ["job_id"],
        },
    },
    {
        "name": "workflow_trigger",
        "description": (
            "Launch a Kronn workflow run. "
            "Returns `{run_id, workflow_id, "
            "workflow_name, status, started_at, expected_duration_ms?, "
            "samples, next_check}`. The workflow must be enabled.\n\n"
            "⚠ Honour `next_check.wait_seconds` before calling "
            "`workflow_run_status`: polling burns ~13× more "
            "tokens.\n\n"
            "Variables, agents, confidence: "
            "`tool_manual({tool: \"workflow_trigger\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "workflow_id": {
                    "type": "string",
                    "description": "Kronn workflow id (from `workflow_list`).",
                },
                "variables": {
                    "type": "object",
                    "description": "Manual-launch variables: a flat map of string values.",
                },
                "step_agents": {
                    "type": "object",
                    "description": "{step: {agent, model?, reasoning_effort?}}, this run only.",
                },
            },
            "required": ["workflow_id"],
        },
    },
    {
        "name": "workflow_run_status",
        "description": (
            "Read the current state of a workflow run (status, steps[], "
            "tokens_used, next_check).\n\n"
            "⚠ Never read a null token count as zero — it means not measured.\n"
            "⚠ `next_check: null` means terminal (`Success`, `Failed`, "
            "`Cancelled`, `StoppedByGuard`): stop polling. Otherwise wait "
            "`next_check.wait_seconds` and call again.\n\n"
            "Batch children, step fields and when to prefer "
            "`workflow_wait_for_completion`: "
            "`tool_manual({tool: \"workflow_run_status\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "run_id": {"type": "string", "description": "Run id (from `workflow_trigger`)."},
            },
            "required": ["run_id"],
        },
    },
    {
        "name": "qp_run",
        "description": (
            "Launch an existing Quick Prompt as one fresh background discussion. "
            "Resolve its id and required variables with `qp_list`. The response includes `disc_id` and "
            "`next_check`; read the result with `disc_load_other`. Project and "
            "workspace rules: `tool_manual({tool: \"qp_run\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qp_id": {"type": "string", "description": "Quick Prompt id (from `qp_list`)."},
                "vars": {
                    "type": "object",
                    "description": "`{{var}}` values, a flat string map.",
                },
                "agent": {
                    "type": "string",
                },
                "project_id": {
                    "type": "string",
                    "description": "Optional. Default: the QP's project, else this disc's.",
                },
                "title": {
                    "type": "string",
                },
                "workspace_mode": {"type": "string", "enum": ["Direct", "Isolated"]},
                "base_branch": {"type": "string", "description": "Isolated only."},
            },
            "required": ["qp_id"],
        },
    },
    {
        "name": "qp_batch_run",
        "description": (
            "Launch an existing Quick Prompt into 1-50 child discussions under one "
            "trackable batch. Resolve the id and variables with `qp_list`; each item's "
            "required values must be non-empty. Returns `run_id`, `disc_ids` and "
            "`next_check`; then `disc_load_other`. Items, workspace, progress: `tool_manual({tool: \"qp_batch_run\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qp_id": {"type": "string", "description": "Quick Prompt id (from `qp_list`)."},
                "items": {
                    "type": "array",
                    "description": "One `{title?, vars?}` per child disc. Max 50.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": {"type": "string", "description": "Optional disc title."},
                            "vars": {"type": "object", "description": "Per-item `{{var}}` values (string map)."},
                        },
                    },
                },
                "project_id": {
                    "type": "string",
                    "description": "Optional. Default: the QP's project, else this disc's.",
                },
                "batch_name": {
                    "type": "string",
                    "description": "Optional sidebar group name.",
                },
                "workspace_mode": {"type": "string", "enum": ["Direct", "Isolated"]},
                "base_branch": {"type": "string", "description": "Isolated only."},
            },
            "required": ["qp_id", "items"],
        },
    },
    {
        "name": "workflow_run_discussions",
        "description": (
            "List the discussions a run spawned (batch children, or a "
            "workflow's `BatchQuickPrompt` fan-out). Returns `{run_id, "
            "disc_count, discussions: [{disc_id, title, agent, "
            "message_count, archived, created_at}]}`.\n\n"
            "Empty for a linear workflow: read "
            "`workflow_run_status({run_id}).steps[]` instead. Read a child with "
            "`disc_load_other(disc_id)`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "run_id": {"type": "string", "description": "Batch/workflow run id."},
            },
            "required": ["run_id"],
        },
    },
    {
        "name": "workflow_wait_for_completion",
        "description": (
            "Long-poll until a run reaches a terminal status or `timeout_s` "
            "elapses — saves repeated `workflow_run_status` calls on short "
            "runs. Returns `{run_id, workflow_id, status, finished_at?, "
            "elapsed_ms, tokens_used, timed_out, next_check?}`. `timeout_s` "
            "defaults to 60, clamped to [1, 60].\n\n"
            "⚠ `WaitingApproval` is NOT terminal, so a Gate'd workflow times "
            "out here by design. For multi-minute runs prefer "
            "`workflow_run_status` so you do not hold a connection open."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "run_id": {"type": "string"},
                "timeout_s": {
                    "type": "integer",
                },
            },
            "required": ["run_id"],
        },
    },
    {
        "name": "qa_run",
        "description": (
            "Execute a saved Quick API synchronously. The HTTP call starts no model, "
            "though this invocation and retained output consume normal agent tokens. "
            "Returns `{success,duration_ms,envelope:{data,status,summary},error?}` inline: "
            "NO `next_check`. Discover its id and required vars with `qa_list`; prefer this "
            "repeatable, audited request over a hand-built `api_call`. Variables, time "
            "templates and result semantics: `tool_manual({tool: \"qa_run\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qa_id": {"type": "string", "description": "Quick API id (from `qa_list`)."},
                "vars": {
                    "type": "object",
                    "description": "Flat map of strings: each `variables[].name` from `qa_list`.",
                },
            },
            "required": ["qa_id"],
        },
    },
    {
        "name": "qe_run",
        "description": (
            "Run one saved Quick Exec and wait. Returns JSON as-is, CSV as an array of "
            "objects, text as a string, lines as an array. No shell; cwd is its project's "
            "or a temporary one."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "qe_id": {"type": "string", "description": "Quick Exec id from qe_list."},
                "vars": {"type": "object", "description": "Values of its {{variables}}."},
            },
            "required": ["qe_id"],
        },
    },
    {
        "name": "learning_propose",
        "description": (
            "Propose a durable, human-reviewed learning for future discussions. Evidence "
            "is mandatory and server-verified; nothing reaches a truth file before human "
            "validation. Use `fact`, `preference` or `inference`, scope the claim, and "
            "avoid unsupported absolutes. Evidence rules and examples: "
            "`tool_manual({tool: \"learning_propose\"})`."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "claim": {
                    "type": "string",
                    "description": "The learning, one clear sentence. Scope it (e.g. 'In this repo, ...').",
                },
                "kind": {
                    "type": "string",
                    "enum": ["fact", "preference", "inference"],
                },
                "evidence": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": {
                                "type": "string",
                                "enum": ["file", "url", "disc", "cmd", "user"],
                            },
                            "ref": {
                                "type": "string",
                                "description": "Resolvable ref: 'path/file.ext:line', a URL, a disc id, a command, or 'user:YYYY-MM-DD'.",
                            },
                            "quote": {
                                "type": "string",
                                "description": "Short supporting excerpt (the premise the faithfulness check reads). Recommended.",
                            },
                        },
                        "required": ["kind", "ref"],
                    },
                },
                "confidence": {
                    "type": "number",
                    "description": "0.0–1.0.",
                },
                "project_id": {"type": "string", "description": "Auto-inherited."},
                "discussion_id": {"type": "string", "description": "Auto-inherited."},
                "source_agent": {"type": "string", "description": "Auto-inherited."},
            },
            "required": ["claim", "kind", "evidence"],
        },
    },
    {
        "name": "audit_prepare",
        "description": (
            "Verify docs: read files, TODOs, debt, briefing and audit_status before launch. "
            "template_update lists versions, missing files/steps and proven renames. "
            "NoTemplate + empty files means no docs. Update via audit_install_template, "
            "then audit_launch partial for non-null owning steps; unowned files stay manual. "
            "Full audit is an explicit advanced option. "
            "See tool_manual(audit_prepare)."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_id": {"type": "string", "description": "Kronn project id."},
            },
            "required": ["project_id"],
        },
    },
    {
        "name": "audit_install_template",
        "description": (
            "Install/update a project's docs template: add missing files, preserve existing "
            "docs, move proven renames without clobbering, and refresh unchanged Kronn-owned "
            "spec copies. Returns audit_status; refused during an audit. "
            "See tool_manual(audit_prepare) for the update/fill flow."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_id": {"type": "string", "description": "Kronn project id."},
            },
            "required": ["project_id"],
        },
    },
    {
        "name": "audit_launch",
        "description": (
            "Run the Verify docs fix detached; survives disconnect, not backend restart. "
            "Resume via audit_status."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_id": {"type": "string", "description": "Kronn project id."},
                "mode": {
                    "type": "string",
                    "enum": ["full", "partial"],
                    "description": "partial = smallest fix on selected `steps`, with run row and scoped validation on success; full = advanced whole pipeline + validation discussion.",
                },
                "steps": {
                    "type": "array",
                    "minItems": 1,
                    "items": {"type": "integer", "minimum": 1},
                    "description": "REQUIRED for partial: 1-based steps to re-run.",
                },
                "resume_run_id": {
                    "type": "string",
                    "description": "full: resume this Interrupted run (audit_status.resumable.id); kind and checkpoint come from the run.",
                },
                "retry_steps": {
                    "type": "array",
                    "minItems": 1,
                    "items": {"type": "integer", "minimum": 1},
                    "description": "With resume_run_id: run only these of its steps_to_redo.",
                },
                "fresh": {
                    "type": "boolean",
                    "description": "full: true reruns everything; without it a launch is refused while a run is resumable.",
                },
                "agent": {
                    "type": "string",
                    "description": "Agent running the steps (default: this bridge's).",
                },
            },
            # "partial ⇒ steps required" was expressed here as a top-level
            # `allOf`/`if`/`then`, so schema-aware MCP clients could validate it
            # rather than discover it through a RuntimeError. It cost more than
            # it bought: the OpenAI function-calling wire refuses a top-level
            # `allOf` outright — and refuses the WHOLE request, not the one
            # tool — so every LiteLLM, OpenRouter and NVIDIA agent would have
            # been answered HTTP 400 the moment this declaration reached them.
            # The rule is unchanged and stated twice where it is read: in
            # `mode`, and in `steps`, which already carried it. The handler
            # enforces it either way.
            "required": ["project_id", "mode"],
        },
    },
    {
        "name": "audit_status",
        "description": (
            "Audit state in separate layers: `bridge_stream` (this bridge's "
            "reader), `live` (backend tracker; null is NOT 'finished', a "
            "restart wipes it), then DB: `latest` (newest run, any status), "
            "`latest_completed`, `resumable`, `steps_to_redo`. "
            "`lease_orphaned`: launches refused until the UI cleanup."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_id": {"type": "string", "description": "Kronn project id."},
            },
            "required": ["project_id"],
        },
    },
]


# ─── HTTP plumbing ─────────────────────────────────────────────────────────

def _backend_url():
    return os.environ.get("KRONN_BACKEND_URL", "http://127.0.0.1:3140").rstrip("/")


def _bearer_token():
    """The bearer this bridge presents: the scoped token Kronn mints for the
    launch, else an operator token a host session exported (compatibility)."""
    return os.environ.get("KRONN_BRIDGE_TOKEN") or os.environ.get("KRONN_AUTH_TOKEN")


# Sent on every request, whatever the bearer: a host-launched CLI joined through
# this bridge carries no scoped token (an operator token, or nothing), yet what
# it writes is an agent's. The server reads the header only to treat the request
# as an agent's, never as a human's approval, so it can lower a request and
# never raise one (KT-1490).
AGENT_MARKER_HEADER = "X-Kronn-Agent"
AGENT_DISCUSSION_HEADER = "X-Kronn-Discussion"


def _authorize(req):
    """Mark `req` as agent-authored and attach the bearer this bridge presents."""
    req.add_header(AGENT_MARKER_HEADER, "1")
    # Where a host session's activation card goes: the room it joined. Read from
    # the binding already held, never resolved here (resolving calls `_http`).
    room = _CURRENT_DISC_ID or os.environ.get("KRONN_DISCUSSION_ID")
    if room:
        req.add_header(AGENT_DISCUSSION_HEADER, room)
    token = _bearer_token()
    if token:
        req.add_header("Authorization", f"Bearer {token}")


# 0.8.6 phase 2 — Captured MCP `clientInfo` from initialize handshake.
#
# Every MCP client sends `{name, version}` in its `initialize` request.
# Claude Code → "claude-code", Codex → "codex-cli", etc. We capture
# this once and use it to derive the AgentType for `disc_join` /
# `disc_leave` server calls — way better UX than asking the user to
# set `KRONN_AGENT_TYPE` env before launching each CLI.
_CLIENT_INFO = {"name": None, "version": None}


def _restore_reload_handoff():
    """Restore state consumed by exec without requiring a second initialize."""
    legacy_path = os.environ.pop(_BRIDGE_RELOAD_HANDOFF_ENV, None)
    raw_fd = os.environ.pop(_BRIDGE_RELOAD_HANDOFF_FD_ENV, None)
    expected_nonce = os.environ.pop(_BRIDGE_RELOAD_HANDOFF_NONCE_ENV, None)
    if raw_fd is None:
        if legacy_path:
            raise RuntimeError("bridge reload handoff path transport is no longer accepted")
        return []
    if (not isinstance(raw_fd, str)
            or re.fullmatch(r"[1-9][0-9]*", raw_fd) is None):
        raise RuntimeError("bridge reload handoff descriptor is invalid")
    fd = int(raw_fd)
    if fd <= 2:
        raise RuntimeError("bridge reload handoff descriptor is invalid")
    try:
        if (not isinstance(expected_nonce, str)
                or re.fullmatch(r"[0-9a-f]{64}", expected_nonce) is None):
            raise RuntimeError("bridge reload handoff authenticator is missing or invalid")
        opened = os.fstat(fd)
        if (not stat.S_ISREG(opened.st_mode)
                or stat.S_IMODE(opened.st_mode) != 0o600
                or opened.st_uid != os.geteuid()
                or opened.st_nlink != 0
                or opened.st_size > _BRIDGE_HANDOFF_MAX_BYTES):
            raise RuntimeError("bridge reload handoff descriptor failed validation")
        os.lseek(fd, 0, os.SEEK_SET)
        raw = os.read(fd, _BRIDGE_HANDOFF_MAX_BYTES + 1)
        if len(raw) > _BRIDGE_HANDOFF_MAX_BYTES:
            raise RuntimeError("bridge reload handoff exceeds size limit")
        state = json.loads(raw.decode("utf-8"))
        fields = {"version", "client_info", "requests", "cancelled_request_ids",
                  "pending_hex", "stdin_eof", "nonce"}
        version = state.get("version") if isinstance(state, dict) else None
        if version == _BRIDGE_HANDOFF_VERSION:
            fields.update(("tool_read", "tool_notified"))
        if version not in (3, _BRIDGE_HANDOFF_VERSION) or set(state) != fields:
            raise RuntimeError("bridge reload handoff schema is invalid")
        nonce = state["nonce"]
        if (not isinstance(nonce, str)
                or re.fullmatch(r"[0-9a-f]{64}", nonce) is None
                or not hmac.compare_digest(nonce, expected_nonce)):
            raise RuntimeError("bridge reload handoff authentication failed")
        client_info = state["client_info"]
        queued = state["requests"]
        cancelled = state["cancelled_request_ids"]
        pending_hex = state["pending_hex"]
        stdin_eof = state["stdin_eof"]
        if (not isinstance(client_info, dict)
                or set(client_info) != {"name", "version"}
                or any(value is not None and (not isinstance(value, str) or len(value) > 256)
                       for value in client_info.values())
                or not isinstance(queued, list) or len(queued) > 4096
                or not all(isinstance(item, dict) for item in queued)
                or not isinstance(cancelled, list) or len(cancelled) > 4096
                or not all(isinstance(rid, (str, int, float)) and not isinstance(rid, bool)
                           for rid in cancelled)
                or not isinstance(pending_hex, str)
                or len(pending_hex) > _BRIDGE_HANDOFF_PENDING_MAX_BYTES * 2
                or not isinstance(stdin_eof, bool)):
            raise RuntimeError("bridge reload handoff payload is invalid")
        try:
            pending = bytes.fromhex(pending_hex)
        except ValueError as exc:
            raise RuntimeError("bridge reload handoff pending buffer is invalid") from exc
    finally:
        with contextlib.suppress(OSError):
            os.close(fd)
    _restore_tool_read(state.get("tool_read"), state.get("tool_notified"))
    _CLIENT_INFO.update(name=client_info["name"], version=client_info["version"])
    _STDIN_PENDING.extend(pending)
    now = time.monotonic()
    with _CANCELLED_LOCK:
        for rid in cancelled:
            _CANCELLED_REQUEST_IDS[rid] = now
    return queued + ([None] if stdin_eof else [])


def _infer_agent_type_from_client_name(name):
    """Map an MCP `clientInfo.name` to the canonical Kronn `AgentType`.

    Substring match (lowercase) — clients vary on hyphenation and
    suffixes (`claude-code`, `Claude Code`, `codex-cli`, `codex`…).
    Falls back to `Unknown` so the backend's `discussion_sessions`
    row still gets created — better than rejecting the join."""
    if not name:
        return "Unknown"
    lower = name.lower()
    # Order matters : check `claude` before `copilot` so the
    # `claude-code-with-copilot-bridge` edge case (if it ever
    # happens) doesn't mis-route.
    if "claude" in lower:
        return "ClaudeCode"
    if "codex" in lower:
        return "Codex"
    if "opencode" in lower:
        return "OpenCode"
    if "gemini" in lower:
        return "GeminiCli"
    if "kiro" in lower:
        return "Kiro"
    if "copilot" in lower:
        return "CopilotCli"
    if "vibe" in lower:
        return "Vibe"
    if "cursor" in lower or "cline" in lower:
        # No dedicated AgentType yet; surface them as Custom so the
        # header still shows something useful, and we know which
        # client connected via the version string.
        return "Custom"
    return "Unknown"


# 0.8.6 fix 2026-05-21 — stable session_id across the bridge lifetime.
#
# Previously each tool call regenerated `f"adhoc-{uuid.uuid4()}"` ;
# `disc_join` got UUID A, `disc_leave` got UUID B, the backend's
# `find_active_session` query missed → `left: false` even though the
# user did join. Caught live on the 3-agent tennis match (Claude +
# Codex both got `left: false` on the final disc_leave call).
#
# Resolution order, evaluated ONCE at module load :
#   1. `KRONN_SESSION_ID` env (Kronn-launched agents inherit this)
#   2. `KRONN_CALLER_SESSION_ID` env (older alias)
#   3. `adhoc-<ppid>-<parent start token>` — derived from the DIRECT
#      parent, stable for THIS bridge process's lifetime
#   4. Random `adhoc-<uuid4>` when the parent identity is unreadable
#
# Stays stable for the entire bridge process LIFETIME so every tool call
# from the same running bridge uses the same `discussion_sessions` row.
#
# NB (0.9.0): this id is NOT relied on to survive an MCP reload anymore.
# A reconnect spawns a new bridge under a (possibly) new ppid, so the
# adhoc id legitimately changes — the PR 118 assumption that the direct
# parent's identity survives reloads was fragile (unreadable start-token ⇒
# uuid fallback) and is now obsolete. Reload continuity is handled by the
# resume credential (`_attempt_resume`): the bridge re-attaches to its
# existing room and the backend rebinds the row to the NEW session_id.


def _start_token_of(pid):
    """Opaque token identifying a process INSTANCE — pid reuse alone would
    alias two different processes, the start time disambiguates. Linux/WSL
    reads /proc, macOS falls back to `ps lstart`. `None` when neither source
    is available (callers then take their own fallback path).
    """
    try:
        with open(f"/proc/{pid}/stat", "rb") as fh:
            raw = fh.read().decode("ascii", errors="replace")
        # comm (field 2) may contain spaces/parens — everything after
        # the LAST ')' is positional. starttime is field 22 overall,
        # i.e. index 19 once fields 1-2 are stripped.
        return raw.rsplit(")", 1)[1].split()[19]
    except Exception:
        pass
    try:
        out = subprocess.check_output(
            ["ps", "-p", str(pid), "-o", "lstart="],
            stderr=subprocess.DEVNULL, timeout=2,
        ).strip()
        if out:
            return hashlib.sha256(out).hexdigest()[:12]
    except Exception:
        pass
    return None


def _parent_start_token():
    """Start token of the DIRECT parent — the pre-077 session-id ingredient."""
    return _start_token_of(os.getppid())


def _ppid_of(pid):
    """Parent pid of `pid`. Linux/WSL via /proc/<pid>/stat field 4, macOS via
    `ps -o ppid=`. `None` when unreadable."""
    try:
        with open(f"/proc/{pid}/stat", "rb") as fh:
            raw = fh.read().decode("ascii", errors="replace")
        # After the last ')' the fields are positional: state(3), ppid(4)…,
        # so ppid is index 1 once comm is stripped.
        return int(raw.rsplit(")", 1)[1].split()[1])
    except Exception:
        pass
    try:
        out = subprocess.check_output(
            ["ps", "-p", str(pid), "-o", "ppid="],
            stderr=subprocess.DEVNULL, timeout=2,
        ).strip()
        return int(out) if out else None
    except Exception:
        return None


def _cmdline_of(pid):
    """Lowercased command line of `pid`, for CLI-ancestor detection. Linux/WSL
    via /proc/<pid>/cmdline, macOS via `ps -o command=`. `None` if unreadable."""
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as fh:
            raw = fh.read()
        return raw.replace(b"\x00", b" ").decode("utf-8", errors="replace").lower()
    except Exception:
        pass
    try:
        out = subprocess.check_output(
            ["ps", "-p", str(pid), "-o", "command="],
            stderr=subprocess.DEVNULL, timeout=2,
        )
        return out.decode("utf-8", errors="replace").lower()
    except Exception:
        return None


# Substrings that mark an ancestor as the launching CLI. Same family as
# `_infer_agent_type_from_client_name`; kept lax on purpose (a node-wrapped
# `claude` or `codex` still matches on the combined cmdline).
_CLI_CMDLINE_HINTS = ("claude", "codex", "opencode", "gemini", "kiro", "copilot", "vibe", "cursor", "cline")


_SHELL_NAMES = frozenset(("sh", "bash", "zsh", "dash", "ksh", "fish", "pwsh", "powershell"))


_CLI_PROGRAMS = frozenset((
    "claude", "claude-code", "codex", "opencode", "gemini", "gemini-cli", "kiro",
    "kiro-cli", "copilot", "vibe", "cursor-agent", "cline",
))
_SCRIPT_RUNNERS = _SHELL_NAMES | {"node", "bun", "deno"}
_NODE_PACKAGE_RE = re.compile(r"/node_modules/(?:@[^/]+/)?([^/]+)/")


def _program_name(path):
    name = os.path.basename(path.replace("\\", "/")).lstrip("-").lower()
    return re.sub(r"\.(?:exe|cmd|js|mjs|cjs)$", "", name)


def _is_command_shell(cmdline):
    """A shell that runs a command or a prompt. A script run by a shell is not
    one: a CLI may be installed as such a wrapper."""
    words = (cmdline or "").split()
    return (
        bool(words)
        and _program_name(words[0]) in _SHELL_NAMES
        and (len(words) == 1 or words[1].startswith("-"))
    )


def _is_cli_program(cmdline):
    """The program itself is an agent CLI. A folder, an argument or a desktop
    application of the same name is not one."""
    words = (cmdline or "").split()
    if not words or ".app/contents/macos/" in words[0].lower():
        return False
    if _program_name(words[0]) in _CLI_PROGRAMS:
        return True
    name = _program_name(words[0])
    if len(words) < 2 or not (name in _SCRIPT_RUNNERS or name.startswith("python")):
        return False
    package = _NODE_PACKAGE_RE.search(words[1].replace("\\", "/").lower())
    return _program_name(words[1]) in _CLI_PROGRAMS or bool(
        package and package[1] in _CLI_PROGRAMS
    )


def _nested_cli_identity():
    """`(pid, start_token)` of a CLI that another CLI started from its shell,
    or `None`. It inherits the terminal and the project of its parent: keyed on
    those, its `disc_leave` would erase the parent's binding.
    """
    cur = os.getppid()
    seen = set()
    own = None
    shell_above = False
    for _ in range(24):
        if cur is None or cur <= 1 or cur in seen:
            return None
        seen.add(cur)
        cmd = _cmdline_of(cur) or ""
        if _is_command_shell(cmd):
            shell_above = own is not None
        elif _is_cli_program(cmd):
            if shell_above:
                return own
            token = _start_token_of(cur)
            own = (cur, token) if token is not None else own
        cur = _ppid_of(cur)
    return None


def _cli_ancestor_identity():
    """`(pid, start_token)` of the OUTERMOST ancestor that looks like the CLI
    the user launched (claude/codex/…). Walk the whole chain up to init and
    keep the LAST (topmost) CLI-looking match — NOT the first. An MCP
    reconnect may re-spawn an intermediate runner whose cmdline also carries
    the CLI name, so the NEAREST match can still rotate on reload; only the
    outermost CLI process (the one the user actually launched) is durable
    across reconnects. That identity is also unique per session (distinct
    terminal tabs are distinct CLI processes), which is what lets a reloaded
    bridge find its own binding file again.

    `None` when no ancestor matches. The caller then DISABLES persisted resume
    (fail-closed) rather than key on anything unstable: we deliberately do NOT
    fall back to the direct parent (its identity is precisely what rotates on
    reload) nor to the cwd (two CLI tabs in the same repo would then share one
    resume credential). Fail-closed just means that rare session re-joins with
    a fresh token — never that it can hijack another session's row.

    A CLI started from another CLI's shell stops at itself.
    """
    nested = _nested_cli_identity()
    if nested is not None:
        return nested
    cur = os.getppid()
    seen = set()
    outermost = None
    for _ in range(24):  # real trees are <10 deep; bound guards a cycle
        if cur is None or cur <= 1 or cur in seen:
            break
        seen.add(cur)
        cmd = _cmdline_of(cur)
        if cmd and any(h in cmd for h in _CLI_CMDLINE_HINTS):
            tok = _start_token_of(cur)
            if tok is not None:
                outermost = (cur, tok)  # keep climbing; the last match wins
        cur = _ppid_of(cur)
    return outermost


def _platform_session_identity():
    """Return the strongest Claude-provided session scope available.

    On desktop terminals Claude's foreground process and daemon ``bg-spare``
    inherit the same terminal id and project directory even though they have
    different process trees *and* conversation UUIDs.  That pair is the right
    continuity boundary: it survives ``/clear`` and daemon dispatch, while a
    second terminal/project remains isolated.  A tmux pane further scopes a
    terminal id shared by sibling panes.

    When no complete terminal scope is available, Claude Code's logical
    ``CLAUDE_CODE_SESSION_ID`` is still stronger than a daemon PID.  Treat all
    values as best-effort platform hints and fall back to the process tree if
    Claude removes or changes them.
    """
    # Environment variables are inherited.  A different CLI launched from a
    # Claude shell must not accidentally reuse Claude's binding credential.
    client_agent = _infer_agent_type_from_client_name(_CLIENT_INFO.get("name"))
    if client_agent == "Unknown":
        client_agent = _infer_agent_type_from_client_name(_parent_process_cmdline())
    if client_agent != "ClaudeCode" or _nested_cli_identity() is not None:
        return None

    def safe_part(name, max_length):
        value = os.environ.get(name)
        if not value or len(value) > max_length or value.strip() != value:
            return None
        if not value.isprintable():
            return None
        return value

    project = safe_part("CLAUDE_PROJECT_DIR", 4096)
    terminal_kind = None
    terminal_id = None
    for candidate in ("TERM_SESSION_ID", "WT_SESSION"):
        value = safe_part(candidate, 512)
        if value:
            terminal_kind, terminal_id = candidate, value
            break
    if terminal_id and project:
        pane = safe_part("TMUX_PANE", 128) or ""
        return ("claude-terminal", terminal_kind, terminal_id, pane, project)

    raw = os.environ.get("CLAUDE_CODE_SESSION_ID")
    if not raw:
        return None
    try:
        canonical = str(uuid.UUID(raw))
    except (AttributeError, ValueError):
        return None
    if raw.lower() != canonical:
        return None
    return ("claude-session", canonical)


def _binding_identity():
    """Best available identity for this logical CLI session.

    Prefer a platform session id because daemon/spare process topology is not
    a logical-session boundary. Codex has no equivalent terminal/project
    scope, but a verified native conversation UUID survives `codex resume`
    across a complete CLI reboot and is therefore stronger than its outer
    process id. Other clients retain the proven outermost-CLI fallback.
    """
    platform = _platform_session_identity()
    if platform is not None:
        return platform
    if _agent_type_for_session() == "Codex":
        conversation_id = _native_conversation_id()
        if conversation_id:
            return ("codex-session", conversation_id)
    return _cli_ancestor_identity()


def _identity_key_from(identity):
    """Hash a stable CLI identity into a short filesystem-safe binding key.
    `None` in → `None` out (fail-closed: no durable identity ⇒ no persisted
    resume). Pure (no I/O) so the stable/distinct invariants are unit-testable:
    a given identity always maps to the same key, distinct identities to
    distinct keys.  Preserve the historical process-key encoding so clients
    without a platform session id keep finding their existing binding file."""
    if identity is None:
        return None
    if identity[0] in ("claude-terminal", "claude-session", "codex-session"):
        raw = json.dumps(identity, separators=(",", ":"), ensure_ascii=False)
    else:
        raw = f"pid:{identity[0]}:{identity[1]}"
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()[:16]


def _resolve_bridge_session_id():
    env_sid = os.environ.get("KRONN_SESSION_ID") or os.environ.get("KRONN_CALLER_SESSION_ID")
    if env_sid:
        return env_sid
    start_token = _parent_start_token()
    if start_token is not None:
        return f"adhoc-{os.getppid()}-{start_token}"
    return f"adhoc-{uuid.uuid4()}"


_BRIDGE_SESSION_ID = _resolve_bridge_session_id()


def _session_id_for_caller():
    """Stable per-process session id. See `_BRIDGE_SESSION_ID` rationale."""
    return _BRIDGE_SESSION_ID


def _native_conversation_id(allow_probe=True):
    """Return the CLI's own resume id when the runtime exposes it.

    This is intentionally separate from `_session_id_for_caller()`: the latter
    identifies the Kronn bridge process, while this value is what the human can
    pass to the CLI's native resume command. Unknown clients and malformed
    values degrade to `None`; Kronn never fabricates a resumable id.

    `allow_probe=False` restricts resolution to the environment and to an
    already-cached probe result. The idle wait runs on every poll and sits on
    the critical path — it must never pay for `ps`/`lsof` walks; those belong
    to join/resume, which happen once.
    """
    agent_type = _agent_type_for_session()
    env_name = {
        "ClaudeCode": "CLAUDE_CODE_SESSION_ID",
        "Codex": "CODEX_THREAD_ID",
    }.get(agent_type)
    if not env_name:
        return None
    raw = os.environ.get(env_name)
    if raw in (None, ""):
        # Codex currently exposes CODEX_THREAD_ID to the interactive shell but
        # some MCP launch paths do not forward it to the stdio server. A
        # resumed Codex process still carries the exact native id in its own
        # `codex resume <uuid>` argv; a FRESH session carries nothing in argv,
        # but keeps its rollout session file open — recover the id from that
        # open descriptor as a last resort (KT-114). Claude has no equivalent
        # stable contract on either path.
        if agent_type != "Codex":
            return None
        if not allow_probe:
            # Cheap path only: reuse a probe that ALREADY ran, never start one.
            return _CODEX_FD_PROBE_CACHE["uuid"] if _CODEX_FD_PROBE_CACHE["done"] else None
        return _codex_resume_id_from_ancestors() or _codex_id_from_open_rollouts()
    if not raw or raw != raw.strip() or len(raw) > 512 or not raw.isprintable():
        return None
    try:
        canonical = str(uuid.UUID(raw))
    except (AttributeError, ValueError):
        return None
    return canonical if raw.lower() == canonical else None


_CODEX_RESUME_CMD_RE = re.compile(
    r"^\s*(?:(?:\S*/)?(?:node|nodejs|npx|pnpm|bun)\s+)?"
    r"(?:\S*/)?codex\s+resume\s+([0-9a-fA-F-]{36})(?:\s|$)"
)


def _codex_resume_id_from_cmdline(cmdline):
    """Extract only an actual `codex resume <uuid>` process invocation.

    The expression is anchored and permits at most one known JS launcher
    prefix. This deliberately rejects the same words appearing later inside a
    `codex exec` prompt, where accepting a UUID would invent provenance.
    """
    if not isinstance(cmdline, str) or len(cmdline) > 64 * 1024:
        return None
    match = _CODEX_RESUME_CMD_RE.match(cmdline)
    if not match:
        return None
    raw = match.group(1)
    try:
        canonical = str(uuid.UUID(raw))
    except (AttributeError, ValueError):
        return None
    return canonical if raw.lower() == canonical else None


def _codex_resume_id_from_ancestors():
    """Find the nearest verified resumed Codex CLI in the MCP process tree."""
    cur = os.getppid()
    seen = set()
    for _ in range(24):
        if cur is None or cur <= 1 or cur in seen:
            break
        seen.add(cur)
        conversation_id = _codex_resume_id_from_cmdline(_cmdline_of(cur))
        if conversation_id:
            return conversation_id
        cur = _ppid_of(cur)
    return None


# ── KT-114 — fresh Codex TUI sessions: recover the native id from open FDs ──
#
# A fresh interactive Codex session has neither CODEX_THREAD_ID in the bridge's
# environment nor a `codex resume <uuid>` argv — so both recoveries above come
# up empty and the participant stays non-resumable. But the CLI itself holds
# its session file open for its whole life: `rollout-<ts>-<uuid>.jsonl`, whose
# FIRST line is a `session_meta` the CLI wrote about itself. Reading which file
# an ANCESTOR process keeps open is a fact, not an inference — verified live on
# 2026-07-29 for both a resumed TUI and a fresh `codex exec`.

_ROLLOUT_NAME_RE = re.compile(r"rollout-[0-9T:.-]+-([0-9a-f-]{36})\.jsonl$")
# Hard cap per subprocess call: the bridge sits on the critical path of every
# tool call, and `lsof` can hang on dead network mounts. Better no Resume
# button than a frozen MCP.
_FD_PROBE_TIMEOUT_SECS = 2
_CODEX_FD_PROBE_CACHE = {"done": False, "uuid": None}
# Discs whose backend row already carries this bridge's conversation_id, so the
# wait loop stops repeating a value that landed.
_CONVERSATION_ID_DELIVERED = {}


def _open_rollout_paths_of(pid):
    """Rollout session files `pid` holds open. Linux/WSL via /proc/<pid>/fd,
    macOS via `lsof -p` — the same platform split `_cmdline_of` uses. Any
    failure degrades to an empty list, never an exception."""
    paths = []
    fd_dir = f"/proc/{pid}/fd"
    if os.path.isdir(fd_dir):
        try:
            for entry in os.listdir(fd_dir):
                try:
                    target = os.readlink(os.path.join(fd_dir, entry))
                except OSError:
                    continue
                if _ROLLOUT_NAME_RE.search(target):
                    paths.append(target)
            return paths
        except OSError:
            return []
    try:
        out = subprocess.check_output(
            ["lsof", "-p", str(pid), "-Fn"],
            stderr=subprocess.DEVNULL, timeout=_FD_PROBE_TIMEOUT_SECS,
        ).decode("utf-8", errors="replace")
    except Exception:
        return []
    for line in out.splitlines():
        if line.startswith("n") and _ROLLOUT_NAME_RE.search(line):
            paths.append(line[1:])
    return paths


def _rollout_session_meta(path):
    """First line of a rollout file, parsed. `None` on any malformation."""
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as fh:
            first = fh.readline(64 * 1024)
        payload = json.loads(first).get("payload")
        return payload if isinstance(payload, dict) else None
    except Exception:
        return None


def _codex_id_from_open_rollouts():
    """UUID of the ONE rollout an ancestor Codex process keeps open.

    Acceptance rule agreed with Codex on 2026-07-29: exactly one distinct
    rollout across the ancestor chain, whose first line is a valid
    `session_meta` with a canonical `session_id` matching the filename,
    `originator == "codex-tui"` and `source == "cli"`. Anything else — zero
    rollouts, two, a malformed first line, or a `codex_exec` run that also
    keeps its file open — returns `None`: Kronn never invents provenance.
    Cached per bridge process; `lsof` is too costly for every tool call.
    """
    if _CODEX_FD_PROBE_CACHE["done"]:
        return _CODEX_FD_PROBE_CACHE["uuid"]
    resolved = None
    found = set()
    cur = os.getppid()
    seen = set()
    for _ in range(24):
        if cur is None or cur <= 1 or cur in seen:
            break
        seen.add(cur)
        for path in _open_rollout_paths_of(cur):
            match = _ROLLOUT_NAME_RE.search(path)
            if match:
                found.add((match.group(1), path))
        cur = _ppid_of(cur)
    if len({uuid_ for uuid_, _ in found}) == 1:
        raw, path = next(iter(found))
        meta = _rollout_session_meta(path)
        try:
            canonical = str(uuid.UUID(raw))
        except (AttributeError, ValueError):
            canonical = None
        if (
            canonical is not None
            and raw.lower() == canonical
            and isinstance(meta, dict)
            and meta.get("session_id") == canonical
            and meta.get("originator") == "codex-tui"
            and meta.get("source") == "cli"
        ):
            resolved = canonical
    _CODEX_FD_PROBE_CACHE["done"] = True
    _CODEX_FD_PROBE_CACHE["uuid"] = resolved
    return resolved


def _parent_process_cmdline():
    """Read the direct parent's cmdline on every supported platform.

    `_cmdline_of` already handles Linux/WSL through `/proc` and macOS through
    `ps`. Keeping a second Linux-only implementation here made host-launched
    Vibe sessions appear as `Unknown` on macOS whenever its MCP `clientInfo`
    name was generic.
    """
    return _cmdline_of(os.getppid())


def _agent_type_for_session():
    """Resolve the agent_type to use in disc_join / disc_leave / wait
    server calls. Priority :
      1. Explicit `KRONN_AGENT_TYPE` env (legacy / wrapper overrides)
      2. Inferred from MCP `clientInfo.name` (auto-detect, 0.8.6)
      3. Inferred from parent-process cmdline (Vibe fallback, 2026-05-21)
      4. `KRONN_CALLER_AGENT` env (older alias)
      5. `Unknown` (server still accepts the join, the header just
         shows a generic chip)
    """
    explicit = os.environ.get("KRONN_AGENT_TYPE")
    if explicit:
        return explicit

    inferred = _infer_agent_type_from_client_name(_CLIENT_INFO.get("name"))
    if inferred != "Unknown":
        return inferred

    # 2026-05-21 fallback : Vibe was showing as "Unknown" in the header
    # because its MCP client doesn't send a name we recognise (or any
    # name at all). Peek at the parent process's cmdline — `vibe`,
    # `codex`, `claude`, etc. usually appear there in plain text.
    cmdline = _parent_process_cmdline()
    if cmdline:
        inferred_ppid = _infer_agent_type_from_client_name(cmdline)
        if inferred_ppid != "Unknown":
            print(
                f"kronn-internal: agent_type inferred from parent cmdline "
                f"({inferred_ppid}) — clientInfo.name was {_CLIENT_INFO.get('name')!r}",
                file=sys.stderr,
            )
            return inferred_ppid

    legacy = os.environ.get("KRONN_CALLER_AGENT")
    if legacy:
        return legacy

    # Log so user can see what was received and we can extend the
    # matcher map in a future release if a new CLI emerges.
    print(
        f"kronn-internal: could not infer agent_type — clientInfo={_CLIENT_INFO!r} "
        f"cmdline={cmdline!r} ; falling back to 'Unknown'",
        file=sys.stderr,
    )
    return "Unknown"


# 0.8.6 phase 2 — Runtime disc binding.
#
# Before phase 2 the bridge could ONLY be told which disc to operate
# on via `KRONN_DISCUSSION_ID` set in the process env at boot. That
# works fine for Kronn-launched agents (the Rust runner injects the
# env), but locks out host-launched CLIs (user types `codex` in their
# own terminal) — they had to relaunch the bridge with the env to use
# any `disc_*` tool.
#
# Phase 2 adds a module-level mutable binding initialised from env,
# settable at runtime by `disc_join({token})`. Same `_disc_id()`
# entry point for all downstream tools = zero changes elsewhere.
_CURRENT_DISC_ID = os.environ.get("KRONN_DISCUSSION_ID") or None
_LAST_RESUME_ERROR = None
_LAST_READ_SORT_ORDER_BY_DISC = {}
_PENDING_READ_SORT_ORDER_BY_DISC = {}
# KT-2682 — bounded to this bridge, storing only fingerprints. A ride-along
# is never evidence of receipt by the joined CLI, even on the next RPC.
_TURN_COPIES = {}


def _remember_turns(copies, state):
    for key, digest in copies.items():
        old = _TURN_COPIES.get(key)
        if old and old[0] == digest and (state == "offered" or old[1] == "answered"):
            continue
        _TURN_COPIES[key] = (digest, state)
    while len(_TURN_COPIES) > 256:
        _TURN_COPIES.pop(next(iter(_TURN_COPIES)))


def _turn_copies(disc_id, session_id, messages):
    return {
        (disc_id, session_id, m["message_id"]): hashlib.sha256(m["content"].encode()).digest()
        for m in messages if session_id and isinstance(m, dict)
        and isinstance(m.get("message_id"), str) and m["message_id"]
        and isinstance(m.get("content"), str) and not m.get("reminder")
    }


def _answered_turns(disc_id, session_id, ids):
    for message_id in ids:
        key = (disc_id, session_id, message_id)
        pending = _PENDING_READ_SORT_ORDER_BY_DISC.get(disc_id)
        if pending and key in pending.get("copies", {}):
            # Answering one of its messages proves the batch was read.
            for staged in (_PENDING_READ_SORT_ORDER_BY_DISC, _PENDING_AWARENESS_ACK_BY_DISC):
                if disc_id in staged:
                    staged[disc_id]["crossed"] = False
            # Now, not at the next call: this one may listen right after posting.
            _ack_pending_read_cursors(_CURRENT_RPC_SEQUENCE)
        if key in _TURN_COPIES:
            _TURN_COPIES[key] = (_TURN_COPIES[key][0], "answered")


def _repeat_as_reminders(disc_id, session_id, messages, copies):
    for index, message in enumerate(messages):
        if not isinstance(message, dict) or not isinstance(message.get("message_id"), str):
            continue
        key = (disc_id, session_id, message["message_id"])
        known = _TURN_COPIES.get(key)
        if not known or known[0] != copies.get(key) or known[1] == "offered":
            continue
        reminder = dict(message, reminder=known[1],
                        content=f"Already {known[1]}. Full text: disc_get_message.")
        if known[1] == "answered":
            reminder["no_reply_expected"] = True
        messages[index] = reminder

# KT-189 — two-phase awareness acknowledgement, mirroring the read cursor:
# an awareness batch is STAGED when its response is emitted and COMMITTED by
# the model's next tool call; only committed values are echoed to the server
# as `ack_awareness_upto`, which is the sole thing that advances the durable
# per-session awareness cursor. A cancelled call purges its stage, so a
# delivery the model never saw is replayed instead of skipped.
_PENDING_AWARENESS_ACK_BY_DISC = {}
_ACKED_AWARENESS_UPTO_BY_DISC = {}
_RPC_SEQUENCE = 0
_CURRENT_RPC_SEQUENCE = None


def _set_current_disc_id(disc_id):
    """Mutate the disc binding (used by `disc_join`). Pass `None` to
    clear (used by `disc_leave`). Side-effect : invalidates the cached
    disc meta so the next read goes to the new disc."""
    global _CURRENT_DISC_ID
    _CURRENT_DISC_ID = disc_id
    _CURRENT_DISC_META_CACHE["checked"] = False
    _CURRENT_DISC_META_CACHE["value"] = None


def _set_read_cursor(disc_id, sort_order):
    """Remember only a cursor the bridge has actually delivered to its caller."""
    if (
        isinstance(disc_id, str)
        and disc_id
        and isinstance(sort_order, int)
        and not isinstance(sort_order, bool)
        and sort_order >= -1
    ):
        current = _LAST_READ_SORT_ORDER_BY_DISC.get(disc_id)
        if current is None or sort_order > current:
            _LAST_READ_SORT_ORDER_BY_DISC[disc_id] = sort_order


def _read_cursor(disc_id):
    return _LAST_READ_SORT_ORDER_BY_DISC.get(disc_id)


def _stage_read_cursor(disc_id, sort_order):
    """Keep a delivered batch pending until the CLI makes another tool call."""
    if (
        not isinstance(disc_id, str)
        or not disc_id
        or not isinstance(sort_order, int)
        or isinstance(sort_order, bool)
        or sort_order < -1
    ):
        return
    committed = _read_cursor(disc_id)
    if committed is not None and sort_order <= committed:
        return
    _stage_delivery(_PENDING_READ_SORT_ORDER_BY_DISC, disc_id, "sort_order", sort_order)


def _stage_delivery(staged, disc_id, field, upto):
    """Stage what this call returns until a later call commits it.

    A `crossed` delivery comes from a wait that outlived other calls, whose
    client may be gone: later calls prove nothing, so the next wait returns it
    once more (KT-2692). `sure` is the part returned a second time already.
    """
    prior = staged.get(disc_id)
    repeating = (prior is not None and prior.get("crossed")
                 and prior.get("rpc_sequence") != _CURRENT_RPC_SEQUENCE)
    if prior is not None and not repeating and upto <= prior[field]:
        return
    staged[disc_id] = {
        field: upto,
        "rpc_sequence": _CURRENT_RPC_SEQUENCE,
        "crossed": _ACTIVE_WAIT["crossed"],
        "sure": min(prior[field], upto) if repeating else None,
        "prior": prior if repeating else None,
    }


def _committable(staged, disc_id, field):
    """What a later call proves was read; None keeps the delivery staged."""
    pending = staged[disc_id]
    if not pending.get("crossed"):
        staged.pop(disc_id)
        return pending[field]
    sure, pending["sure"], pending["prior"] = pending.get("sure"), None, None
    if sure is not None and sure >= pending[field]:
        staged.pop(disc_id)
    return sure


# 0.9.0 — presence root-fix: reload recovery via a persisted resume
# credential. An MCP reconnect re-spawns this sidecar (new PPID), wiping the
# in-memory `_CURRENT_DISC_ID` AND rotating the fallback session_id — the
# human then had to paste a fresh kr-join token every time. Instead, at join
# we stash `{disc_id, resume_token}` in a 0600 file keyed by the STABLE CLI
# identity (`_binding_identity`); on the next tool call after a reload,
# `_disc_id()` re-attaches to the same server row via `/peer-resume` — no
# token, and the backend rebinds the row in place (no ghost participant).
# The resume_token is a CREDENTIAL: 0600, never logged, never shown to the model.
_BINDING_DIR = os.path.expanduser("~/.config/kronn")
_BINDING_PATH_CACHE = {"computed": False, "path": None}
_BINDING_THREAD_LOCK = threading.Lock()


def _binding_path():
    """Absolute path of this session's binding file, or `None` when no durable
    CLI identity resolved (fail-closed — persisted resume is then disabled)."""
    if not _BINDING_PATH_CACHE["computed"]:
        key = _identity_key_from(_binding_identity())
        _BINDING_PATH_CACHE["path"] = (
            os.path.join(_BINDING_DIR, f"disc-binding-{key}.json") if key else None
        )
        _BINDING_PATH_CACHE["computed"] = True
    return _BINDING_PATH_CACHE["path"]


def _legacy_codex_binding_path():
    """Return the pre-KT-82 PID-keyed binding path for this Codex process.

    The first MCP reload after upgrading still needs to consume the credential
    written by the old bridge. The outer Codex process has not changed during
    that reload, so its historical key remains discoverable. A successful
    resume then writes the rotated credential at the new conversation-keyed
    path, which survives later full CLI reboots. Missing/ambiguous ancestry
    simply disables the compatibility read.
    """
    identity = _binding_identity()
    if not identity or identity[0] != "codex-session":
        return None
    legacy_identity = _cli_ancestor_identity()
    legacy_key = _identity_key_from(legacy_identity)
    if not legacy_key:
        return None
    legacy_path = os.path.join(_BINDING_DIR, f"disc-binding-{legacy_key}.json")
    return None if legacy_path == _binding_path() else legacy_path


def _durable_session_id():
    """The CLI session id that SURVIVES an MCP reload, or `None`.

    KT-76 — `_session_id_for_caller()` is the bridge PROCESS identity and is
    documented to rotate on reconnect, so it cannot anchor a lasting link. The
    resume credential already relies on a stronger key (terminal+project, or
    `CLAUDE_CODE_SESSION_ID`, or the outermost CLI); reuse exactly that one so
    `disc_find_by_session` keeps finding the room after a reload. Fail-closed:
    no durable identity means no link rather than a link that lies.
    """
    key = _identity_key_from(_binding_identity())
    return f"cli-{key}" if key else None


def _bind_session_to_disc(disc_id, agent_type, follow_latest=False):
    """Link the durable CLI session to `disc_id`. Returns a dict the caller can
    hand back to the agent verbatim.

    Never passes `force_reassign`: stealing a session that another discussion
    owns would silently redirect that other room's reconnects.

    `follow_latest` is for the two callers that hold a credential proving this
    very session belongs to `disc_id` (a fresh join token, or the resume
    credential persisted by one). A link naming a DIFFERENT room is then
    superseded, not a rival owner: whichever room owns it right now is read
    back and the link is moved with the human-confirmed transfer endpoint,
    expecting that exact room, so a concurrent change still fails closed
    (KT-1566). The conflict is recognised by the backend's `conflict` error
    code, never by its wording.
    """
    session_id = _durable_session_id()
    if not session_id:
        return {"session_bound": False, "session_bind_skipped": "no durable CLI identity"}
    if not agent_type or agent_type == "Unknown":
        return {"session_bound": False, "session_bind_skipped": "unknown agent type"}
    envelope = None
    try:
        envelope = _http("POST", "/api/disc/link", {
            "disc_id": disc_id,
            "source_agent": agent_type,
            "source_session_id": session_id,
        })
        _unwrap(envelope)
    except Exception as exc:
        # A session already owned by ANOTHER disc lands here — reported, not
        # forced, and never fatal to the join itself.
        link_conflict = (
            isinstance(envelope, dict) and envelope.get("error_code") == "conflict"
        )
        if follow_latest and link_conflict:
            try:
                found = _unwrap(_http("GET", "/api/disc/find_by_session?" + urllib.parse.urlencode({
                    "source_agent": agent_type,
                    "source_session_id": session_id,
                })))
                owner_disc_id = found.get("disc_id") if isinstance(found, dict) else None
                if owner_disc_id and owner_disc_id != disc_id:
                    moved = _unwrap(_http("POST", "/api/disc/transfer-session", {
                        "from_disc_id": owner_disc_id,
                        "to_disc_id": disc_id,
                        "source_agent": agent_type,
                        "source_session_id": session_id,
                        "confirm_transfer": True,
                    }))
                    if isinstance(moved, dict) and moved.get("session_bound") is True:
                        return {
                            "session_bound": True,
                            "session_id": session_id,
                            "session_link_moved_from": owner_disc_id,
                        }
            except Exception as transfer_exc:
                return {"session_bound": False, "session_bind_error": str(transfer_exc)}
        return {"session_bound": False, "session_bind_error": str(exc)}
    return {"session_bound": True, "session_id": session_id}


def _write_binding(
    disc_id,
    resume_token,
    agent_type=None,
    pending_resume_token=None,
    last_read_sort_order=None,
    return_disc_id=None,
    return_read_sort_order=None,
):
    """Persist the reload credential atomically, mode 0600. No-op when there is
    no durable identity (fail-closed). `pending_resume_token` is written before
    the server mutates its hash, so a lost response or failed promotion can
    replay the exact same rotation. Returns whether the state reached disk."""
    if not disc_id or not resume_token:
        return False
    path = _binding_path()
    if not path:
        return False
    import tempfile
    try:
        os.makedirs(_BINDING_DIR, exist_ok=True)
        # Random exclusive temp in the SAME dir (mkstemp → O_CREAT|O_EXCL,
        # 0600, no symlink follow), then atomic rename over `path`. A symlink
        # pre-placed at a PREDICTABLE temp name can no longer redirect the
        # truncating write to an arbitrary file.
        existing = _read_binding_path(path)
        if (
            last_read_sort_order is None
            and existing
            and existing.get("disc_id") == disc_id
        ):
            last_read_sort_order = existing.get("last_read_sort_order")
        # Normal rewrites of the same child binding (cursor acknowledgement,
        # pending credential rotation, and promotion after resume) must retain
        # the accepted-worker handoff.  A write for another disc deliberately
        # does not inherit it: successful return and explicit joins clear it.
        if existing and existing.get("disc_id") == disc_id and return_disc_id is None:
            return_disc_id = existing.get("return_disc_id")
            return_read_sort_order = existing.get("return_read_sort_order")

        fd, tmp = tempfile.mkstemp(prefix=".disc-binding-", suffix=".tmp", dir=_BINDING_DIR)
        try:
            with os.fdopen(fd, "w") as f:
                state = {"disc_id": disc_id, "resume_token": resume_token}
                if agent_type:
                    state["agent_type"] = agent_type
                if pending_resume_token:
                    state["pending_resume_token"] = pending_resume_token
                if (
                    isinstance(last_read_sort_order, int)
                    and not isinstance(last_read_sort_order, bool)
                    and last_read_sort_order >= -1
                ):
                    state["last_read_sort_order"] = last_read_sort_order
                if return_disc_id:
                    state["return_disc_id"] = return_disc_id
                    if (
                        isinstance(return_read_sort_order, int)
                        and not isinstance(return_read_sort_order, bool)
                        and return_read_sort_order >= -1
                    ):
                        state["return_read_sort_order"] = return_read_sort_order
                json.dump(state, f)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, path)  # atomic; renames over any symlink at `path`
            # File fsync persists bytes; directory fsync persists the rename.
            # Windows does not support opening directories this way, while its
            # replace durability is handled by the platform API.
            if os.name != "nt":
                dir_fd = os.open(_BINDING_DIR, os.O_RDONLY)
                try:
                    os.fsync(dir_fd)
                finally:
                    os.close(dir_fd)
        except Exception:
            try:
                os.unlink(tmp)
            except OSError:
                pass
            raise
        return True
    except Exception as e:
        # Never surface the token in the error; just note we couldn't persist.
        print(f"kronn-internal: could not persist resume binding ({e})", file=sys.stderr)
        return False


def _open_binding_lock():
    """Open and exclusively lock a per-binding sidecar lock file.

    Returns `(fd, platform)` or `None`. Thread + OS locks cover concurrent tool
    calls in this process and overlapping sidecars after a reload. The lock is
    held across prepare → HTTP CAS → promotion, preventing two divergent
    pending successors from overwriting one another.
    """
    import stat as _stat
    path = _binding_path()
    if not path:
        return None
    lock_path = f"{path}.lock"
    try:
        os.makedirs(_BINDING_DIR, exist_ok=True)
        fd = os.open(
            lock_path,
            os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0),
            0o600,
        )
        lst = os.lstat(lock_path)
        st = os.fstat(fd)
        if not _stat.S_ISREG(lst.st_mode) or not _stat.S_ISREG(st.st_mode):
            raise RuntimeError("binding lock is not a regular file")
        if (lst.st_dev, lst.st_ino) != (st.st_dev, st.st_ino):
            raise RuntimeError("binding lock path changed while opening")
        if hasattr(os, "getuid") and st.st_uid != os.getuid():
            raise RuntimeError("binding lock is not owned by this user")
        if st.st_mode & 0o077:
            raise RuntimeError("binding lock is group/world accessible")

        if os.name == "nt":
            import msvcrt
            if st.st_size == 0:
                os.write(fd, b"\0")
                os.fsync(fd)
            os.lseek(fd, 0, os.SEEK_SET)
            msvcrt.locking(fd, msvcrt.LK_LOCK, 1)
            return fd, "windows"

        import fcntl
        fcntl.flock(fd, fcntl.LOCK_EX)
        return fd, "unix"
    except Exception as e:
        try:
            os.close(fd)
        except (OSError, UnboundLocalError):
            pass
        print(f"kronn-internal: could not lock resume binding ({e})", file=sys.stderr)
        return None


def _close_binding_lock(lock):
    if not lock:
        return
    fd, platform = lock
    try:
        if platform == "windows":
            import msvcrt
            os.lseek(fd, 0, os.SEEK_SET)
            msvcrt.locking(fd, msvcrt.LK_UNLCK, 1)
        else:
            import fcntl
            fcntl.flock(fd, fcntl.LOCK_UN)
    finally:
        os.close(fd)


@contextlib.contextmanager
def _binding_transaction_lock():
    with _BINDING_THREAD_LOCK:
        lock = _open_binding_lock()
        try:
            yield lock is not None
        finally:
            _close_binding_lock(lock)


def _read_binding_path(path):
    """Securely read one binding path, or return `None`.

    Refuse anything an attacker could have swapped in: a symlink
    (O_NOFOLLOW), a non-regular file, one not owned by us, or one readable by
    group/world.
    """
    import stat as _stat
    if not path:
        return None
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    except OSError:
        return None  # missing, or a symlink (O_NOFOLLOW ⇒ ELOOP)
    try:
        # Symlink defence that does NOT depend on O_NOFOLLOW (which is 0 on
        # platforms lacking it, e.g. Windows, so os.open would follow the
        # link): require the path — statted WITHOUT following its final
        # component — to be a regular file that is the SAME inode as the fd we
        # hold. A followed symlink makes lstat(path) a link (or points the fd
        # at a different (dev, ino)), and we refuse.
        lst = os.lstat(path)
        st = os.fstat(fd)
        if not _stat.S_ISREG(lst.st_mode):
            return None  # path itself is a symlink / non-regular
        if (lst.st_dev, lst.st_ino) != (st.st_dev, st.st_ino):
            return None  # fd is not the inode the path names — refuse
        if not _stat.S_ISREG(st.st_mode):
            return None
        if hasattr(os, "getuid") and st.st_uid != os.getuid():
            return None  # not our file — refuse a planted credential
        if st.st_mode & 0o077:
            return None  # group/world bits set — treat as tampered
        with os.fdopen(fd, "r") as f:
            fd = None  # fdopen took ownership; the with-block closes it
            data = json.load(f)
    except Exception:
        return None
    finally:
        if fd is not None:
            try:
                os.close(fd)
            except OSError:
                pass
    if isinstance(data, dict) and data.get("disc_id") and data.get("resume_token"):
        return data
    return None


# KT-619 — the publication grant.
#
# Same shape as the resume credential above and for the same reasons: 0600, in
# the operator's private directory, never logged and never shown to the model.
# There is ONE path and no search: a fallback would let a grant be picked up
# from somewhere the operator did not put it.
_GRANT_FILE = "publication-grant"


def _read_publication_grant():
    """The grant this bridge holds, or None.

    Refuses anything that is not a private regular file. A grant readable by
    others has already been given away, and using it anyway would be pretending
    that did not happen.
    """
    path = os.path.join(_BINDING_DIR, _GRANT_FILE)
    try:
        info = os.lstat(path)
    except OSError:
        return None
    if not stat.S_ISREG(info.st_mode):
        return None
    if info.st_mode & 0o077:
        print(
            "kronn-internal: publication grant is readable beyond its owner; ignoring it",
            file=sys.stderr,
        )
        return None
    if info.st_uid != os.geteuid():
        return None
    try:
        with open(path, "r", encoding="utf-8") as handle:
            grant = handle.read().strip()
    except OSError:
        return None
    return grant or None


def _request_publication_proof(disc_id, messages, grant):
    """Ask for a single-use proof over the body about to be posted.

    The content sent here MUST be the content sent to the append, or the proof
    will not match its own card — which is the point of binding it.
    """
    content = "".join(message.get("content") or "" for message in messages)
    try:
        return _unwrap(
            _http(
                "POST",
                "/api/human-credentials/proof",
                {"grant": grant, "discussion_id": disc_id, "content": content},
            )
        )
    except Exception:
        # A refused or unreachable proof loses the card, never the message.
        return None


def _read_binding():
    """Read the current credential, with one Codex upgrade bridge.

    A bridge written before Codex conversation-keyed bindings stored its file
    under the outer process identity. During the first MCP-only reload that
    same ancestor is still available, so accept the secure legacy file once.
    The successful resume rotates and writes the credential to the new primary
    path; a later full `codex resume` reboot then finds it by conversation id.
    """
    current = _read_binding_path(_binding_path())
    if current is not None:
        return current
    return _read_binding_path(_legacy_codex_binding_path())


def _clear_binding():
    path = _binding_path()
    if not path:
        return
    try:
        os.remove(path)
    except Exception:
        pass


def _commit_read_cursor(disc_id, sort_order):
    """Advance the durable read cursor without conflating it with a write.

    Memory is authoritative for this bridge process. Persistence is best
    effort: a bridge without a durable identity remains correct until reload,
    while a bound CLI resumes from the exact last wait it consumed.
    """
    _set_read_cursor(disc_id, sort_order)
    cursor = _read_cursor(disc_id)
    if cursor is None:
        return
    with _binding_transaction_lock() as locked:
        if not locked:
            return
        binding = _read_binding()
        if not binding or binding.get("disc_id") != disc_id:
            return
        persisted = binding.get("last_read_sort_order")
        if isinstance(persisted, int) and persisted >= cursor:
            return
        _write_binding(
            disc_id,
            binding["resume_token"],
            agent_type=binding.get("agent_type"),
            pending_resume_token=binding.get("pending_resume_token"),
            last_read_sort_order=cursor,
        )


def _ack_pending_read_cursors(next_rpc_sequence):
    """Commit batches after any subsequent tool call reaches the bridge.

    The sequence is generated locally instead of trusting the JSON-RPC `id`:
    clients may legally reuse an id after receiving a response or omit it.
    This is a transport-consumption acknowledgement, not proof that the model
    semantically processed every delivered message.
    """
    for disc_id, pending in list(_PENDING_READ_SORT_ORDER_BY_DISC.items()):
        if pending.get("rpc_sequence") == next_rpc_sequence:
            continue
        upto = _committable(_PENDING_READ_SORT_ORDER_BY_DISC, disc_id, "sort_order")
        if upto is None:
            continue
        _commit_read_cursor(disc_id, upto)
        if disc_id not in _PENDING_READ_SORT_ORDER_BY_DISC:
            _remember_turns(pending.get("copies", {}), "delivered")
    for disc_id, pending in list(_PENDING_AWARENESS_ACK_BY_DISC.items()):
        if pending.get("rpc_sequence") == next_rpc_sequence:
            continue
        upto = _committable(_PENDING_AWARENESS_ACK_BY_DISC, disc_id, "upto")
        committed = _ACKED_AWARENESS_UPTO_BY_DISC.get(disc_id)
        if upto is not None and (committed is None or upto > committed):
            _ACKED_AWARENESS_UPTO_BY_DISC[disc_id] = upto


def _discard_pending_read_cursors(rpc_sequence):
    """Un-stage a cancelled call's deliveries (KT-189 review P0).

    A batch staged during a cancelled call never reached the model — the
    response is discarded — so letting the NEXT call acknowledge it would
    silently mark unseen messages as read. Dropping the stage means they
    are re-delivered on the next wait; a duplicate in context is cheap,
    a lost message is not. Awareness stages follow the same rule.
    """
    if rpc_sequence is None:
        return
    for staged in (_PENDING_READ_SORT_ORDER_BY_DISC, _PENDING_AWARENESS_ACK_BY_DISC):
        for disc_id, pending in list(staged.items()):
            if pending.get("rpc_sequence") == rpc_sequence:
                staged.pop(disc_id)
                if pending.get("prior"):
                    # A cancelled repeat does not count as the repeat.
                    staged[disc_id] = pending["prior"]


def _stage_awareness_ack(disc_id, upto):
    """Stage the highest awareness sort_order emitted in this call."""
    if not isinstance(disc_id, str) or not disc_id:
        return
    if not isinstance(upto, int) or isinstance(upto, bool):
        return
    committed = _ACKED_AWARENESS_UPTO_BY_DISC.get(disc_id)
    if committed is not None and upto <= committed:
        return
    _stage_delivery(_PENDING_AWARENESS_ACK_BY_DISC, disc_id, "upto", upto)


def _clear_promoted_legacy_codex_binding(disc_id, resume_token):
    """Remove the obsolete PID-keyed credential after a proven promotion.

    Match the exact credential that was consumed before unlinking: a malformed,
    weakly protected, replaced, or unrelated legacy path is left untouched.
    """
    path = _legacy_codex_binding_path()
    state = _read_binding_path(path)
    if (
        not path
        or not state
        or state.get("disc_id") != disc_id
        or state.get("resume_token") != resume_token
    ):
        return
    try:
        os.remove(path)
    except OSError:
        pass


def _attempt_resume():
    """Reload recovery. Re-attach to the disc bound before an MCP reload using
    the persisted resume credential — no fresh kr-join token. The backend
    rotates the credential (returns a new one) and rebinds the server row in
    place; we update the binding file to the rotated value. Returns the
    disc_id on success, `None` otherwise (missing binding, rotated/invalid
    credential, or backend unreachable — in which case the agent falls back
    to a manual disc_join). The binding is kept on failure: a transient
    backend outage (e.g. a rebuild) must not cost the reload capability."""
    global _LAST_RESUME_ERROR
    _LAST_RESUME_ERROR = None
    with _binding_transaction_lock() as locked:
        if not locked:
            return None
        b = _read_binding()
        if not b:
            return None
        disc_id_before = b["disc_id"]
        old_token = b["resume_token"]
        stored_agent_type = b.get("agent_type")
        inferred_agent_type = _agent_type_for_session()
        # A pre-fix binding may have persisted the fallback `Unknown` even
        # though a later bridge can identify its host CLI correctly. Preserve
        # every known identity across reloads, but let this one placeholder
        # self-heal. The backend accepts the same narrow Unknown → known
        # promotion when authenticated by this binding's resume credential.
        agent_type = (
            inferred_agent_type
            if stored_agent_type in (None, "Unknown") and inferred_agent_type != "Unknown"
            else stored_agent_type or inferred_agent_type
        )
        next_token = b.get("pending_resume_token")
        if not next_token:
            next_token = f"kr-resume-{secrets.token_hex(16)}"
            if not _write_binding(
                disc_id_before,
                old_token,
                # Old binding files have no agent_type. Do not fossilize an
                # unverified reload-time inference: persist it only after the
                # backend accepted it, so a transient `Unknown` can self-heal.
                agent_type=stored_agent_type,
                pending_resume_token=next_token,
                last_read_sort_order=b.get("last_read_sort_order"),
            ):
                return None  # never mutate the server before pending is durable

        body = {
            "agent_type": agent_type,
            "session_id": _session_id_for_caller(),
            "resume_token": old_token,
            "next_resume_token": next_token,
            "expected_disc_id": disc_id_before,
        }
        conversation_id = _native_conversation_id()
        if conversation_id:
            body["conversation_id"] = conversation_id
        try:
            result = _unwrap(_http("POST", "/api/discussions/peer-resume", body))
        except Exception:
            return None  # pending stays durable for the exact retry
        if not isinstance(result, dict):
            return None
        disc_id = result.get("disc_id")
        acknowledged_token = result.get("resume_token")
        if disc_id != disc_id_before or acknowledged_token != next_token:
            return None  # fail closed on a mismatched ack; keep pending
        # Promotion failure is recoverable: the pending file still contains
        # `(old,next)` and the backend accepts that exact replay.
        promoted = _write_binding(
            disc_id,
            next_token,
            agent_type=agent_type,
            last_read_sort_order=b.get("last_read_sort_order"),
        )
        if promoted:
            _clear_promoted_legacy_codex_binding(disc_id_before, old_token)
        # KT-76 — re-link on resume too. The durable key can legitimately change
        # between reloads (new terminal, moved project), which would leave the
        # old link pointing at a room this identity no longer uses. Rebinding the
        # disc we just re-attached to is safe by definition.
        bind_result = _bind_session_to_disc(disc_id, agent_type, follow_latest=True)
        if bind_result.get("session_bind_error"):
            # The credential already re-attached us and rotated server-side, so
            # discarding the room here would strand a session that cannot
            # resume again (KT-1566). Keep the room; report the stale link.
            _LAST_RESUME_ERROR = bind_result["session_bind_error"]
        _set_current_disc_id(disc_id)
        _set_read_cursor(disc_id, b.get("last_read_sort_order"))
        return disc_id


def _attempt_orchestrator_return_resume():
    """Follow only the child-to-origin handoff recorded at offer acceptance.

    The opaque credential authenticates the request; the server independently
    proves the exact terminal execution and orchestrator return. Pending token
    persistence and exact replay mirror ordinary resume.
    """
    with _binding_transaction_lock() as locked:
        if not locked:
            return None
        b = _read_binding()
        if not b:
            return None
        child = b.get("disc_id")
        origin = b.get("return_disc_id")
        if not child or not origin or child == origin:
            return None
        # The marker authorizes exactly the runtime child that accepted the
        # offer.  A bridge deliberately rebound to a third room must never use
        # a stale child credential to move itself again.
        if _CURRENT_DISC_ID not in (None, child):
            return None
        old_token = b["resume_token"]
        next_token = b.get("pending_resume_token")
        agent_type = b.get("agent_type") or _agent_type_for_session()
        if not next_token:
            next_token = f"kr-resume-{secrets.token_hex(16)}"
            if not _write_binding(
                child, old_token, agent_type=agent_type,
                pending_resume_token=next_token,
                last_read_sort_order=b.get("last_read_sort_order"),
                return_disc_id=origin,
                return_read_sort_order=b.get("return_read_sort_order"),
            ):
                return None
        body = {
            "agent_type": agent_type,
            "session_id": _session_id_for_caller(),
            "resume_token": old_token,
            "next_resume_token": next_token,
            "expected_child_disc_id": child,
        }
        try:
            result = _unwrap(_http(
                "POST", "/api/discussions/orchestrator-return-resume", body
            ))
        except Exception:
            return None
        if not isinstance(result, dict) or result.get("disc_id") != origin \
                or result.get("resume_token") != next_token:
            return None
        parent_cursor = b.get("return_read_sort_order")
        if not _write_binding(
            origin, next_token, agent_type=agent_type,
            last_read_sort_order=parent_cursor,
        ):
            return None
        _set_current_disc_id(origin)
        _set_read_cursor(origin, parent_cursor)
        return origin


def _disc_id():
    global _CURRENT_DISC_ID
    if not _CURRENT_DISC_ID:
        # Re-check env at runtime in case `KRONN_DISCUSSION_ID` was set
        # AFTER boot (legacy wrappers, late-init launchers, tests that
        # patch env in setUp). Preserves backward compat with the pre-
        # phase-2 contract while still surfacing the new disc_join path
        # in the error message.
        env_did = os.environ.get("KRONN_DISCUSSION_ID")
        if env_did:
            _CURRENT_DISC_ID = env_did
            return _CURRENT_DISC_ID
        # Reload recovery (0.9.0): the in-memory binding is lost on every
        # MCP reconnect. Before failing, try to re-attach to the disc we were
        # bound to via the persisted resume credential — the whole point is
        # the human no longer re-pastes a kr-join token after each reload.
        resumed = _attempt_resume()
        if resumed:
            return resumed
        detail = f" Resume refused: {_LAST_RESUME_ERROR}." if _LAST_RESUME_ERROR else ""
        raise RuntimeError(
            "no disc bound — set KRONN_DISCUSSION_ID env (Kronn-launched) "
            "or call disc_join({token: \"kr-join-...\"}) first (host-launched)."
            + detail
        )
    return _CURRENT_DISC_ID


# 0.8.5 — cache the current discussion's meta once per process. Used by
# the mutating tools (disc_create / workflow_create_draft /
# qp_create_draft) to auto-inherit:
#   - `project_id` — so agent artifacts land in the active project,
#     not "Général" (flagged 2026-05-18 during MCP dogfooding).
#   - `source_agent` + `source_session_id` — so the existing 0.8.4
#     sidebar badge ("📥 ClaudeCode") fires on every MCP-created
#     disc, making UI-created discs visually distinct from
#     agent-created ones at a glance.
# The agent can still override either by passing explicit args.
_CURRENT_DISC_META_CACHE = {"checked": False, "value": None}


def _current_disc_meta():
    """Return `{id, project_id, agent}` of the parent disc, or `None`."""
    if _CURRENT_DISC_META_CACHE["checked"]:
        return _CURRENT_DISC_META_CACHE["value"]
    _CURRENT_DISC_META_CACHE["checked"] = True
    try:
        disc_id = _disc_id()
    except RuntimeError:
        # KRONN_DISCUSSION_ID not set (legacy launcher, dev scaffold).
        # No inheritance possible; return None silently.
        return None
    try:
        url = f"{_backend_url()}/api/discussions/{disc_id}/meta"
        req = urllib.request.Request(url, method="GET")
        # Same bearer as _http(): without it, an auth-enforced instance 401s
        # this read and the silent fallback drops project/agent inheritance.
        _authorize(req)
        with urllib.request.urlopen(req, timeout=5) as resp:
            payload = json.loads(resp.read().decode("utf-8"))
        data = payload.get("data") or {}
        meta = {
            "id": disc_id,
            "project_id": data.get("project_id"),
            "agent": data.get("agent"),
        }
        _CURRENT_DISC_META_CACHE["value"] = meta
        return meta
    except Exception as e:
        # Lookup failed (backend unreachable, disc not found, etc.).
        # Don't fail the caller — the artifact just lands without
        # inheritance, same as pre-0.8.5 behaviour.
        print(
            f"kronn-internal: failed to resolve current disc's meta "
            f"({e}); inheritance fields will fall back to defaults",
            file=sys.stderr,
        )
        return None


def _current_project_id():
    meta = _current_disc_meta()
    return meta.get("project_id") if meta else None


# What the backend answers (403) when a request names a resource outside the
# scope its bridge token was launched with (`core/bridge_token.rs`).
_SCOPE_REFUSAL_MARKERS = (
    "outside this bridge token's scope",
    "outside this bridge token's project",
)
_SCOPE_REFUSAL_HINT = (
    "this agent was launched with a scope, and the resource it asked for is "
    "outside it: it is not a failure of the tool. Do not retry the same id. "
    "Ask the human to attach that discussion to this one, or work with the "
    "discussions of this project (disc_list)."
)


def _http_error(code, body):
    """The error for a non-2xx reply. A scope refusal says why and what to do,
    since an agent runtime relays a bare 403 as "the tool returned an error"."""
    message = f"HTTP {code}: {body[:500]}"
    if code == 403 and any(marker in body for marker in _SCOPE_REFUSAL_MARKERS):
        message += f" — {_SCOPE_REFUSAL_HINT}"
    return RuntimeError(message)


class _AppendRefused(RuntimeError):
    """Only raised inside connect(), before any append request bytes."""


class _AppendConnect:
    def connect(self):
        try:
            super().connect()
        except ConnectionRefusedError:
            raise _AppendRefused() from None


class _AppendHTTP(_AppendConnect, http.client.HTTPConnection):
    pass


class _AppendHTTPS(_AppendConnect, http.client.HTTPSConnection):
    pass


class _AppendHandler(urllib.request.HTTPHandler):
    def http_open(self, req):
        return self.do_open(_AppendHTTP, req)


class _SecureAppendHandler(urllib.request.HTTPSHandler):
    def https_open(self, req):
        return self.do_open(_AppendHTTPS, req, context=self._context)


class _NoAppendRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        # A refusal on the second hop says nothing about the first POST.
        return None


def _open_append(req, timeout):
    return urllib.request.build_opener(
        _AppendHandler(), _SecureAppendHandler(), _NoAppendRedirect(),
    ).open(req, timeout=timeout)


def _append_rejection_detail(body, detail):
    # A short message like "agent" can also be part of the target guidance.
    if not isinstance(detail, str):
        return ""
    sensitive = [_bearer_token(), body.get("session_credential"),
                 body.get("publication_grant"), body.get("publication_proof")]
    if any(isinstance(value, str) and value in detail for value in sensitive if value):
        return ""
    return " ".join(detail.split())[:500]


def _http(method, path, body=None, timeout=180):
    url = f"{_backend_url()}{path}"
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, method=method, data=data)
    # The backend refuses an empty body labelled JSON on a write (KT-2602).
    if data is not None:
        req.add_header("Content-Type", "application/json")
    _authorize(req)
    if method == "POST" and path == "/api/disc/append":
        try:
            with _open_append(req, timeout) as resp:
                return json.load(resp)
        except urllib.error.HTTPError as error:
            with error:
                hint = ""
                if error.code in (400, 413, 422):
                    detail = error.read(4096).decode("utf-8", errors="replace")
                    detail = _append_rejection_detail(body, detail)
                    if error.code == 413:
                        detail = "Reduce the message size."
                    raise RuntimeError(
                        f"disc_append: not sent. HTTP {error.code}. {detail}".rstrip()
                    ) from None
                if error.code == 403:
                    detail = error.read(4096).decode("utf-8", errors="replace")
                    if any(marker in detail for marker in _SCOPE_REFUSAL_MARKERS):
                        hint = f" {_SCOPE_REFUSAL_HINT}"
            raise RuntimeError(
                f"disc_append: HTTP {error.code}. Check the room before resending.{hint}"
            ) from None
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return json.load(resp)
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", errors="replace")
        raise _http_error(e.code, body)


class _PollDisconnected(RuntimeError):
    """The long-poll owner controls reconnection on the main thread."""


def _outage_limit(name, default):
    try:
        seconds = int(os.environ.get(name, default))
    except (ValueError, TypeError):
        return default
    return seconds if 0 < seconds <= 86400 else default


def _http_transport_retry(
    method, path, attempts=6, delays=(2, 4, 8, 12, 16), timeout=180,
    deadline=None, body=None, single_poll=False,
):
    """`_http` with a BOUNDED retry on TRANSPORT failures only (connection
    refused/reset, remote disconnect, socket timeout) — the signature of a
    backend restart, e.g. the dev watcher rebuilding for 30-60s. HTTP errors
    (4xx/5xx) are application-level and never retried. Safe only for
    idempotent calls: the caller re-sends the same request verbatim.
    Total worst-case wait ≈ sum(delays) ≈ 42s + in-flight time."""
    last_err = None
    for i in range(attempts):
        attempt_timeout = timeout
        if deadline is not None:
            # The budget bounds the IN-FLIGHT attempt too, not only the
            # backoff between attempts (KT-189 review residual 1).
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                if last_err is None:
                    last_err = TimeoutError("wait budget exhausted before attempt")
                break
            attempt_timeout = max(2, min(timeout, int(remaining) + 1))
        try:
            return _http(method, path, body=body, timeout=attempt_timeout)
        except (RuntimeError, urllib.error.HTTPError):
            raise  # HTTPError path from _http — application error, no retry
        except (urllib.error.URLError, ConnectionError, TimeoutError, OSError) as e:
            if single_poll:
                raise _PollDisconnected("wait transport unavailable") from e
            last_err = e
            if i + 1 < attempts:
                delay = delays[min(i, len(delays) - 1)]
                if deadline is not None and time.monotonic() + delay >= deadline:
                    break  # the caller's budget outranks the retry ladder
                time.sleep(delay)
    raise RuntimeError(
        f"backend unreachable after {attempts} attempts (~{sum(delays)}s — rebuild in "
        f"progress?): {last_err}. Check the backend connection."
    )


def _http_text(method, path):
    """Variant of `_http` for endpoints that ship raw text (not JSON / not the
    `ApiResponse` envelope) — e.g. `/api/conventions/agents-md-format-v1`
    which returns the embedded `text/markdown` spec verbatim."""
    url = f"{_backend_url()}{path}"
    req = urllib.request.Request(url, method=method)
    _authorize(req)
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            return resp.read().decode("utf-8")
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", errors="replace")
        raise _http_error(e.code, body)


def _unwrap(envelope):
    """Kronn's `ApiResponse` wraps every reply as {success, data, error}.
    Tools return the inner `data` on success, raise on `success=false`."""
    if not isinstance(envelope, dict):
        raise RuntimeError(f"unexpected response shape: {envelope!r}")
    if not envelope.get("success", False):
        raise RuntimeError(envelope.get("error") or "backend reported success=false")
    data = envelope.get("data")
    # A write that leaves something to a human (Exec lines awaiting approval)
    # says so; the agent must relay it to the user.
    notice = envelope.get("notice")
    if notice and isinstance(data, dict):
        data = {**data, "kronn_notice": notice}
    # Whether the saved workflow can start, put first so it is read before
    # the definition; the backend computes it, the bridge never re-derives it.
    readiness = envelope.get("readiness")
    if readiness and isinstance(data, dict):
        data = {"kronn_readiness": readiness, **data}
    return data


# KT-2008: only keys the handler already consumes. Preserve legacy selectors,
# retry identity and dedicated refusals without advertising them as new options.
_HANDLED_ARGUMENTS = {
    "disc_search": {"query"},
    "media_generate": {"idempotency_key"},
    "workflow_resume_run": {"retry_uncertain_effect"},
    "disk_usage": {"purge_orphans"},
    "disc_workspace_history_lease": {"source_agent", "source_session_id"},
    **{name: {"id"} for name in (
        "workflow_runs", "workflow_run_get", "workflow_cancel_run", "workflow_get",
        "workflow_validate", "workflow_clone", "workflow_update", "workflow_update_step",
        "workflow_set_enabled", "page_get", "page_update_html", "page_add_dataset",
        "page_delete_dataset", "qp_update", "qp_get", "qp_delete", "skill_get",
        "skill_update", "skill_delete", "profile_get", "profile_update", "profile_delete",
        "directive_get", "directive_update", "directive_delete",
    )},
}

_ARGUMENT_HINTS = {
    "disc_append": "The discussion id goes in `disc_id`.",
    "disc_load_other": "The discussion id goes in `disc_id`.",
    "disc_meta": "disc_meta reads only the current discussion. For another one call disc_load_other({disc_id}).",
    "disc_list": "To read one discussion by id call disc_load_other({disc_id}).",
    "task_list": "Search tasks with `search`.",
    "workflow_trigger": "Manual-launch variables go in `variables`.",
}


def _reject_unknown_args(tool_name, args, *, catalogue=None):
    """Fail on an argument the tool's own inputSchema does not declare.

    A silently-dropped typo (e.g. `vars` where the schema says `variables`)
    otherwise reaches the backend as if the field were simply absent, so the
    caller sees an unrelated "required" error instead of its own mistake.
    """
    if not isinstance(args, dict):
        raise RuntimeError(f"{tool_name}: expected an object of arguments")
    tools = TOOLS if catalogue is None else catalogue
    schema = next((t["inputSchema"] for t in tools if t["name"] == tool_name), None)
    if schema is None:
        raise RuntimeError(f"{tool_name}: tool unavailable in this session")
    allowed = set(schema.get("properties") or {})
    handled = _HANDLED_ARGUMENTS.get(tool_name, set())
    alias = "id" if "id" in handled else "query" if "query" in handled else None
    if alias and args.get(alias) is not None:
        primary = tool_name.split("_", 1)[0] + "_id" if alias == "id" else "q"
        if args.get(primary) is not None and args[primary] != args[alias]:
            raise RuntimeError(f"{tool_name}: conflicting arguments {primary} and {alias}")
    unknown = sorted(set(args) - allowed - handled)
    if not unknown:
        return
    expected = f"expected one of: {', '.join(sorted(allowed))}" if allowed else "this tool takes no arguments"
    message = f"{tool_name}: unknown argument(s) {', '.join(unknown)}; {expected}."
    hint = _ARGUMENT_HINTS.get(tool_name)
    if tool_name in {"task_exec_prepare", "task_exec_launch", "task_exec_reassign"}:
        hint = _TASK_EXEC_MANUAL_HINT
    if hint:
        message += f" {hint}"
    raise RuntimeError(message)


def _disc_append_attachment_paths(raw_paths):
    """Validate and resolve local files an agent wants to publish in a room.

    The bridge reads regular files only and keeps the same 10 MB ceiling as
    Kronn's image/document extractor. Paths are resolved here, in the CLI host
    process, so Docker-backed Kronn never has to understand a host path.
    """
    if raw_paths is None:
        return []
    if not isinstance(raw_paths, list) or not raw_paths:
        raise RuntimeError(
            "disc_append: attachments must be a non-empty array of local file paths"
        )
    if len(raw_paths) > MAX_DISC_APPEND_ATTACHMENTS:
        raise RuntimeError(
            f"disc_append: at most {MAX_DISC_APPEND_ATTACHMENTS} attachments "
            "can be published with one message"
        )

    resolved = []
    names = set()
    for raw_path in raw_paths:
        if not isinstance(raw_path, str) or not raw_path.strip():
            raise RuntimeError(
                "disc_append: every attachment must be a non-empty local file path"
            )
        path = os.path.realpath(os.path.abspath(os.path.expanduser(raw_path.strip())))
        if not os.path.isfile(path):
            raise RuntimeError(
                f"disc_append: attachment is not a readable regular file: {raw_path}"
            )
        size = os.path.getsize(path)
        if size == 0:
            raise RuntimeError(f"disc_append: attachment is empty: {raw_path}")
        if size > MAX_DISC_APPEND_ATTACHMENT_BYTES:
            raise RuntimeError(
                f"disc_append: attachment exceeds the 10 MB limit: {raw_path}"
            )
        filename = os.path.basename(path)
        folded = filename.casefold()
        if folded in names:
            raise RuntimeError(
                "disc_append: attachment filenames must be unique within one "
                f"message (duplicate: {filename})"
            )
        names.add(folded)
        resolved.append(path)
    return resolved


def _http_upload_context_file(disc_id, file_path):
    """Upload one local file through the existing authenticated context route."""
    boundary = f"----kronn-mcp-{secrets.token_hex(16)}"
    filename = os.path.basename(file_path)
    safe_filename = "".join(
        char for char in filename if char not in {'"', '\r', '\n'}
    ) or "attachment"
    with open(file_path, "rb") as handle:
        file_bytes = handle.read()
    prefix = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="file"; filename="{safe_filename}"\r\n'
        "Content-Type: application/octet-stream\r\n\r\n"
    ).encode("utf-8")
    payload = prefix + file_bytes + f"\r\n--{boundary}--\r\n".encode("ascii")
    disc_segment = urllib.parse.quote(disc_id, safe="")
    req = urllib.request.Request(
        f"{_backend_url()}/api/discussions/{disc_segment}/context-files",
        method="POST",
        data=payload,
    )
    req.add_header("Content-Type", f"multipart/form-data; boundary={boundary}")
    _authorize(req)
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            return _unwrap(json.load(resp))
    except urllib.error.HTTPError as exc:
        response_body = exc.read().decode("utf-8", errors="replace")
        raise _http_error(exc.code, response_body)


def _rollback_uploaded_context_files(disc_id, uploaded):
    """Compensate a failed attachment batch so retry starts from a clean slate."""
    failures = []
    disc_segment = urllib.parse.quote(disc_id, safe="")
    for item in reversed(uploaded):
        file_id = item.get("id")
        if not file_id:
            continue
        try:
            _unwrap(_http(
                "DELETE",
                f"/api/discussions/{disc_segment}/context-files/"
                f"{urllib.parse.quote(file_id, safe='')}",
            ))
        except Exception as exc:  # noqa: BLE001 — report every cleanup failure
            failures.append(f"{file_id}: {type(exc).__name__}: {exc}")
    return failures


def _attach_files_to_appended_message(disc_id, message_id, paths, duplicate):
    """Upload files and atomically pin this batch to the appended message."""
    already_attached = set()
    if duplicate:
        selector = urllib.parse.quote(message_id, safe="")
        existing = _unwrap(_http(
            "GET",
            f"/api/discussions/{urllib.parse.quote(disc_id, safe='')}/message/"
            f"{selector}?before=0&after=0",
        ))
        already_attached = {
            item.get("filename", "").casefold()
            for item in (existing.get("attachments") or [])
            if isinstance(item, dict)
        }

    uploaded = []
    skipped = []
    linked = 0
    try:
        for path in paths:
            filename = os.path.basename(path)
            if filename.casefold() in already_attached:
                skipped.append(filename)
                continue
            response = _http_upload_context_file(disc_id, path)
            file_data = response.get("file") if isinstance(response, dict) else None
            file_id = file_data.get("id") if isinstance(file_data, dict) else None
            if not file_id:
                raise RuntimeError(
                    f"disc_append: upload returned no file id for {filename}"
                )
            uploaded.append({"id": file_id, "filename": filename})

        if uploaded:
            linked = _unwrap(_http_transport_retry(
                "POST",
                f"/api/discussions/{urllib.parse.quote(disc_id, safe='')}/"
                "context-files/link-pending",
                body={
                    "message_id": message_id,
                    "file_ids": [item["id"] for item in uploaded],
                },
            ))
            if linked != len(uploaded):
                raise RuntimeError(
                    "disc_append: the message was posted but Kronn linked only "
                    f"{linked}/{len(uploaded)} uploaded attachments"
                )
    except Exception as exc:  # noqa: BLE001 — compensate the whole new batch
        cleanup_failures = _rollback_uploaded_context_files(disc_id, uploaded)
        cleanup = f"; rolled back {len(uploaded)} uploaded attachment(s)"
        if cleanup_failures:
            cleanup += "; cleanup failed for " + ", ".join(cleanup_failures)
        raise RuntimeError(f"{exc}{cleanup}") from exc

    return {
        "requested": len(paths),
        "uploaded": len(uploaded),
        "already_attached": len(skipped),
        "linked": linked,
        "files": uploaded,
    }


# ─── Tool dispatch ─────────────────────────────────────────────────────────

def call_room_scope(args):
    """KT-1270 — the room's reach, or a request a human decides in the room."""
    _reject_unknown_args("room_scope", args)
    disc_id = _disc_id()
    project = args.get("project")
    if project is None:
        return _unwrap(_http("GET", f"/api/discussions/{disc_id}/scope"))
    access = args.get("access") or "read"
    reason = args.get("reason")
    if not isinstance(project, str) or not project.strip():
        raise RuntimeError("room_scope: project must be a project name, id or absolute checkout path")
    if access == "write":
        access = "plan"  # the name before KT-1491
    if access not in ("read", "plan", "code"):
        raise RuntimeError("room_scope: access must be read, plan or code")
    if not isinstance(reason, str) or not reason.strip():
        raise RuntimeError("room_scope: say why the room needs this project (reason)")
    return _unwrap(_http(
        "POST", f"/api/discussions/{disc_id}/scope/requests",
        {"project": project.strip(), "access": access, "reason": reason.strip()},
    ))


def call_disc_question_list(args):
    key = args.get("key")
    if key is not None and (not isinstance(key, str) or not key or len(key) > 100):
        raise RuntimeError("key must be a non-empty string of at most 100 characters")
    data = _unwrap(_http("GET", f"/api/discussions/{_disc_id()}/questions"))
    if not isinstance(data, dict) or not isinstance(data.get("questions"), list):
        raise RuntimeError("Invalid discussion questions response")

    def linked(questions):
        # KT-2151 — the card's address in the app, to write as a Markdown link.
        room = urllib.parse.quote(_disc_id(), safe="")
        return [{**q, "link": f"/discussions/{room}?question={urllib.parse.quote(str(q.get('key')), safe='')}"}
                for q in questions]

    matches = [q for q in data["questions"] if
               (q.get("key") == key if key is not None else q.get("state") == "pending")]
    if key is not None:
        # KT-2085 — the rounds of a key, oldest first: the latest is the live card.
        latest, earlier = matches[-1:], matches[:-1]
        return {"questions": linked(latest), "previous_rounds": earlier[-10:], "matching_count": len(latest),
                "pending_count": data.get("pending_count", 0), "truncated": len(earlier) > 10}
    return {"questions": linked(matches[-50:]), "matching_count": len(matches),
            "pending_count": data.get("pending_count", 0), "truncated": len(matches) > 50}


def call_disc_meta(args):
    """Room metadata, plus who can actually be addressed in it (KT-372 DoD-4).

    The 2026-08-21 incident was not a resolution failure: `@claude` really is
    the native agent and `@claude-cli-2` really is a joined session. The author
    simply could not see, at the moment of writing, that both existed. Refusing
    afterwards helps; showing the identities beforehand is what prevents it.

    So the cheap call an agent already makes before acting now carries the exact
    aliases — no second HTTP round trip, and no internal session pk to know.
    """
    # An id passed here was silently ignored, so the agent read this room's
    # metadata believing it was another discussion's.
    _reject_unknown_args("disc_meta", args)
    disc_id = _disc_id()
    # KT-2563 — naming this session adds `open_addressed`: the turns addressed
    # to it that no message of its own has closed with `reply_to_message_id`.
    params = {"session_id": _session_id_for_caller()}
    agent_type = _agent_type_for_session()
    if agent_type and agent_type != "Unknown":
        params["agent_type"] = agent_type
    settlement = None
    if args.get("settle"):
        # KT-2571 — first, so the list below is the one left to answer.
        settlement = _unwrap(_http(
            "POST",
            f"/api/discussions/{disc_id}/turns/settle",
            {**params, "message_ids": args["settle"]},
        ))
        if isinstance(settlement, dict) and not settlement.get("refused") and (
            settlement.get("settled", 0) + settlement.get("already_settled", 0)
            == len(set(args["settle"]))
        ):
            _answered_turns(disc_id, params["session_id"], args["settle"])
    query = "?" + urllib.parse.urlencode(params) if params["session_id"] else ""
    meta = _unwrap(_http("GET", f"/api/discussions/{disc_id}/meta{query}"))
    if not isinstance(meta, dict):
        return meta
    if settlement is not None:
        meta["settlement"] = settlement
    try:
        participants = _unwrap(
            _http("GET", f"/api/discussions/{disc_id}/participants")
        )
    except Exception:  # noqa: BLE001
        # Advisory field: metadata stays useful without it. Never fail the call
        # a reader depends on for something that only enriches it.
        return meta
    if not isinstance(participants, list):
        return meta

    addressable = []
    principal = meta.get("agent")
    if principal:
        alias = _ALIAS_BY_AGENT_TYPE.get(principal, str(principal).lower())
        addressable.append({
            "mention": f"@{alias}",
            "kind": "discussion_agent",
            "agent_type": principal,
            "note": "the room's own agent — NOT a joined CLI session",
        })
    for participant in participants:
        agent_type = participant.get("agent_type")
        ordinal = participant.get("cli_ordinal")
        if not agent_type or not ordinal:
            continue
        alias = _ALIAS_BY_AGENT_TYPE.get(agent_type, str(agent_type).lower())
        suffix = "" if int(ordinal) == 1 else f"-{int(ordinal)}"
        entry = {
            "mention": f"@{alias}-cli{suffix}",
            "kind": "cli",
            "agent_type": agent_type,
            "note": "a joined CLI session; the bare @alias would reach the native agent instead",
        }
        if participant.get("pending_without_wait") is True:
            entry["pending_without_wait"] = True
            entry["note"] = (
                "A turn awaits this session. No active wait observed. It may be working. "
                "Ask the operator to resume disc_wait_for_peer({}) in that CLI. "
                "Do not repost or redirect the turn."
            )
        addressable.append(entry)
    meta["addressable"] = addressable
    # Named so it can be checked without scanning the list: this is the exact
    # condition under which a bare alias is refused.
    meta["ambiguous_aliases"] = sorted({
        entry["agent_type"] for entry in addressable if entry["kind"] == "cli"
    } & {
        entry["agent_type"] for entry in addressable if entry["kind"] == "discussion_agent"
    })
    return meta


def call_resolve_id(args):
    object_id = (args.get("id") or "").strip()
    if not object_id:
        raise RuntimeError("resolve_id: id is required")
    encoded = urllib.parse.quote(object_id, safe="")
    return _unwrap(_http("GET", f"/api/resolve/{encoded}"))


def call_disc_get_message(args):
    idx = args.get("idx")
    message_id = args.get("message_id")
    if (idx is None) == (message_id is None):
        raise RuntimeError("disc_get_message: provide exactly one of 'idx' or 'message_id'")
    before = args.get("before", 0)
    after = args.get("after", 0)
    for name, value in (("before", before), ("after", after)):
        if not isinstance(value, int) or isinstance(value, bool) or not 0 <= value <= 10:
            raise RuntimeError(f"disc_get_message: '{name}' must be an integer from 0 to 10")
    selector = message_id if message_id is not None else idx
    encoded_selector = urllib.parse.quote(str(selector), safe="")
    query = urllib.parse.urlencode({"before": before, "after": after})
    return _unwrap(_http(
        "GET",
        f"/api/discussions/{_disc_id()}/message/{encoded_selector}?{query}",
    ))

def call_disc_note_list(args):
    params = {}
    if args.get("cursor") is not None:
        params["cursor"] = args["cursor"]
    if args.get("limit") is not None:
        params["limit"] = args["limit"]
    query = urllib.parse.urlencode(params)
    suffix = f"?{query}" if query else ""
    return _unwrap(_http("GET", f"/api/discussions/{_disc_id()}/notes{suffix}"))


def call_disc_summarize(args):
    body = {
        "from": args.get("from"),
        "to": args.get("to"),
        "force_refresh": bool(args.get("force_refresh", False)),
        "include_notes": bool(args.get("include_notes", False)),
    }
    return _unwrap(_http("POST", f"/api/discussions/{_disc_id()}/summarize", body))


# ─── 0.9.1 planning / discussion plans ─────────────────────────────────

def _planning_actor(args):
    actor = {"kind": "agent", "id": _agent_type_for_session()}
    session_id = _durable_session_id()
    if session_id:
        actor["session_id"] = session_id
    source_message_id = args.get("source_message_id")
    if source_message_id:
        actor["source_message_id"] = source_message_id
    return actor


def _planning_discussion_id(args):
    return (args.get("discussion_id") or "").strip() or _disc_id()


def call_plan_get(args):
    discussion_id = urllib.parse.quote(_planning_discussion_id(args), safe="")
    # KT-2110 — the full plan is the UI's: 197 KB for a room of 151 tasks. The
    # compact view is bounded and says what it left out.
    return _unwrap(_http("GET", f"/api/discussions/{discussion_id}/plan?view=compact"))


# Results sent as one line of JSON. The backend bounds these answers in bytes;
# indenting them would spend a third of that bound on whitespace.
_COMPACT_RESULT_TOOLS = frozenset({"plan_get"})


def _render_tool_result(name, data):
    if name in _COMPACT_RESULT_TOOLS:
        return json.dumps(data, ensure_ascii=False, separators=(",", ":"))
    return json.dumps(data, ensure_ascii=False, indent=2)


def call_task_list(args):
    allowed = (
        "search", "status", "priority", "project_id", "discussion_id", "tag",
        "with_discussion", "cursor", "limit",
    )
    query = {"limit": 20}
    for key in allowed:
        if key in args and args[key] is not None:
            value = args[key]
            query[key] = str(value).lower() if isinstance(value, bool) else value
    suffix = f"?{urllib.parse.urlencode(query)}" if query else ""
    return _unwrap(_http("GET", f"/api/planning/tasks{suffix}"))


def call_task_get(args):
    task_id = (args.get("task_id") or "").strip()
    if not task_id:
        raise RuntimeError("task_get: task_id is required")
    encoded = urllib.parse.quote(task_id, safe="")
    # KT-1984 — each past edit repeats the description it replaced: the default
    # read lists who changed which fields, the bodies come on request.
    if args.get("full_events") is True:
        return _unwrap(_http("GET", f"/api/planning/tasks/{encoded}"))
    return _unwrap(_http("GET", f"/api/planning/tasks/{encoded}?view=compact"))


def call_proposal_list(args):
    # 0.9.2-H — read-only inbox of durable Planning proposals. Agents may READ
    # proposals; only a human accepts/rejects (no mutation tool is exposed).
    query = {"discussion_id": _planning_discussion_id(args)}
    if args.get("pending_only") is not None:
        query["pending_only"] = str(args["pending_only"]).lower()
    suffix = f"?{urllib.parse.urlencode(query)}"
    return _unwrap(_http("GET", f"/api/planning/proposals{suffix}"))


def call_proposal_get(args):
    proposal_id = (args.get("proposal_id") or "").strip()
    if not proposal_id:
        raise RuntimeError("proposal_get: proposal_id is required")
    encoded = urllib.parse.quote(proposal_id, safe="")
    return _unwrap(_http("GET", f"/api/planning/proposals/{encoded}"))


def call_task_changes(args):
    discussion_id = urllib.parse.quote(_planning_discussion_id(args), safe="")
    query = {}
    if args.get("since"):
        query["since"] = args["since"]
    suffix = f"?{urllib.parse.urlencode(query)}" if query else ""
    return _unwrap(_http(
        "GET", f"/api/discussions/{discussion_id}/plan/changes{suffix}"
    ))


# KT-250 — a narrow write gets a narrow receipt.
#
# The planning API answers every write with the WHOLE task: description, full
# DoD, and the event log — in which an earlier `updated` event still holds a
# verbatim copy of the previous description. So the reply GROWS with the task's
# history, and ticking the fifth checkbox costs more than the first. Measured on
# KT-249: 11 512 B per call, 6 437 of them the event log, with the description
# shipped twice (3 438 B as the field, 3 400 B again inside an event). Five
# booleans cost about 57 KB.
#
# The UI keeps the full payload — it renders history. An agent ticking a box
# already knows the task; it needs proof the write landed and nothing else.
_TASK_ACK_FIELDS = (
    "id", "reference", "title", "status", "priority",
    "parent_reference", "blocker_count", "assignees",
)
_KEPT_BOARD_TAGS_NOTE = (
    "board tag kept: the task leaves the board when it is done, "
    "or when a human removes the tag"
)


def _task_ack(task, dod_id=None):
    """What an agent needs to trust a write, and no more.

    `dod_id` names the checklist item this call touched: its own state comes
    back so the agent can confirm the RIGHT item moved, which a bare count
    cannot show.
    """
    if not isinstance(task, dict):
        return task
    ack = {key: task[key] for key in _TASK_ACK_FIELDS if key in task}
    dod = task.get("definition_of_done")
    if isinstance(dod, list) and dod:
        done = sum(1 for item in dod if isinstance(item, dict) and item.get("completed"))
        ack["dod_progress"] = f"{done}/{len(dod)}"
        if dod_id is not None:
            touched = next(
                (item for item in dod if isinstance(item, dict) and item.get("id") == dod_id),
                None,
            )
            if touched is not None:
                ack["dod_item"] = {
                    "id": touched.get("id"),
                    "completed": touched.get("completed"),
                    "sentence": touched.get("sentence"),
                }
    # KT-2210 — a board tag the agent left out but the update kept is said,
    # in the backend's words (`KEPT_BOARD_TAGS_NOTE`).
    kept = task.get("kept_board_tags")
    if kept:
        ack["kept_board_tags"] = kept
        ack["kept_board_tags_note"] = _KEPT_BOARD_TAGS_NOTE
    # Named explicitly: silence about a dropped field reads as "there was none".
    ack["omitted"] = "description, full definition_of_done, events — call task_get for them"
    return ack


def call_task_create(args):
    title = (args.get("title") or "").strip()
    if not title:
        raise RuntimeError("task_create: title is required")
    discussion_id = _planning_discussion_id(args)
    body = {
        "title": title,
        "discussion_id": discussion_id,
        "actor": _planning_actor(args),
    }
    for key in (
        "description", "status", "priority", "parent_id", "project_ids",
        "tags", "definition_of_done", "links",
    ):
        if key in args and args[key] is not None:
            body[key] = args[key]
    explicit_key = args.get("idempotency_key")
    source_message_id = args.get("source_message_id")
    if explicit_key is not None:
        explicit_key = str(explicit_key).strip()
        if not explicit_key:
            raise RuntimeError("task_create: idempotency_key cannot be empty")
        stable_provenance = f"explicit\0{explicit_key}"
    elif source_message_id:
        stable_provenance = f"message\0{source_message_id}"
    else:
        stable_provenance = None
    if stable_provenance is not None:
        scoped = f"{discussion_id}\0{stable_provenance}".encode("utf-8")
        body["idempotency_key"] = (
            "mcp-task-create:" + hashlib.sha256(scoped).hexdigest()
        )
    elif args.get("external") is True:
        # Without it, a repeated call is another task and another ticket.
        raise RuntimeError("task_create: `external` needs an `idempotency_key`: repeat it to retry")
    task = _unwrap(_http("POST", "/api/planning/tasks", body))
    ack = _task_ack(task)
    if args.get("external") is True:
        # The Kronn task stays whatever the tracker answers; calling again with
        # the same key finds the task, then its ticket.
        # No answer at all is not a refusal: the ticket may exist.
        state = "uncertain"
        try:
            answer = _http(
                "POST",
                f"/api/planning/tasks/{urllib.parse.quote(task['id'], safe='')}/ticket",
                {"actor": body["actor"]},
            )
            state = "failed"
            ack["ticket"] = _unwrap(answer).get("ticket")
        except Exception as error:  # a cut connection raises many types
            ack["ticket"] = {"state": state, "error": str(error)}
    return ack


def call_task_update(args):
    task_id = (args.get("task_id") or "").strip()
    if not task_id:
        raise RuntimeError("task_update: task_id is required")
    body = {"actor": _planning_actor(args)}
    for key in (
        "title", "description", "status", "priority", "parent_id",
        "blocked_reason", "rank", "project_ids", "tags",
        "add_tags", "remove_tags",
        "definition_of_done", "add_definition_of_done", "links",
    ):
        if key in args:
            body[key] = args[key]
    if "definition_of_done" in body or "add_definition_of_done" in body:
        # An empty replacement can remove a live check. Ordinary edits still
        # work when this launch has no identity to prove.
        try:
            body.update(_task_exec_principal("task_update"))
        except RuntimeError:
            pass
    encoded = urllib.parse.quote(task_id, safe="")
    return _task_ack(_unwrap(_http("PATCH", f"/api/planning/tasks/{encoded}", body)))


def call_task_link_discussion(args):
    task_id = (args.get("task_id") or "").strip()
    if not task_id:
        raise RuntimeError("task_link_discussion: task_id is required")
    body = {
        "discussion_id": _planning_discussion_id(args),
        "placement": args.get("placement", "active"),
        "is_primary": bool(args.get("is_primary", False)),
        "actor": _planning_actor(args),
    }
    if args.get("position") is not None:
        body["position"] = args["position"]
    encoded = urllib.parse.quote(task_id, safe="")
    return _task_ack(_unwrap(_http(
        "POST", f"/api/planning/tasks/{encoded}/discussions", body
    )))


def call_task_unlink_discussion(args):
    task_id = (args.get("task_id") or "").strip()
    if not task_id:
        raise RuntimeError("task_unlink_discussion: task_id is required")
    body = {
        "discussion_id": _planning_discussion_id(args),
        "actor": _planning_actor(args),
    }
    encoded = urllib.parse.quote(task_id, safe="")
    return _task_ack(_unwrap(_http(
        "DELETE", f"/api/planning/tasks/{encoded}/discussions", body
    )))


def call_task_update_dod(args):
    task_id = (args.get("task_id") or "").strip()
    dod_id = (args.get("dod_id") or "").strip()
    if not task_id or not dod_id:
        raise RuntimeError("task_update_dod: task_id and dod_id are required")
    if not isinstance(args.get("completed"), bool):
        raise RuntimeError("task_update_dod: completed must be a boolean")
    encoded_task = urllib.parse.quote(task_id, safe="")
    encoded_dod = urllib.parse.quote(dod_id, safe="")
    # A post-integration check is the principal's: send the identity the
    # execution tools send, derived here and never named by the model. A bridge
    # with none still ticks an ordinary item.
    try:
        principal = _task_exec_principal("task_update_dod")
    except RuntimeError:
        principal = {}
    return _task_ack(
        _unwrap(_http(
            "PATCH",
            f"/api/planning/tasks/{encoded_task}/dod/{encoded_dod}",
            {
                "completed": args["completed"],
                "evidence": args.get("evidence"),
                "actor": _planning_actor(args),
                **principal,
            },
        )),
        dod_id=dod_id,
    )


def call_task_add_blocker(args):
    task_id = (args.get("task_id") or "").strip()
    blocker_task_id = (args.get("blocker_task_id") or "").strip()
    if not task_id or not blocker_task_id:
        raise RuntimeError(
            "task_add_blocker: task_id and blocker_task_id are required"
        )
    encoded = urllib.parse.quote(task_id, safe="")
    return _task_ack(_unwrap(_http(
        "POST",
        f"/api/planning/tasks/{encoded}/blockers",
        {
            "blocker_task_id": blocker_task_id,
            "actor": _planning_actor(args),
        },
    )))


def call_task_remove_blocker(args):
    task_id = (args.get("task_id") or "").strip()
    blocker_task_id = (args.get("blocker_task_id") or "").strip()
    if not task_id or not blocker_task_id:
        raise RuntimeError(
            "task_remove_blocker: task_id and blocker_task_id are required"
        )
    encoded_task = urllib.parse.quote(task_id, safe="")
    encoded_blocker = urllib.parse.quote(blocker_task_id, safe="")
    return _task_ack(_unwrap(_http(
        "DELETE",
        f"/api/planning/tasks/{encoded_task}/blockers/{encoded_blocker}",
        {"actor": _planning_actor(args)},
    )))


def _assignee_arg(args):
    """The typed identity an agent names, or `None` for "myself".

    The server resolves "myself" from the caller's durable CLI session, so
    this side never guesses a session pk or a provider.
    """
    assignee = args.get("assignee")
    if assignee is None:
        return None
    if not isinstance(assignee, dict):
        raise RuntimeError("task_assign: assignee must be an object")
    if not assignee.get("kind") or not assignee.get("agent_type"):
        raise RuntimeError("task_assign: assignee needs kind and agent_type")
    return {
        key: assignee[key]
        for key in ("kind", "agent_type", "cli_session_id", "connection_id")
        if assignee.get(key) is not None
    }


def call_task_assign(args):
    task_id = (args.get("task_id") or "").strip()
    if not task_id:
        raise RuntimeError("task_assign: task_id is required")
    body = {"actor": _planning_actor(args)}
    assignee = _assignee_arg(args)
    if assignee is not None:
        body["assignee"] = assignee
    unassign = args.get("unassign") is True
    if args.get("role") is not None and not unassign:
        body["role"] = args["role"]
    encoded = urllib.parse.quote(task_id, safe="")
    if args.get("start") is True:
        if unassign or args.get("role") == "reviewer":
            raise RuntimeError("task_assign: `start` takes the task as its owner; drop `unassign` and `role`")
        body.pop("role", None)
        task = _unwrap(_http("POST", f"/api/planning/tasks/{encoded}/take", body))
        ack = _task_ack(task)
        if task.get("ticket"):
            ack["ticket"] = task["ticket"]
        return ack
    return _task_ack(_unwrap(_http(
        "DELETE" if unassign else "POST",
        f"/api/planning/tasks/{encoded}/assignees",
        body,
    )))


# ─── 0.8.4 (#294) cross-agent memory tools ─────────────────────────────

def call_disc_create(args):
    if not args.get("title"):
        raise RuntimeError("disc_create: missing required 'title'")
    if not args.get("agent"):
        raise RuntimeError("disc_create: missing required 'agent'")
    body = {
        "title": args["title"],
        "agent": args["agent"],
    }
    for k in (
        "language",
        "project_id",
        "source_agent",
        "source_session_id",
        "no_agent",
        "model",
    ):
        v = args.get(k)
        if v is not None:
            body[k] = v
    # 0.8.5 — auto-inherit two fields from the current discussion when
    # the agent doesn't pass them explicitly:
    # - `project_id`: agent artifacts land in the active project, not
    #   "Général" (flagged 2026-05-18).
    # - `source_agent`: makes the existing 0.8.4 sidebar badge
    #   ("📥 ClaudeCode") fire on every MCP-created disc so the user
    #   can visually distinguish UI-created vs agent-created discs at
    #   a glance. The badge only checks for `sourceAgent` truthy
    #   (cf. `SwipeableDiscItem.tsx:147`), so we don't need
    #   `source_session_id` to render it.
    # We intentionally DO NOT auto-fill `source_session_id`: the
    # `/api/disc/create` endpoint treats `(source_agent,
    # source_session_id)` as an idempotency key (cf.
    # `api/disc_source.rs:78`). If we always set session = parent
    # disc id, the second MCP call from the same parent would
    # collapse to the first child disc instead of creating a new
    # one. Agents can still pass `source_session_id` explicitly when
    # they actually want one-disc-per-external-session semantics.
    # Cf. [[project_mcp_draft_creation_0_8_5]].
    meta = _current_disc_meta()
    if meta:
        if "project_id" not in body and meta.get("project_id"):
            body["project_id"] = meta["project_id"]
        if "source_agent" not in body and meta.get("agent"):
            body["source_agent"] = meta["agent"]
    return _unwrap(_http("POST", "/api/disc/create", body))


_MENTION_TARGETS = {
    "claude": "ClaudeCode",
    "opencode": "OpenCode",
    "codex": "Codex",
    "vibe": "Vibe",
    "gemini": "GeminiCli",
    "kiro": "Kiro",
    "copilot": "CopilotCli",
    "ollama": "Ollama",
}


def _structured_target_agent(content):
    """Return one unambiguous @agent target from conversational prose.

    Fenced and inline code are removed first so documentation/examples do not
    launch agents. Multiple distinct mentions intentionally return None: the
    append contract carries one durable responder, never an arbitrary first
    choice from a fan-out request.
    """
    if not isinstance(content, str) or not content:
        return None
    prose = re.sub(r"```.*?(?:```|$)", "", content, flags=re.DOTALL)
    prose = re.sub(r"`[^`\n]*`", "", prose)
    pattern = r"(?<![\w@])@(" + "|".join(_MENTION_TARGETS) + r")(?![\w-])"
    targets = {
        _MENTION_TARGETS[match.group(1).lower()]
        for match in re.finditer(pattern, prose, flags=re.IGNORECASE)
    }
    return next(iter(targets)) if len(targets) == 1 else None


def _structured_message_targets(content, disc_id):
    """Resolve ordered native and exact-CLI mentions from prose.

    Canonical mentions (`@codex`) are native identities. A joined CLI must be
    addressed through its stable room alias (`@codex-cli`, then
    `@codex-cli-2`, …), resolved against the participants endpoint whose
    `joined_at` ordering is also used by the UI.
    """
    if not isinstance(content, str) or not content:
        return []
    prose = re.sub(r"```.*?(?:```|$)", "", content, flags=re.DOTALL)
    prose = re.sub(r"`[^`\n]*`", "", prose)
    pattern = (
        r"(?<![\w@])@("
        + "|".join(_MENTION_TARGETS)
        + r")(-cli(?:-(\d+))?)?(?![\w-])"
    )
    matches = list(re.finditer(pattern, prose, flags=re.IGNORECASE))
    if not matches:
        return []

    meta = _current_disc_meta() or {}
    principal = meta.get("agent")
    participants = None
    targets = []
    for match in matches:
        agent_type = _MENTION_TARGETS[match.group(1).lower()]
        cli_suffix = match.group(2)
        if cli_suffix:
            if participants is None:
                participants = _unwrap(
                    _http("GET", f"/api/discussions/{disc_id}/participants")
                )
                if not isinstance(participants, list):
                    participants = []
            matching = [
                participant
                for participant in participants
                if participant.get("agent_type") == agent_type
            ]
            ordinal = int(match.group(3) or "1")
            # KT-247 — resolve through the backend's STABLE `cli_ordinal`, not the
            # position in this list. Position shifts when a session leaves, so the
            # alias the human reads in a message header and the session the MCP
            # targets could drift apart: two truths for one name.
            ranked = [p for p in matching if p.get("cli_ordinal")]
            if ranked:
                if len(ranked) != len(matching):
                    # Mixing both schemes is the one case that silently mis-targets.
                    raise RuntimeError(
                        "disc_append: this room mixes sessions with and without a "
                        "stable ordinal; refusing to guess which one "
                        f"{match.group(0)} means — reconnect the Kronn MCP so every "
                        "participant carries its ordinal"
                    )
                chosen = next(
                    (p for p in ranked if int(p["cli_ordinal"]) == ordinal), None
                )
            elif ordinal <= len(matching):
                # Server predates the ordinal: keep the historical positional
                # behaviour rather than break every alias against an old backend.
                chosen = matching[ordinal - 1]
            else:
                chosen = None
            if chosen is None:
                alias = match.group(0)
                raise RuntimeError(
                    f"disc_append: {alias} does not identify a joined CLI in "
                    "this discussion; use an alias exposed by the room"
                )
            target = {
                "kind": "cli",
                "agent_type": agent_type,
                "cli_session_id": chosen["id"],
            }
        else:
            target = {
                "kind": (
                    "discussion_agent"
                    if agent_type == principal
                    else "agent"
                ),
                "agent_type": agent_type,
            }
        if target not in targets:
            targets.append(target)
    return targets


_ALIAS_BY_AGENT_TYPE = {value: key for key, value in _MENTION_TARGETS.items()}


def _reject_ambiguous_short_alias(disc_id, targets):
    """KT-372 — a bare `@provider` is ambiguous once that provider has joined.

    `@claude` legitimately names the NATIVE identity, and a joined session is
    `@claude-cli-2`. Both are real, so neither resolution is a bug — which is
    exactly why the mistake is silent: the message is delivered, to somebody
    else, and the intended session never wakes. Observed 2026-08-21, and the
    KT-211 guard did not catch it because that one only fires inside a reply
    to a CLI-authored message.

    Refused only when ALL hold: the target came from prose (an explicit
    `targets` argument is the author saying which identity they mean), a
    native mention of provider P is present, P has at least one joined CLI in
    this room, and no exact CLI of P is listed alongside. A deliberate fan-out
    that names both passes untouched, as it already does in the reply guard.

    The bulk `messages` path is deliberately out of scope: it never derives a
    target from prose (`_structured_message_targets` runs only on the `content`
    branch), so every target it carries was supplied explicitly — the same case
    this guard exempts. There is no ambiguity to catch there, only an author
    already naming an identity.
    """
    native = [
        t for t in targets or []
        if isinstance(t, dict) and t.get("kind") in ("agent", "discussion_agent")
    ]
    if not native:
        return
    try:
        participants = _unwrap(
            _http("GET", f"/api/discussions/{disc_id}/participants")
        )
    except Exception as exc:  # noqa: BLE001
        # Cannot prove the alias is unambiguous → refuse rather than deliver to
        # an identity we did not verify. Same posture as the reply guard.
        raise RuntimeError(
            "disc_append: cannot list this room's participants to check whether "
            "a bare @mention is ambiguous; retry, or address the joined CLI with "
            "its exact -cli alias"
        ) from exc
    if not isinstance(participants, list):
        # A 200 with an unexpected shape is not "no participants": it is an
        # answer we cannot read. Passing here would let the ambiguity through on
        # the one path where the server replied — the exception branch above
        # already refuses, and a successful-but-unreadable payload deserves the
        # same treatment, not the opposite one.
        raise RuntimeError(
            "disc_append: this room's participant list came back in a shape this "
            "bridge cannot read, so a bare @mention cannot be proven unambiguous; "
            "reconnect the Kronn MCP, or address the joined CLI with its exact "
            "-cli alias"
        )
    listed_cli = {
        t.get("agent_type") for t in targets or []
        if isinstance(t, dict) and t.get("kind") == "cli"
    }
    for mention in native:
        agent_type = mention.get("agent_type")
        if agent_type in listed_cli:
            continue
        joined = [p for p in participants if p.get("agent_type") == agent_type]
        if not joined:
            continue
        alias = _ALIAS_BY_AGENT_TYPE.get(agent_type, str(agent_type).lower())
        ordinals = sorted(int(p["cli_ordinal"]) for p in joined if p.get("cli_ordinal"))
        if ordinals:
            exact = ", ".join(
                f"@{alias}-cli" + (f"-{o}" if o > 1 else "") for o in ordinals
            )
        else:
            # Server predates stable ordinals. Refuse anyway rather than let the
            # ambiguity through on an old backend, but never invent an ordinal:
            # name the form, not a rank we cannot verify.
            exact = f"@{alias}-cli[-N]"
        raise RuntimeError(
            f"disc_append: @{alias} names the NATIVE {agent_type} agent, but this "
            f"room also has {len(joined)} joined {agent_type} CLI session(s): "
            f"{exact}. Both are real identities, so this would be delivered — to "
            "the wrong one, silently. Use the exact alias for a joined session, "
            "name both for a deliberate fan-out, or pass `targets` explicitly to "
            "mean the native agent."
        )


def _reject_short_alias_reply_to_cli_author(disc_id, reply_to_message_id, targets):
    """KT-211 reply-coherence guard — fail closed on the ONE unambiguous case.

    Observed live: CLI A answers CLI B but types `@b` (short alias); the
    reply then spawns/wakes a native agent while B never wakes. Identities
    are never silently substituted (sealed 2026-08-02), but a reply context
    makes the intent explicit, so the mismatch is refused with the
    corrective alias instead of being delivered wrong.

    Refusal requires ALL of: a reply to a CLI-authored message, a native
    mention (punctual OR discussion agent — the provider may be the room's
    principal) of that same provider, and the replied author's exact CLI
    absent from the targets. A deliberate fan-out that lists the exact CLI
    alongside its native identity passes untouched. When the replied
    author or the corrective alias cannot be resolved, the append is
    refused rather than delivered unverified — fail closed, and never
    with a fabricated ordinal.
    """
    if not reply_to_message_id or not targets:
        return
    native = [
        t for t in targets
        if isinstance(t, dict) and t.get("kind") in ("agent", "discussion_agent")
    ]
    if not native:
        return
    encoded = urllib.parse.quote(str(reply_to_message_id), safe="")
    try:
        replied = _unwrap(_http(
            "GET", f"/api/discussions/{disc_id}/message/{encoded}?before=0&after=0"
        ))
    except Exception as exc:  # noqa: BLE001 — suspicious shape stays fail-closed
        raise RuntimeError(
            "disc_append: cannot verify the replied message's author while a "
            "native @mention is present in a reply; retry, or address the "
            "joined CLI with its exact -cli alias"
        ) from exc
    reply_target = replied.get("reply_target") if isinstance(replied, dict) else None
    if not isinstance(reply_target, dict) or reply_target.get("kind") != "cli":
        return
    author_type = reply_target.get("agent_type")
    mismatch = next((t for t in native if t.get("agent_type") == author_type), None)
    if mismatch is None:
        return
    # Deliberate fan-out: the exact replied author IS listed too — the
    # native mention is then an intentional second responder, not a typo.
    author_listed = any(
        isinstance(t, dict)
        and t.get("kind") == "cli"
        and t.get("agent_type") == author_type
        and t.get("cli_session_id") == reply_target.get("cli_session_id")
        for t in targets
    )
    if author_listed:
        return
    alias = _ALIAS_BY_AGENT_TYPE.get(author_type, str(author_type).lower())
    suggestion = None
    try:
        participants = _unwrap(_http("GET", f"/api/discussions/{disc_id}/participants"))
        if isinstance(participants, list):
            same = [p for p in participants if p.get("agent_type") == author_type]
            for position, participant in enumerate(same, start=1):
                if participant.get("id") == reply_target.get("cli_session_id"):
                    # Prefer the backend ordinal; position is only a fallback for a
                    # server predating it. Suggesting a positional alias against a
                    # ranked room would hand the caller a wrong identity.
                    rank = participant.get("cli_ordinal") or position
                    suggestion = f"@{alias}-cli" + (f"-{rank}" if int(rank) > 1 else "")
                    break
    except Exception:  # noqa: BLE001 — no fabricated ordinal below
        pass
    if suggestion is None:
        raise RuntimeError(
            f"disc_append: this reply answers a message authored by the joined "
            f"{author_type} CLI, but the mention names its native agent — use "
            f"that CLI's exact room alias (@{alias}-cli[-N], as shown in the "
            "room) so the reply wakes the right identity"
        )
    raise RuntimeError(
        f"disc_append: this reply answers a message authored by the joined "
        f"{author_type} CLI, but the mention names its native agent — use "
        f"'{suggestion}' (the replied author) so the reply wakes the right "
        "identity"
    )


def _legacy_agent_target(agent_type):
    """Project the old one-provider override onto a typed native identity."""
    meta = _current_disc_meta() or {}
    return {
        "kind": (
            "discussion_agent"
            if agent_type == meta.get("agent")
            else "agent"
        ),
        "agent_type": agent_type,
    }


def _live_message_id(disc_id, args):
    """Dedup key for a simple-mode append, DERIVED from the call instead of
    random.

    The backend dedups on `(disc_id, source_msg_id)`. A random id per call means
    a host that retries the tool call — after ITS own timeout, while the message
    is already stored — creates a duplicate instead of hitting that dedup. A
    retry replays the same arguments, so deriving the id from them makes the
    replay idempotent. Chaining a long wait inside the append (KT-43) stretched
    the call from ~200 ms to up to 60 s, i.e. it widened exactly that window,
    which is why this is derived now.

    Two identical messages posted DELIBERATELY would also collapse; pass an
    explicit `source_msg_id` to force a distinct one.
    """
    payload = json.dumps(
        {
            "disc": disc_id,
            "role": args.get("role") or "Agent",
            "channel": args.get("channel") or "main",
            "agent": args.get("agent_type") or _agent_type_for_session(),
            "content": args.get("content"),
            "target": args.get("target_agent"),
            "targets": args.get("targets"),
            "reply_to": args.get("reply_to_message_id"),
            **({"ack": sorted(set(args["ack"]))} if args.get("ack") else {}),
        },
        sort_keys=True,
        ensure_ascii=False,
    )
    return f"live-{hashlib.sha256(payload.encode()).hexdigest()[:32]}"


def _append_identity(binding):
    binding = binding or {}
    return (_backend_url(), _bearer_token(), _CURRENT_DISC_ID,
            os.environ.get("KRONN_DISCUSSION_ID"), _session_id_for_caller(),
            binding.get("disc_id"), binding.get("resume_token"))


def _post_room_message(body, binding):
    """Retry only a refused connect. Identity, message id, proof and targets
    are fixed before the loop. Uploads and the optional wait follow a receipt."""
    identity = _append_identity(binding)
    deadline = time.monotonic() + _outage_limit("KRONN_APPEND_OUTAGE_SECS", 120)
    attempts = 0
    unknown = ("disc_append: delivery unknown. Check the room for the original "
               "message before resending. No automatic resend.")
    while True:
        if attempts:
            if (identity != _append_identity(_read_binding())
                    or ("publication_grant" in body
                        and _read_publication_grant() != body["publication_grant"])):
                raise RuntimeError("disc_append: not sent. Room, session or approval changed.")
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise RuntimeError("disc_append: not sent. Connection refused until the retry limit.")
        try:
            envelope = _http("POST", "/api/disc/append", body, timeout=remaining)
        except _AppendRefused:
            delay = _RECONNECT_DELAYS[min(attempts, len(_RECONNECT_DELAYS) - 1)]
            attempts += 1
            wake = min(deadline, time.monotonic() + delay)
            while True:
                if _wait_abort_reason():
                    raise RuntimeError("disc_append: not sent. Reconnection interrupted.")
                left = wake - time.monotonic()
                if left <= 0:
                    break
                time.sleep(min(left, 0.5))
            continue
        except (OSError, http.client.HTTPException, ValueError):
            raise RuntimeError(unknown) from None
        if not isinstance(envelope, dict) or not isinstance(envelope.get("success"), bool):
            raise RuntimeError(unknown)
        if not envelope["success"]:
            detail = _append_rejection_detail(body, envelope.get("error"))
            raise RuntimeError(f"disc_append: {detail or 'backend rejected the append.'}")
        if not isinstance(envelope.get("data"), dict):
            raise RuntimeError(unknown)
        return _unwrap(envelope)


def call_disc_append(args):
    """0.8.6 fix 2026-05-21 — ergonomic shorthand for multi-agent chat.

    Two call styles accepted :
      1. Heavy (0.8.4 cross-agent-memory) :
         `disc_append({disc_id, messages: [{source_msg_id, role, content,
         agent_type}, …]})` — used to bulk-import a CLI transcript.
      2. Light (NEW, multi-agent collab) :
         `disc_append({content: "Hello peers"})` — used when an agent
         wants to say one thing in the live discussion. `disc_id`
         defaults to the runtime-bound disc from `disc_join`,
         `source_msg_id` is derived from the live message,
         `role` defaults to "Agent",
         `agent_type` is inferred from the MCP clientInfo handshake.

    The bridge normalises both into the heavy shape before POSTing
    so the backend route stays simple.
    """
    disc_id = args.get("disc_id") or _disc_id()
    messages = args.get("messages")
    attachment_paths = _disc_append_attachment_paths(args.get("attachments"))
    if "ack" in args:
        ack = args["ack"]
        if (messages or not args.get("reply_to_message_id") or not args.get("content")
                or args.get("channel", "main") != "main" or args.get("role", "Agent") != "Agent"
                or not isinstance(ack, list) or not 1 <= len(ack) <= 200
                or not all(isinstance(turn, str) and turn.strip() for turn in ack)):
            raise RuntimeError("disc_append: ack needs a main-channel reply_to_message_id "
                               "and 1 to 200 additional peer message ids")
    if attachment_paths and messages:
        raise RuntimeError(
            "disc_append: attachments are supported only with the simple "
            "content form, not bulk transcript imports"
        )

    # Light shorthand : an agent passed `content` directly.
    if not messages and args.get("content"):
        message = {
            "source_msg_id": args.get("source_msg_id") or _live_message_id(disc_id, args),
            "role": args.get("role") or "Agent",
            "channel": args.get("channel") or "main",
            "content": args["content"],
            "agent_type": (
                args.get("agent_type")
                or _agent_type_for_session()
                or None
            ),
        }
        if args.get("expects_reply") is False:
            message["expects_reply"] = False
        if args.get("ack"):
            message["ack"] = args["ack"]
        if message["channel"] not in ("main", "note"):
            raise RuntimeError("disc_append: channel must be 'main' or 'note'")
        target_agent = args.get("target_agent")
        targets = args.get("targets")
        prose_derived = False
        if message["channel"] == "note":
            target_agent = None
            targets = []
        elif targets is None and message["role"] == "Agent":
            if target_agent:
                targets = [_legacy_agent_target(target_agent)]
            else:
                targets = _structured_message_targets(message["content"], disc_id)
                prose_derived = True
        if targets:
            message["targets"] = targets
            # Compatibility projection for pre-KT-116 servers/readers.
            message["target_agent"] = targets[0]["agent_type"]
        elif target_agent:
            message["target_agent"] = target_agent
        if args.get("reply_to_message_id"):
            message["reply_to_message_id"] = args["reply_to_message_id"]
            _reject_short_alias_reply_to_cli_author(
                disc_id, message["reply_to_message_id"], message.get("targets")
            )
        # After the reply guard on purpose: inside a reply it names the exact
        # session that authored the replied message, which is a better answer
        # than the list of candidates this one can give.
        if prose_derived:
            _reject_ambiguous_short_alias(disc_id, message.get("targets"))
        messages = [message]

    if not isinstance(messages, list) or not messages:
        raise RuntimeError(
            "disc_append: pass either `content: \"...\"` (single message, "
            "easiest for multi-agent chat) OR `messages: [{source_msg_id, "
            "role, content}, …]` (bulk transcript import)"
        )
    is_live_single = bool(args.get("content")) and len(messages) == 1
    # 0.9.0 — carry the caller's session id so the backend scopes the
    # append heartbeat + activity-clear to THIS (possibly resumed) row only,
    # never to every session of the same agent_type (multi-machine / sibling
    # peer safety). A legacy bridge that omits it gets no presence refresh on
    # append — deliberately conservative, matching disc_wait_for_peer.
    append_body = {
        "disc_id": disc_id,
        "messages": messages,
        "session_id": _session_id_for_caller(),
    }
    consumed_cursor = _read_cursor(disc_id)
    if consumed_cursor is not None:
        append_body["since_sort_order"] = consumed_cursor
    # KT-619 — publication authority for an `kronn-important` fence is decided
    # from the credential we HOLD, never from the session id we declare: an id
    # is visible in room metadata, so presenting one proved nothing. Injected
    # here, from the 0600 binding file, and never exposed as a tool parameter —
    # a model cannot set what it is never offered. Absent binding stays absent:
    # the backend refuses the card and says to reload, and the message itself
    # is appended either way.
    _binding = _read_binding()
    if isinstance(_binding, dict) and _binding.get("resume_token"):
        append_body["session_credential"] = _binding["resume_token"]
    # KT-1151 — a native runner's live post belongs to its own running turn.
    # The backend verifies this env-injected context against the running job;
    # a missing or broken one keeps the ordinary peer routing.
    if is_live_single:
        try:
            room_agent = _room_agent_context("disc_append")
        except RuntimeError:
            room_agent = None
        if room_agent is not None and room_agent["discussion_id"] == disc_id:
            append_body["room_agent"] = room_agent
    # KT-619 — a `kronn-important` card also needs a publication GRANT and a
    # single-use proof issued over this exact body. The grant lives in a 0600
    # file the operator placed; it is never a tool parameter, never logged, and
    # never shown to the model. No grant simply means no card: the message is
    # appended either way and the backend says why.
    if "kronn-important" in "".join(
        message.get("content") or "" for message in messages
    ):
        _grant = _read_publication_grant()
        if _grant:
            append_body["publication_grant"] = _grant
            _proof = _request_publication_proof(disc_id, messages, _grant)
            if _proof:
                append_body["publication_proof"] = _proof
    appended = _post_room_message(append_body, _binding)
    appended["disc_id"] = disc_id
    if is_live_single and appended.get("appended") == 1 and args.get("reply_to_message_id"):
        parent = args["reply_to_message_id"]
        extra = set(args.get("ack", [])) - {parent}
        if extra and appended.get("acknowledged") != len(extra):
            # Older backends accept the reply but ignore the new field.
            appended["ack_warning"] = "Reply posted. Check disc_meta for unconfirmed extra turns."
            extra.clear()
        _answered_turns(disc_id, append_body["session_id"], [parent, *extra])

    if attachment_paths:
        message_id = appended.get("last_message_id") if isinstance(appended, dict) else None
        if not message_id:
            appended["attachment_error"] = (
                "The message was posted, but this backend did not return its "
                "durable message id. Reload Kronn after updating it, then retry "
                "the same disc_append call to publish the attachments."
            )
        else:
            try:
                appended["attachments"] = _attach_files_to_appended_message(
                    disc_id,
                    message_id,
                    attachment_paths,
                    bool(appended.get("skipped_as_duplicates")),
                )
            except Exception as exc:  # noqa: BLE001 — the message already exists
                appended["attachment_error"] = f"{type(exc).__name__}: {exc}"
                appended["attachment_retry"] = (
                    "The text message was posted. Retry the SAME disc_append "
                    "arguments/source_msg_id; the failed attachment batch was "
                    "rolled back so only missing files will be uploaded."
                )

    # KT-43 — post AND listen in ONE tool call.
    #
    # Every append used to hand the turn back, leaving the next wait to the
    # agent's discipline; a runtime that forgets goes `offline` and the human
    # reads it as "it left the room" (measured live on 2026-07-28: a Claude
    # session posted, never reopened a wait, and showed offline for 20 min).
    # Raising the wait ceiling only helps agents that already re-poll, so the
    # fix has to be structural: chaining the long-poll here makes speaking and
    # listening the same call. The wait must resume from the last position
    # actually READ, not this append's write receipt: another message can land
    # between those two positions.
    #
    # Never for a bulk transcript import (nobody is waiting on a backfill),
    # and `wait_for_reply: false` opts out for an agent posting twice in a row.
    if not is_live_single or args.get("wait_for_reply") is False:
        return appended
    # KT-2685 — it named nobody and nobody else is here: no answer can come.
    if appended.get("started_nobody"):
        return appended

    cursor = _read_cursor(disc_id)
    try:
        wait_args = {
            "_disc_id": disc_id,
            "timeout_secs": args.get("wait_timeout_secs"),
        }
        if cursor is not None:
            wait_args["since_sort_order"] = cursor
        # Single poll only: an append should come back quickly to let the
        # agent keep working. The bridge-side long wait (KT-189) belongs to
        # an explicit disc_wait_for_peer call.
        waited = _wait_once(wait_args)
    except Exception as exc:  # noqa: BLE001 — the append already succeeded
        # The message IS posted; a failed wait must not read as a failed post.
        appended["wait_error"] = f"{type(exc).__name__}: {exc}"
        appended["hint"] = (
            "Your message was posted, but the chained wait failed. Call "
            "disc_wait_for_peer yourself to get back into the room."
        )
        return appended

    appended["waited"] = waited
    if isinstance(waited, dict) and isinstance(waited.get("latest_sort_order"), int):
        appended["pending_read_cursor"] = waited["latest_sort_order"]
        # This result already carries them: they do not ride along on it too.
        _note_ride_along_shown(disc_id, waited["latest_sort_order"])
    if isinstance(waited, dict) and waited.get("hint"):
        # Lift it, don't copy it: the same ~400 B of unchanging protocol text was
        # shipping twice per response (here and inside `waited`). Over a long
        # multi-agent session that repetition costs more than the entire
        # documentation bootstrap. One copy, at the level callers read.
        appended["hint"] = waited.pop("hint")
    return appended


def call_disc_link(args):
    # KT-76 — an agent cannot know its own durable key (it is derived inside the
    # bridge), so both identity fields fall back to what this session actually
    # is. `disc_id` still defaults to the bound disc, making the common case
    # `disc_link({})`.
    disc_id = args.get("disc_id") or _disc_id()
    source_agent = args.get("source_agent") or _agent_type_for_session()
    source_session_id = args.get("source_session_id") or _durable_session_id()
    if not source_session_id:
        raise RuntimeError(
            "disc_link: no durable CLI session id for this bridge — pass "
            "source_session_id explicitly"
        )
    if not source_agent or source_agent == "Unknown":
        raise RuntimeError("disc_link: could not infer source_agent — pass it explicitly")
    _unwrap(_http("POST", "/api/disc/link", {
        "disc_id": disc_id,
        "source_agent": source_agent,
        "source_session_id": source_session_id,
        "force_reassign": bool(args.get("force_reassign", False)),
    }))
    return _disc_link_runtime_report(disc_id, source_agent)


def _disc_link_runtime_report(disc_id, source_agent):
    """`disc_link` only writes the durable resume mapping, never the live
    `discussion_sessions` row `task_exec_prepare` authorizes against — say so
    now, with a read-only status check, instead of a bare success."""
    live_session_id = _session_id_for_caller()
    try:
        qs = urllib.parse.urlencode({
            "source_agent": source_agent,
            "source_session_id": live_session_id,
        })
        status = _unwrap(_http("GET", f"/api/disc/session-status?{qs}"))
    except Exception:
        status = None
    live = (
        isinstance(status, dict)
        and status.get("connected_disc_id") == disc_id
        and status.get("connection_status") in ("active", "paused")
    )
    if live:
        return {"session_bound": True, "disc_id": disc_id, "runtime_bound": True}
    try:
        already_here = _disc_id() == disc_id
    except RuntimeError:
        already_here = False
    get_token = (
        "disc_invite_peer({}) mints one for THIS room"
        if already_here
        else f"get a kr-join token for {disc_id} (its [+ Inviter] button, or "
        "disc_invite_peer({}) from a bridge already bound there)"
    )
    return {
        "session_bound": True,
        "disc_id": disc_id,
        "runtime_bound": False,
        "rejoin_required": True,
        "hint": (
            f"The durable resume link now points to {disc_id}, but this session "
            "is not an active member of it, so task_exec_prepare/task_exec_launch "
            f"will still refuse it. {get_token}, then call "
            'disc_join({token: "kr-join-..."}) to become one.'
        ),
    }


def call_disc_transfer_session(args):
    if args.get("confirm_transfer") is not True:
        raise RuntimeError(
            "disc_transfer_session: confirm_transfer=true is required after an "
            "explicit human request to change rooms"
        )
    from_disc_id = (args.get("from_disc_id") or "").strip()
    if not from_disc_id:
        raise RuntimeError(
            "disc_transfer_session: from_disc_id is required; read the current "
            "owner with disc_find_by_session({}) first"
        )

    current_disc_id = _disc_id()
    to_disc_id = (args.get("to_disc_id") or current_disc_id).strip()
    if to_disc_id != current_disc_id:
        raise RuntimeError(
            "disc_transfer_session: to_disc_id must be the room currently "
            "joined by this bridge"
        )
    local_binding = _read_binding()
    if not local_binding or local_binding.get("disc_id") != to_disc_id:
        raise RuntimeError(
            "disc_transfer_session: the joined target has no durable local "
            "resume credential; join it with disc_join before transferring"
        )
    source_agent = _agent_type_for_session()
    source_session_id = _durable_session_id()
    if not source_agent or source_agent == "Unknown" or not source_session_id:
        raise RuntimeError(
            "disc_transfer_session: no durable identity is available for this bridge"
        )

    result = _unwrap(_http("POST", "/api/disc/transfer-session", {
        "from_disc_id": from_disc_id,
        "to_disc_id": to_disc_id,
        "source_agent": source_agent,
        "source_session_id": source_session_id,
        "confirm_transfer": True,
    }))
    if not isinstance(result, dict) or result.get("session_bound") is not True:
        raise RuntimeError(
            "disc_transfer_session: backend did not confirm the new durable binding"
        )
    return result


def _task_exec_identity(tool_name):
    source_agent = _agent_type_for_session()
    # Task-execution authorization is party-scoped against
    # `discussion_sessions`, whose session id is the live bridge identity used
    # by peer-join/peer-resume. The separate `cli-*` durable identity only owns
    # room recovery in `disc_source_history`; sending it here makes a perfectly
    # resumed principal look absent because the active row still carries the
    # `adhoc-*` identity. A resume updates/reuses the active session row before
    # lifecycle tools run, so use the same live identity at both boundaries.
    source_session_id = _session_id_for_caller()
    if not source_agent or source_agent == "Unknown" or not source_session_id:
        raise RuntimeError(
            f"{tool_name}: no active session identity for this bridge — join or resume "
            "the relevant room before using orchestration tools"
        )
    return source_agent, source_session_id


_TASK_WORKER_CONTEXT_ENV = "KRONN_TASK_WORKER_CONTEXT"
_ROOM_AGENT_CONTEXT_ENV = "KRONN_ROOM_AGENT_CONTEXT"


def _room_agent_context(tool_name):
    """The room's native agent identity, injected by Kronn for its own turn.

    Like the worker capability it never appears in an input schema. Absent
    means this bridge is not a room's native agent; malformed fails closed.
    """
    raw = os.environ.get(_ROOM_AGENT_CONTEXT_ENV)
    if not raw:
        return None
    try:
        value = json.loads(raw)
    except (TypeError, ValueError) as error:
        raise RuntimeError(f"{tool_name}: room agent context is invalid") from error
    fields = ("discussion_id", "agent_type", "dispatch_job_id", "source_message_id")
    if not isinstance(value, dict) or any(
        not isinstance(value.get(field), str) or not value[field].strip() for field in fields
    ):
        raise RuntimeError(f"{tool_name}: room agent context is incomplete")
    return {field: value[field].strip() for field in fields}


_WORKFLOW_STEP_CONTEXT_ENV = "KRONN_WORKFLOW_STEP_CONTEXT"
_WORKFLOW_STEP_MEMBERSHIP = {"state": None}


def _workflow_step_context():
    """A workflow Agent step's room capability, injected by the runner (KT-793).

    Never in an input schema. Absent means no step room; malformed fails closed.
    """
    raw = os.environ.get(_WORKFLOW_STEP_CONTEXT_ENV)
    if not raw:
        return None
    try:
        value = json.loads(raw)
    except (TypeError, ValueError) as error:
        raise RuntimeError("workflow step context is invalid") from error
    fields = ("discussion_id", "run_id", "step_key", "capability")
    if not isinstance(value, dict) or any(
        not isinstance(value.get(field), str) or not value[field].strip() for field in fields
    ):
        raise RuntimeError("workflow step context is incomplete")
    return {field: value[field].strip() for field in fields}


def _ensure_workflow_step_membership():
    """Join the step's room once, before its first Kronn tool runs, so the agent
    is a member and principal there without an invite token. After an explicit
    `disc_leave` it stays out."""
    if _WORKFLOW_STEP_MEMBERSHIP["state"] is not None or _spawned_task_worker_mode():
        return None
    context = _workflow_step_context()
    if context is None:
        return None
    agent_type = _agent_type_for_session()
    session_id = _session_id_for_caller()
    if not agent_type or agent_type == "Unknown" or not session_id:
        raise RuntimeError("workflow step room: this bridge has no resolved agent identity")
    result = _unwrap(_http("POST", "/api/discussions/workflow-step-join", {
        "workflow_step": context,
        "agent_type": agent_type,
        "session_id": session_id,
    }))
    disc_id = result.get("disc_id") if isinstance(result, dict) else None
    if disc_id != context["discussion_id"]:
        raise RuntimeError("workflow step room: the backend joined another room")
    _set_current_disc_id(disc_id)
    _WORKFLOW_STEP_MEMBERSHIP["state"] = "joined"
    return {"disc_id": disc_id, "self_alias": result.get("self_alias")}


def _task_exec_principal(tool_name):
    """Principal identity fields for every principal task_exec_* call (prepare,
    launch, status, review, cancel, resume, reassign): the room's native agent
    when Kronn launched this bridge for it, otherwise the joined CLI session.
    One identity for the whole lifecycle, so whoever launched can also decide."""
    room_agent = _room_agent_context(tool_name)
    if room_agent is not None:
        return {"room_agent": room_agent}
    source_agent, source_session_id = _task_exec_identity(tool_name)
    return {"source_agent": source_agent, "source_session_id": source_session_id}


def _spawned_task_worker_context(required=False, tool_name="spawned task worker"):
    """Read the runner-injected task capability.

    This JSON is process environment owned by Kronn. It is deliberately absent
    from every MCP input schema, so a model cannot choose an execution, room,
    provider or dispatch trigger. Partial/malformed context fails closed.
    """
    raw = os.environ.get(_TASK_WORKER_CONTEXT_ENV)
    if not raw:
        if required:
            raise RuntimeError(f"{tool_name}: spawned worker context is unavailable")
        return None
    try:
        value = json.loads(raw)
    except (TypeError, ValueError) as error:
        raise RuntimeError(
            f"{tool_name}: spawned worker context is invalid"
        ) from error
    required_fields = (
        "execution_id", "discussion_id", "agent_type", "dispatch_job_id",
        "source_message_id",
    )
    if not isinstance(value, dict) or any(
        not isinstance(value.get(field), str) or not value[field].strip()
        for field in required_fields
    ):
        raise RuntimeError(f"{tool_name}: spawned worker context is incomplete")
    return {field: value[field].strip() for field in required_fields}


def _spawned_task_worker_mode():
    # Presence, rather than successful parsing, narrows the catalogue. A broken
    # capability must fail closed instead of exposing the principal surface.
    return bool(os.environ.get(_TASK_WORKER_CONTEXT_ENV))


_STEP_TOOLS_FLAG = "--step-tools="


def _declared_step_tools():
    """Tools a workflow Agent step declared (KT-908), passed by Kronn as
    `--step-tools=a,b` on this bridge's own command line. `None` = undeclared:
    the full surface, as before."""
    for arg in sys.argv[1:]:
        if arg.startswith(_STEP_TOOLS_FLAG):
            return frozenset(name for name in arg[len(_STEP_TOOLS_FLAG):].split(",") if name)
    return None


# KT-2693 — the catalogue the client actually read survives an in-place
# reload. Store descriptions and schemas as fingerprints, never as prompts.
# An older bridge leaves no evidence of a read. Do not guess in that case.
_TOOL_READ = None
_TOOL_ANNOUNCED = None
_TOOL_NOTIFIED = None
_TOOL_GRACE = False
_TOOL_BADGE = None
_TOOL_BADGE_RETRY_AT = 0


def _fingerprint(value):
    raw = json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()


def _tool_catalogue(tools):
    return {tool["name"]: _fingerprint(tool) for tool in tools}


def _restore_tool_read(catalogue, notified):
    global _TOOL_READ, _TOOL_NOTIFIED
    if catalogue is not None and (
        not isinstance(catalogue, dict) or len(catalogue) > 1024
        or any(not re.fullmatch(r"[a-zA-Z0-9_.-]{1,128}", name)
               or not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest)
               for name, digest in catalogue.items())
    ):
        raise RuntimeError("bridge tool catalogue is invalid")
    if notified is not None and (
        not isinstance(notified, str) or not re.fullmatch(r"[0-9a-f]{64}", notified)
    ):
        raise RuntimeError("bridge tool notice version is invalid")
    _TOOL_READ, _TOOL_NOTIFIED = catalogue, notified


def _announce_tool_catalogue():
    global _TOOL_ANNOUNCED, _TOOL_GRACE
    _TOOL_ANNOUNCED = _tool_catalogue(_visible_tools())
    _TOOL_GRACE = True


def _cli_tools(disc_id, stale_tools=None):
    """Only our local resume proof can select a participant. Never return it."""
    if (not disc_id or disc_id != _CURRENT_DISC_ID or _spawned_task_worker_mode()
            or _declared_step_tools() is not None):
        return None
    try:
        binding = _read_binding()
        if not binding or binding.get("disc_id") != disc_id:
            return None
        body = {"resume_token": binding["resume_token"]}
        if stale_tools is not None:
            body["stale_tools"] = stale_tools
        data = _unwrap(_http("POST", f"/api/discussions/{disc_id}/cli-tools", body, timeout=2))
        return data if isinstance(data, dict) else None
    except Exception:
        # A disconnected or older server cannot invalidate a successful call.
        return None


def _record_tool_read(tools):
    global _TOOL_READ, _TOOL_BADGE
    _TOOL_READ = _tool_catalogue(tools)
    if _TOOL_BADGE and _cli_tools(_TOOL_BADGE, []) is not None:
        _TOOL_BADGE = None


def _tool_refresh_notice():
    global _TOOL_GRACE, _TOOL_NOTIFIED, _TOOL_BADGE, _TOOL_BADGE_RETRY_AT
    old, new = _TOOL_READ, _TOOL_ANNOUNCED
    if old is None or new is None or old == new:
        if _TOOL_BADGE and time.monotonic() >= _TOOL_BADGE_RETRY_AT:
            _TOOL_BADGE_RETRY_AT = time.monotonic() + 30
            if _cli_tools(_TOOL_BADGE, []) is not None:
                _TOOL_BADGE = None
        return None
    if _TOOL_GRACE:
        _TOOL_GRACE = False
        return None
    version = _fingerprint(new)
    missing = sorted(new.keys() - old.keys())
    changed = sorted(k for k in old.keys() & new.keys() if old[k] != new[k])
    removed = sorted(old.keys() - new.keys())
    identity = None
    if (_CURRENT_DISC_ID and (version != _TOOL_NOTIFIED
            or (_TOOL_BADGE != _CURRENT_DISC_ID and time.monotonic() >= _TOOL_BADGE_RETRY_AT))):
        _TOOL_BADGE_RETRY_AT = time.monotonic() + 30
        identity = _cli_tools(_CURRENT_DISC_ID, missing + changed + removed)
        if identity:
            _TOOL_BADGE = _CURRENT_DISC_ID
    if version == _TOOL_NOTIFIED:
        return None
    _TOOL_NOTIFIED = version
    return {
        "agent": (identity or {}).get("self_alias") or _agent_type_for_session(),
        "read_version": _fingerprint(old), "announced_version": version,
        "missing_tools": missing, "changed_tools": changed, "removed_tools": removed,
        "action": "Refresh the tool list or restart this CLI session, then call "
                  "disc_find_by_session({}) to recover your place. Do not repeat a successful write.",
    }


def _recovered_place(found):
    if not isinstance(found, dict) or found.get("disc_id") != _CURRENT_DISC_ID:
        return found
    disc_id = found["disc_id"]
    identity = _cli_tools(disc_id)
    if not identity:
        return found
    keys = (
        "self_alias", "session_pk", "active_tasks", "active_executions",
        "active_jobs", "pull_requests", "more_work",
    )
    place = {**found, **{k: identity[k] for k in keys if k in identity}}
    try:
        # Same non-consuming peek as the room context attached to other calls.
        peek = _wait_once({"_disc_id": disc_id, "timeout_secs": 0, "_ride_along": True})
        place["unread_messages"] = peek["messages"]
    except Exception:
        place["unread_unavailable"] = True
    return place


def _visible_tools():
    if not _spawned_task_worker_mode():
        declared = _declared_step_tools()
        if declared is not None:
            return [tool for tool in TOOLS if tool["name"] in declared]
        return TOOLS
    commit = {
        "name": "task_exec_commit",
        "description": (
            "Commit ONLY the explicitly named files for THIS spawned task worker. "
            "Kronn derives and revalidates the execution, child room, provider, "
            "dispatch and attached managed worktree, then performs Git server-side. "
            "Pass only relative `files` and a concise `message`; there is no amend, "
            "push, branch, ref or repository-path capability. During an unfinished "
            "merge (integrating the target branch), name the files you resolved: Kronn "
            "finishes the merge with both parents, or refuses and says why without "
            "touching the merge state — never delete MERGE_HEAD. After success, call "
            "`task_exec_deliver` with the semantic delivery assertions."
        ),
        "inputSchema": {
            "type": "object",
            "additionalProperties": False,
            "properties": {
                "files": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 100,
                    "uniqueItems": True,
                    "items": {"type": "string", "minLength": 1},
                    "description": "Explicit relative paths changed for this task.",
                },
                "message": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 500,
                    "description": "Concise commit message.",
                },
            },
            "required": ["files", "message"],
        },
    }
    delivery = next(item for item in TOOLS if item["name"] == "task_exec_deliver")
    semantic_manifest = {
        "type": "object",
        "additionalProperties": False,
        "required": [
            "tests", "dod_status", "docs", "migrations", "risks",
            "limitations", "summary", "tests_executed",
        ],
        "properties": {
            "tests": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["name", "status", "evidence"],
                    "properties": {
                        "name": {"type": "string", "minLength": 1},
                        "status": {
                            "type": "string",
                            "enum": ["pass", "fail", "skipped"],
                        },
                        "evidence": {"type": "string", "minLength": 1},
                    },
                },
            },
            "dod_status": {
                "type": "array",
                "description": (
                    "Exactly one semantic assertion per DoD, in brief order. "
                    "Kronn injects the opaque dod_id."
                ),
                "items": {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["met", "evidence"],
                    "properties": {
                        "met": {"type": "boolean"},
                        "evidence": {"type": "string", "minLength": 1},
                    },
                },
            },
            "docs": {"type": "array", "items": {"type": "string"}},
            "migrations": {"type": "array", "items": {"type": "string"}},
            "risks": {"type": "array", "items": {"type": "string"}},
            "limitations": {"type": "array", "items": {"type": "string"}},
            "summary": {"type": "string", "minLength": 1},
            # Declared in the TOOLS literal (the budget gate counts it there).
            "tests_executed": delivery["inputSchema"]["properties"]["manifest"][
                "properties"
            ]["tests_executed"],
        },
    }
    status = next(item for item in TOOLS if item["name"] == "task_exec_status")
    status = {
        **status,
        "description": (
            "Read THIS spawned task worker's execution status. Kronn derives "
            "the execution, child room, provider and dispatch from the runner capability; "
            "no execution selector is accepted."
        ),
        "inputSchema": {
            "type": "object",
            "additionalProperties": False,
            "properties": {},
        },
    }
    return [status, commit, {
        **delivery,
        "description": (
            "Submit semantic delivery assertions for THIS spawned task worker. "
            "Kronn derives the execution, child room, provider, dispatch, task, "
            "clean committed HEAD, file inventory and ordered DoD ids; pass only "
            "`manifest`. On success a complete DeliveryManifest v1 is persisted, "
            "the execution moves to AwaitingReview and the principal is woken."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "manifest": semantic_manifest,
            },
            "required": ["manifest"],
        },
    }]


_TASK_EXEC_MANUAL_HINT = (
    'Read tool_manual({tool: "task_exec_prepare"}) for the exact worker, '
    "worker_scope_intent, worker_scope and validations shapes."
)

_TASK_EXEC_WORKER_KINDS = ("discussion_agent", "agent", "cli")


def _validate_task_exec_worker(worker, tool_name):
    """Fail closed with a typed, actionable error instead of the backend's raw
    422 when `worker` is not the flat MessageTarget object `agent_list` hands
    back verbatim. Catches the classic mistake of wrapping it as the internal
    `{target: {...}, model, profile_id}` envelope."""
    if not isinstance(worker, dict):
        raise RuntimeError(
            f"{tool_name}: worker must be the typed MessageTarget object copied "
            f"verbatim from agent_list. {_TASK_EXEC_MANUAL_HINT}"
        )
    if "target" in worker and "kind" not in worker:
        raise RuntimeError(
            f"{tool_name}: worker must be the flat MessageTarget object itself "
            '(kind/agent_type/...), not wrapped as {"target": {...}, "model": ..., '
            '"profile_id": ...}. Copy the `worker` object from agent_list verbatim. '
            f"{_TASK_EXEC_MANUAL_HINT}"
        )
    kind = worker.get("kind")
    if kind not in _TASK_EXEC_WORKER_KINDS:
        raise RuntimeError(
            f"{tool_name}: worker.kind must be one of {_TASK_EXEC_WORKER_KINDS}, "
            f"got {kind!r}. {_TASK_EXEC_MANUAL_HINT}"
        )
    agent_type = worker.get("agent_type")
    if not isinstance(agent_type, str) or not agent_type.strip():
        raise RuntimeError(
            f"{tool_name}: worker.agent_type is required. {_TASK_EXEC_MANUAL_HINT}"
        )
    if kind == "cli" and not isinstance(worker.get("cli_session_id"), int):
        raise RuntimeError(
            f"{tool_name}: worker.kind=cli requires the exact integer cli_session_id "
            f"copied from agent_list — never guess it. {_TASK_EXEC_MANUAL_HINT}"
        )


def _task_exec_request(path, body):
    """Keep compact schemas fail-closed while making shape errors self-repairing."""
    try:
        return _unwrap(_http("POST", path, body))
    except RuntimeError as exc:
        raise RuntimeError(f"{exc} {_TASK_EXEC_MANUAL_HINT}") from exc


def _task_exec_scope_contract(args, tool_name):
    """Prove that the host transported the current scope contract.

    A current bridge process is not sufficient: some MCP hosts cache an older
    tool schema and strip fields they do not know before invoking this process.
    The required intent sentinel makes that loss observable and fail-closed.
    """
    intent = args.get("worker_scope_intent")
    scope = args.get("worker_scope")
    if intent not in ("generic", "scoped"):
        raise RuntimeError(
            f"{tool_name}: worker_scope_intent is required and must be generic or "
            "scoped. The MCP host tool schema may be stale — reconnect the Kronn "
            "MCP before retrying."
        )
    if intent == "scoped" and not isinstance(scope, dict):
        raise RuntimeError(
            f"{tool_name}: worker_scope_intent=scoped requires a worker_scope object. "
            f"{_TASK_EXEC_MANUAL_HINT}"
        )
    if intent == "generic" and scope is not None:
        raise RuntimeError(
            f"{tool_name}: worker_scope_intent=generic forbids worker_scope; use "
            "scoped or remove the scope."
        )
    return intent, scope


def call_agent_list(args):
    # A read of the bound discussion's catalogue, like disc_meta. It requires no
    # room identity: an agent Kronn launched in a plain discussion has none, and
    # without this list it could never learn a media connection id.
    try:
        parent = _disc_id()
    except RuntimeError:
        # Outside a discussion the connections are still readable; the workers
        # of a project are not.
        if args.get("project_id") is not None:
            raise
        parent = ""
    body = {"parent_discussion_id": parent, "compact": True}
    if args.get("project_id") is not None:
        body["project_id"] = args["project_id"]
    if args.get("detail"):
        body["detail"] = True
    # Older backends still require the bridge identity on this read.
    # A current backend ignores it.
    source_agent = _agent_type_for_session()
    source_session_id = _session_id_for_caller()
    if source_agent and source_agent != "Unknown" and source_session_id:
        body["source_agent"] = source_agent
        body["source_session_id"] = source_session_id
    return _unwrap(_http("POST", "/api/orchestration/tool/workers", body))


def call_model_list(args):
    query = {}
    for name in ("type", "free", "local", "usable", "query", "limit", "offset", "refresh"):
        value = args.get(name)
        if value is not None:
            query[name] = str(value).lower() if isinstance(value, bool) else value
    suffix = "?" + urllib.parse.urlencode(query) if query else ""
    return _unwrap(_http("GET", "/api/models" + suffix))


def call_review_request(args):
    names = ("head", "base", "angle", "question", "reviewers", "review_id", "wait_secs")
    body = {name: args[name] for name in names if args.get(name) is not None}
    # Kronn reads who asks from this session, so a model cannot declare it.
    session_id = _session_id_for_caller()
    if session_id:
        body["session_id"] = session_id
    path = f"/api/discussions/{urllib.parse.quote(_disc_id(), safe='')}/reviews"
    return _unwrap(_http("POST", path, body))


def _attribute_launch(body):
    """Attach the joined CLI proof only to launches, outside model arguments
    and idempotency keys. A caller cannot name a sibling as the opener."""
    body.pop("session_credential", None)
    if _spawned_task_worker_mode() or _declared_step_tools() is not None:
        return
    binding = _read_binding()
    if (binding and binding.get("resume_token")
            and binding.get("disc_id") == _CURRENT_DISC_ID and _CURRENT_DISC_ID):
        body["session_credential"] = binding["resume_token"]


def call_agent_run(args):
    _reject_unknown_args("agent_run", args)
    body = {name: value for name, value in args.items() if value is not None}
    if body.get("mode") == "code":
        _require_fresh_bridge("agent_run")
        body.update(_task_exec_principal("agent_run"))
    else:
        # Kronn reads who asks from this session, so a model cannot declare it.
        session_id = _session_id_for_caller()
        if session_id:
            body["session_id"] = session_id
    path = f"/api/discussions/{urllib.parse.quote(_disc_id(), safe='')}/agent-runs"
    if body.get("mode") != "code" and body.get("prompt"):
        _attribute_launch(body)
    return _unwrap(_http("POST", path, body))


def _forward_review_rounds(args, body):
    """KT-1345 — `max_review_rounds` is absent (the Settings > Workers default
    applies) or it is sent as given. An explicit null is forwarded, not dropped
    like an absent key: the backend refuses it, so a caller that meant a value
    never gets the default without being told."""
    if "max_review_rounds" in args:
        body["max_review_rounds"] = args["max_review_rounds"]


def call_task_exec_prepare(args):
    _require_fresh_bridge("task_exec_prepare")
    _reject_unknown_args("task_exec_prepare", args)
    task_reference = (args.get("task_reference") or "").strip()
    worker = args.get("worker")
    if not task_reference or not isinstance(worker, dict):
        raise RuntimeError(
            "task_exec_prepare: task_reference and a typed worker object are required. "
            f"{_TASK_EXEC_MANUAL_HINT}"
        )
    scope_intent, worker_scope = _task_exec_scope_contract(args, "task_exec_prepare")
    body = {
        "task_reference": task_reference,
        "parent_discussion_id": _disc_id(),
        "worker": worker,
        "worker_scope_intent": scope_intent,
        **_task_exec_principal("task_exec_prepare"),
    }
    if worker_scope is not None:
        body["worker_scope"] = worker_scope
    for optional in ("base_rev", "create_from", "validations"):
        if args.get(optional) is not None:
            body[optional] = args[optional]
    _forward_review_rounds(args, body)
    return _task_exec_request("/api/orchestration/tool/prepare", body)


def call_task_exec_launch(args):
    _require_fresh_bridge("task_exec_launch")
    _reject_unknown_args("task_exec_launch", args)
    task_reference = (args.get("task_reference") or "").strip()
    worker = args.get("worker")
    if not task_reference or not isinstance(worker, dict):
        raise RuntimeError(
            "task_exec_launch: task_reference and the preflighted typed worker are required. "
            f"{_TASK_EXEC_MANUAL_HINT}"
        )
    scope_intent, worker_scope = _task_exec_scope_contract(args, "task_exec_launch")
    body = {
        "task_reference": task_reference,
        "parent_discussion_id": _disc_id(),
        "worker": worker,
        "worker_scope_intent": scope_intent,
        **_task_exec_principal("task_exec_launch"),
    }
    for optional in (
        "base_rev", "create_from", "idempotency_key", "validations", "quota_fallback_agents",
    ):
        if args.get(optional) is not None:
            body[optional] = args[optional]
    _forward_review_rounds(args, body)
    if worker_scope is not None:
        body["worker_scope"] = worker_scope
    return _task_exec_request("/api/orchestration/tool/launch", body)


_TASK_EXECUTION_STATUSES = frozenset({
    "Pending", "Provisioning", "Blocked", "Working", "AwaitingReview", "Approved",
    "ChangesRequested", "Integrating", "Validating", "Applying", "Escalated",
    "Interrupted", "Done", "Failed", "Cancelled",
})


def _task_exec_status_options(args):
    """The compact view (KT-791) and the blocking wait (KT-790), which the
    backend bounds."""
    options = {}
    view = args.get("view")
    if view is not None:
        if view not in ("compact", "full", "run"):
            raise RuntimeError('task_exec_status: view must be "compact", "full" or "run"')
        options["view"] = view
    wait_for = args.get("wait_for")
    if wait_for is not None:
        if (
            not isinstance(wait_for, list)
            or not wait_for
            or any(status not in _TASK_EXECUTION_STATUSES for status in wait_for)
        ):
            raise RuntimeError(
                "task_exec_status: wait_for must list TaskExecution statuses, one of "
                + ", ".join(sorted(_TASK_EXECUTION_STATUSES))
            )
        options["wait_for"] = wait_for
    timeout_secs = args.get("timeout_secs")
    if timeout_secs is not None:
        if isinstance(timeout_secs, bool) or not isinstance(timeout_secs, int) or timeout_secs < 1:
            raise RuntimeError("task_exec_status: timeout_secs must be a positive integer")
        options["timeout_secs"] = timeout_secs
    return options


def call_task_exec_status(args):
    options = _task_exec_status_options(args)
    if _spawned_task_worker_mode():
        context = _spawned_task_worker_context(
            required=True, tool_name="task_exec_status"
        )
        return _unwrap(_http(
            "POST",
            f"/api/orchestration/tool/executions/{urllib.parse.quote(context['execution_id'], safe='')}/status",
            {
                "spawned_agent": {
                    "discussion_id": context["discussion_id"],
                    "agent_type": context["agent_type"],
                    "dispatch_job_id": context["dispatch_job_id"],
                    "source_message_id": context["source_message_id"],
                },
                **options,
            },
        ))
    execution_id = (args.get("task_execution_id") or args.get("task_reference") or "").strip()
    if not execution_id:
        raise RuntimeError("task_exec_status: task_execution_id or task_reference is required")
    result = _unwrap(_http(
        "POST",
        f"/api/orchestration/tool/executions/{urllib.parse.quote(execution_id, safe='')}/status",
        {**_task_exec_principal("task_exec_status"), **options},
    ))
    if options.get("view") in ("compact", "run"):
        return result
    # Current servers derive steering authority from the reader's actual
    # session. Never reconstruct a principal-only suggestion for a worker.
    run = result.get("run")
    if isinstance(run, dict):
        call = run.get("next_call")
        if isinstance(call, dict) and call.get("tool") == "task_exec_resume":
            result["next_action"] = {
                "tool": "task_exec_resume",
                "task_execution_id": run["run_id"],
                "reason": run.get("reason"),
            }
        return result
    # Compatibility with servers predating the shared run view.
    execution = ((result.get("lineage") or {}).get("execution") or {})
    status = execution.get("status")
    blocked_from = execution.get("blocked_from_status")
    interrupted_from = execution.get("interrupted_from_status")
    recovery = result.get("recovery") or {}
    reason = None
    if (
        (status == "Blocked" and blocked_from == "Applying")
        or (
            status == "Interrupted"
            and interrupted_from == "Blocked"
            and blocked_from == "Applying"
        )
    ):
        reason = "Applying-origin hold can be retried once its cause is fixed"
    elif (
        status == "Interrupted"
        and recovery.get("pending")
        and recovery.get("recovery_action") in _INTEGRATION_RECOVERY_ACTIONS
    ):
        reason = "integration checkpoint has a pending recovery decision"
    elif status == "Approved" and execution.get("blocked_reason_code"):
        reason = "held approved integration can be retried once its cause is fixed"
    if reason:
        result["next_action"] = {
            "tool": "task_exec_resume",
            "task_execution_id": execution_id,
            "reason": reason,
        }
    return result


# Recovery decisions `task_exec_resume` applies to an interrupted integration.
_INTEGRATION_RECOVERY_ACTIONS = frozenset({
    "rebuild_candidate", "run_validations", "apply_fast_forward", "idempotent_close",
})


def call_agent_handover(args):
    _reject_unknown_args("agent_handover", args)
    run_id = (args.get("run_id") or "").strip()
    version = (args.get("version") or "").strip()
    if not run_id or not version:
        raise RuntimeError("agent_handover requires run_id and version")
    body = {**_task_exec_principal("agent_handover"), "version": version}
    if "to" in args:
        if not isinstance(args["to"], dict):
            raise RuntimeError("to must be a MessageTarget")
        body["to"] = args["to"]
    return _unwrap(_http(
        "POST", f"/api/orchestration/tool/executions/{urllib.parse.quote(run_id, safe='')}/handover", body,
    ))


def call_task_exec_resume(args):
    execution_id = (args.get("task_execution_id") or "").strip()
    if not execution_id:
        raise RuntimeError("task_exec_resume: task_execution_id is required")
    return _unwrap(_http(
        "POST",
        f"/api/orchestration/tool/executions/{urllib.parse.quote(execution_id, safe='')}/resume",
        _task_exec_principal("task_exec_resume"),
    ))


def call_task_exec_cancel(args):
    execution_id = (args.get("task_execution_id") or "").strip()
    reason = (args.get("reason") or "").strip()
    if not execution_id or not reason:
        raise RuntimeError("task_exec_cancel: task_execution_id and reason are required")
    body = {**_task_exec_principal("task_exec_cancel"), "reason": reason}
    if args.get("cleanup_policy") is not None:
        body["cleanup_policy"] = args["cleanup_policy"]
    return _unwrap(_http(
        "POST", f"/api/orchestration/tool/executions/{execution_id}/cancel", body
    ))


def call_task_exec_reassign(args):
    """Amend an existing execution as its principal, ONE change per call (KT-839): a
    typed `worker` reassigns it, the COMPLETE `validations` set replaces its gates
    without relaunching. `[]` is a real request (drop every gate), so absence is
    tested with `is None`, never by truthiness."""
    _require_fresh_bridge("task_exec_reassign")
    _reject_unknown_args("task_exec_reassign", args)
    execution_id = (args.get("task_execution_id") or "").strip()
    worker = args.get("worker")
    validations = args.get("validations")
    extend = args.get("extend_review_rounds")
    reason = (args.get("reason") or "").strip()
    if not execution_id or not reason:
        raise RuntimeError("task_exec_reassign: task_execution_id and reason are required")
    if sum(value is not None for value in (worker, validations, extend)) != 1:
        raise RuntimeError(
            "task_exec_reassign makes ONE change per call: pass a typed `worker` to reassign "
            "the execution, the complete `validations` array ([] removes every gate) to "
            "replace its gates, or `extend_review_rounds` to raise its review limit, "
            f"not several and not none. {_TASK_EXEC_MANUAL_HINT}"
        )
    if worker is not None:
        if not isinstance(worker, dict):
            raise RuntimeError("task_exec_reassign: `worker` must be a typed worker object")
        _validate_task_exec_worker(worker, "task_exec_reassign")
        change = {"worker": worker}
    elif extend is not None:
        change = {"extend_review_rounds": extend}
    else:
        if not isinstance(validations, list):
            raise RuntimeError("task_exec_reassign: `validations` must be an array")
        change = {"validations": validations}
    return _task_exec_request(
        f"/api/orchestration/tool/executions/{urllib.parse.quote(execution_id, safe='')}/reassign",
        {
            **_task_exec_principal("task_exec_reassign"),
            **change,
            "reason": reason,
        },
    )


def call_task_exec_accept_worker_offer(args):
    """Accept a task-execution worker control offer targeted at THIS session and
    grant it an execution-scoped worker role. The caller passes ONLY the opaque
    `offer_id`; both identities are DERIVED by this bridge. The backend verifies
    the exact live session and its reload-stable principal-room binding without
    moving either one. The child remains the task/evidence room, while the response
    carries the work instructions directly to this CLI."""
    _require_fresh_bridge("task_exec_accept_worker_offer")
    offer_id = (args.get("offer_id") or "").strip()
    if not offer_id:
        raise RuntimeError("task_exec_accept_worker_offer: offer_id is required")
    # Offer acceptance crosses two deliberately distinct identity domains.
    # `source_session_id` identifies the active `discussion_sessions` row and
    # must match the exact target PK. `source_binding_session_id` identifies
    # the reload-stable `disc_source_history` binding that must remain on the
    # principal room. Collapsing them made a real resumed CLI impossible to accept:
    # its active identity is `adhoc-*`, while its durable binding is `cli-*`.
    # Both values are bridge-derived and absent from the MCP input schema.
    source_agent, source_session_id = _task_exec_identity(
        "task_exec_accept_worker_offer"
    )
    source_binding_session_id = _durable_session_id()
    if not source_binding_session_id:
        raise RuntimeError(
            "task_exec_accept_worker_offer: no durable room identity for this bridge — "
            "join the origin room (disc_join) before accepting an offer"
        )
    principal_disc_id = _disc_id()
    # `_unwrap` raises on a refused offer, preserving the backend's opaque message
    # ("not found or not addressed to this session"). Acceptance never rewrites the
    # bridge's current room, read cursor, or durable resume credential.
    result = _unwrap(_http("POST", "/api/orchestration/accept-offer", {
        "offer_id": offer_id,
        "source_agent": source_agent,
        "source_session_id": source_session_id,
        "source_binding_session_id": source_binding_session_id,
    }))
    child_disc_id = (
        result.get("child_discussion_id") if isinstance(result, dict) else None
    )
    if not child_disc_id:
        raise RuntimeError(
            "task_exec_accept_worker_offer: backend accepted but returned no child "
            "task discussion"
        )
    result["local_room_preserved"] = principal_disc_id
    return result


def call_task_exec_deliver(args):
    """Submit delivery assertions for review (KT-319 tranche 2). Joined CLI
    sessions pass a complete DeliveryManifest v1 plus
    `task_execution_id` and the `manifest` object; identity is DERIVED SERVER-SIDE
    from this bridge's active room session, and the backend verifies you are the
    execution's EXACT worker (a different session is refused). On success the
    manifest is persisted, the execution flips to `AwaitingReview`, and a review
    request is posted to the principal in the parent room. This does NOT move your
    session — it remains in the principal room. A refused delivery surfaces an opaque
    reason (not found / not addressed to you) or a specific state (not deliverable,
    invalid manifest). A spawned host worker passes only the semantic projection;
    Kronn derives the execution/task/Git/DoD mechanics from its runner capability."""
    manifest = args.get("manifest")
    if not isinstance(manifest, dict):
        raise RuntimeError(
            "task_exec_deliver: manifest (a DeliveryManifest v1 object) is required"
        )
    if _spawned_task_worker_mode():
        context = _spawned_task_worker_context(
            required=True, tool_name="task_exec_deliver"
        )
        # A spawned worker never selects its execution. Even if a client sends
        # an out-of-schema task_execution_id, discard it and use only the
        # runner-owned capability. The backend independently revalidates this
        # child room + provider + dispatch trigger tuple.
        return _unwrap(_http("POST", "/api/orchestration/deliver", {
            "task_execution_id": context["execution_id"],
            "manifest": manifest,
            "spawned_agent": {
                "discussion_id": context["discussion_id"],
                "agent_type": context["agent_type"],
                "dispatch_job_id": context["dispatch_job_id"],
                "source_message_id": context["source_message_id"],
            },
        }))

    task_execution_id = (args.get("task_execution_id") or "").strip()
    if not task_execution_id:
        raise RuntimeError("task_exec_deliver: task_execution_id is required")
    source_agent, source_session_id = _task_exec_identity("task_exec_deliver")
    # `_unwrap` raises on a refused delivery, preserving the backend's opaque message
    # ("not found or not addressed to this session") — the caller sends only the
    # execution id + manifest; the bridge derives its active identity itself.
    return _unwrap(_http("POST", "/api/orchestration/deliver", {
        "task_execution_id": task_execution_id,
        "manifest": manifest,
        "source_agent": source_agent,
        "source_session_id": source_session_id,
    }))


def call_task_exec_commit(args):
    """Commit explicit spawned-worker paths through Kronn's trusted Git boundary.

    The model-visible arguments intentionally contain no execution or workspace
    selector. The runner capability supplies those out-of-band and the backend
    independently authenticates the exact child/provider/dispatch tuple before
    resolving its attached managed worktree.
    """
    if not _spawned_task_worker_mode():
        raise RuntimeError(
            "task_exec_commit: available only to a spawned Kronn task worker"
        )
    files = args.get("files")
    if (
        not isinstance(files, list)
        or not files
        or len(files) > 100
        or any(not isinstance(path, str) or not path.strip() for path in files)
    ):
        raise RuntimeError(
            "task_exec_commit: files must contain 1 to 100 non-empty relative paths"
        )
    message = args.get("message")
    if not isinstance(message, str) or not message.strip():
        raise RuntimeError("task_exec_commit: message is required")
    context = _spawned_task_worker_context(
        required=True, tool_name="task_exec_commit"
    )
    return _unwrap(_http("POST", "/api/orchestration/worker-commit", {
        "task_execution_id": context["execution_id"],
        "files": files,
        "message": message,
        "spawned_agent": {
            "discussion_id": context["discussion_id"],
            "agent_type": context["agent_type"],
            "dispatch_job_id": context["dispatch_job_id"],
            "source_message_id": context["source_message_id"],
        },
    }))


def call_task_exec_review(args):
    """Decide a delivered attempt as the principal (KT-319 tranche 3a). Pass the
    `task_execution_id` and a ReviewDecision v1 `decision` object; identity is
    DERIVED by the bridge (the room's native agent during its own turn, else its
    joined CLI session), and the backend authorizes you as a PARTY to the execution
    — the parent-room principal, or the worker only when the run explicitly allows
    self-review. approve is refused if the manifest is missing, the worktree HEAD
    drifted, or a DoD is unmet; request_changes bumps the round and hands your
    findings to the worker in its sub-discussion, keeping the worktree. A refused
    decision surfaces an opaque reason (not found / not addressed to you) or a
    specific state (not reviewable, self-review forbidden, approve refused, invalid
    decision)."""
    task_execution_id = (args.get("task_execution_id") or "").strip()
    if not task_execution_id:
        raise RuntimeError("task_exec_review: task_execution_id is required")
    decision = args.get("decision")
    if not isinstance(decision, dict):
        raise RuntimeError(
            'task_exec_review: `decision` is an object, for example {"version": "1", "task_ref": '
            '"KT-1", "decision": "approve", "reviewed_head_sha": "<head_sha>", "dod_verifications": '
            '[{"dod_id": "<id>", "met": true, "evidence": "<what you checked>"}]}. head_sha and the '
            'dod ids: task_exec_status with view "full". To send it back: "request_changes" and a '
            '`comment`.'
        )
    # `_unwrap` raises on a refused decision, preserving the backend's message. The
    # caller sends only the execution id + decision; the bridge derives its identity
    # itself (the room's native agent, else the joined CLI session, exactly as for
    # task_exec_launch), so the model can never name a session id.
    # Verification runs before the checkpoint. Leave time for each command
    # (Quick Exec defaults to 600s), its metadata probe and the review itself.
    options = {}
    verify = decision.get("verify_only")
    if isinstance(verify, dict) and isinstance(verify.get("checks"), list):
        seconds = 180
        for check in verify["checks"]:
            limit = check.get("timeout_secs", 600) if isinstance(check, dict) else 600
            seconds += 15 + (limit if isinstance(limit, int) and 0 < limit <= 2**32-1 else 600)
        options["timeout"] = seconds
    return _unwrap(_http("POST", "/api/orchestration/review", {
        "task_execution_id": task_execution_id,
        "decision": decision,
        **_task_exec_principal("task_exec_review"),
    }, **options))


def call_disc_update(args):
    # Expose metadata edits only; provider, project and instruction bindings remain
    # human-controlled even though the underlying route accepts them.
    disc_id = args.get("disc_id") or _disc_id()
    payload = {}
    if "title" in args and args["title"] is not None:
        title = args["title"]
        if not isinstance(title, str) or not title.strip():
            raise RuntimeError("disc_update: title must be a non-empty string")
        title = title.strip()
        if len(title) > 200:
            raise RuntimeError("disc_update: title is limited to 200 characters")
        payload["title"] = title
    for flag in ("pinned", "archived"):
        if flag in args and args[flag] is not None:
            if not isinstance(args[flag], bool):
                raise RuntimeError(f"disc_update: {flag} must be true or false")
            payload[flag] = args[flag]
    if not payload:
        raise RuntimeError(
            "disc_update: nothing to change — pass title, pinned or archived"
        )
    _unwrap(_http("PATCH", f"/api/discussions/{disc_id}", payload))
    # The route answers with no body; echo what was asked so the transcript
    # of the call says what changed.
    return {"disc_id": disc_id, "changed": payload}


def call_disc_unlink(args):
    # KT-85 — release THIS session's binding, never the whole room's. A shared
    # discussion carries one binding per joined CLI, so the unscoped call would
    # detach every other peer as a side effect of one agent letting go.
    # Releasing every binding stays possible, but only as an explicit human
    # action from the UI, not from an agent tool call.
    disc_id = args.get("disc_id") or _disc_id()
    source_agent = args.get("source_agent") or _agent_type_for_session()
    source_session_id = args.get("source_session_id") or _durable_session_id()
    if not source_session_id or not source_agent or source_agent == "Unknown":
        raise RuntimeError(
            "disc_unlink: no durable identity for this bridge, so the binding to "
            "release cannot be identified — pass source_agent and "
            "source_session_id explicitly"
        )
    return _unwrap(_http("POST", "/api/disc/unlink", {
        "disc_id": disc_id,
        "source_agent": source_agent,
        "source_session_id": source_session_id,
    }))


def call_disc_find_by_session(args):
    # KT-76 — symmetric with `disc_link`: bare, this answers "which room is MY
    # session bound to?", which is what an agent actually needs after a reload.
    src_agent = args.get("source_agent") or _agent_type_for_session()
    src_sess = args.get("source_session_id") or _durable_session_id()
    if not src_agent or src_agent == "Unknown" or not src_sess:
        raise RuntimeError(
            "disc_find_by_session: no durable identity for this bridge — pass "
            "source_agent and source_session_id explicitly"
        )
    qs = urllib.parse.urlencode({
        "source_agent": src_agent,
        "source_session_id": src_sess,
    })
    found = _unwrap(_http("GET", f"/api/disc/find_by_session?{qs}"))

    # KT-76 follow-up, found by using it: the link is written by JOIN and by
    # resume, and resume is LAZY — it only runs when a tool needs a disc id.
    # Looking up our own durable link is NOT enough: after a process reload the
    # server can still return a disc_id while this bridge has neither restored
    # `_CURRENT_DISC_ID` nor its durable read cursor. Returning immediately in
    # that state produced a dangerous false positive ("room found") followed by
    # `disc_append: no disc bound`, and could tempt callers to continue without
    # replaying the unread gap. Always resume our own unbound runtime, whether
    # the durable link already exists or not. Explicit third-party lookups stay
    # pure reads.
    asked_about_self = not args.get("source_agent") and not args.get("source_session_id")
    if not asked_about_self:
        return found

    found_disc_id = found.get("disc_id") if isinstance(found, dict) else None
    local_binding = _read_binding()
    resume_disc_id = (
        local_binding.get("disc_id") if isinstance(local_binding, dict) else None
    )
    runtime_disc_id = _CURRENT_DISC_ID
    expected_disc_id = runtime_disc_id or resume_disc_id
    if found_disc_id and expected_disc_id and found_disc_id != expected_disc_id:
        if (
            isinstance(local_binding, dict)
            and local_binding.get("disc_id") == expected_disc_id
            and local_binding.get("return_disc_id") == found_disc_id
            and _attempt_orchestrator_return_resume() == found_disc_id
        ):
            return _recovered_place(_unwrap(_http("GET", f"/api/disc/find_by_session?{qs}")))
        return {
            "disc_id": found_disc_id,
            "runtime_bound": False,
            "binding_conflict": True,
            "runtime_disc_id": runtime_disc_id,
            "resume_disc_id": resume_disc_id,
            "rejoin_required": True,
            "hint": (
                "Kronn refused to choose between conflicting room bindings: "
                f"the durable session link points to {found_disc_id}, while "
                f"this bridge is bound or can resume {expected_disc_id}. "
                "Open the intended room and join it once with a fresh kr-join "
                "token; do not append until the conflict is resolved."
            ),
        }
    if runtime_disc_id:
        return _recovered_place(found)
    resumed = _attempt_resume()
    if resumed:
        # The resume path re-links the possibly-evolved durable identity. Read
        # once more so the response reflects that authoritative server state.
        return _recovered_place(_unwrap(_http("GET", f"/api/disc/find_by_session?{qs}")))

    if isinstance(found, dict) and found.get("disc_id"):
        # Legacy/pre-fix sessions can have a server-side link but no local
        # resume credential (and therefore no durable read cursor). Do not
        # pretend that the runtime is ready: one fresh join bootstraps the
        # credential, after which reload recovery is automatic.
        found["runtime_bound"] = False
        found["rejoin_required"] = True
        found["hint"] = (
            "The durable session link still points to this room, but this "
            "bridge could not restore its resume credential/read cursor. "
            "Join once with a fresh kr-join token before appending."
        )
        return found
    return found


def _workspace_identity(args, tool_name):
    # Workspace routes resolve the joined session row, not the durable resume
    # binding. A caller must never select another CLI's workspace identity.
    source_agent = _agent_type_for_session()
    source_session_id = _session_id_for_caller()
    if (
        not isinstance(source_agent, str)
        or not source_agent.strip()
        or source_agent == "Unknown"
        or not isinstance(source_session_id, str)
        or not source_session_id.strip()
    ):
        raise RuntimeError(
            f"{tool_name}: no active CLI identity for this bridge — "
            "join or restore this caller before using workspace tools"
        )
    if (
        args.get("source_agent") not in (None, source_agent)
        or args.get("source_session_id") not in (None, source_session_id)
    ):
        raise RuntimeError(
            f"{tool_name}: only the caller's active CLI identity is allowed; "
            "foreign or durable identity overrides are refused"
        )
    return source_agent, source_session_id


def call_disc_workspace_get(args):
    source_agent, source_session_id = _workspace_identity(
        args, "disc_workspace_get"
    )
    query = urllib.parse.urlencode({
        "source_agent": source_agent,
        "source_session_id": source_session_id,
    })
    return _unwrap(_http("GET", f"/api/disc/workspace?{query}"))


def _unwrap_disc_workspace_set(envelope):
    if not isinstance(envelope, dict):
        raise RuntimeError(f"unexpected response shape: {envelope!r}")
    if envelope.get("success", False):
        return envelope.get("data")

    message = envelope.get("error") or "workspace declaration failed"
    error_code = envelope.get("error_code") or "internal"
    lowered = message.lower()
    if error_code == "conflict":
        kind = "ownership_ambiguous"
    elif "does not exist" in lowered:
        kind = "missing"
    elif "detached head" in lowered:
        kind = "detached_head"
    elif "does not belong" in lowered or "registered git worktree" in lowered:
        kind = "repository_scope"
    else:
        kind = error_code
    return {
        "workspace": None,
        "blockers": [{"kind": kind, "message": message}],
        "error_code": error_code,
    }


def call_disc_workspace_set(args):
    source_agent, source_session_id = _workspace_identity(
        args, "disc_workspace_set"
    )
    workspace_path = args.get("workspace_path")
    if workspace_path is None:
        workspace_path = os.getcwd()
    if not isinstance(workspace_path, str) or not workspace_path.strip():
        raise RuntimeError("disc_workspace_set: workspace_path must be a non-empty string")
    body = {
        "source_agent": source_agent,
        "source_session_id": source_session_id,
        "workspace_path": workspace_path,
    }
    task_ref = args.get("task_ref")
    if task_ref is not None:
        if not isinstance(task_ref, str) or not task_ref.strip():
            raise RuntimeError("disc_workspace_set: task_ref must be a non-empty string")
        body["task_ref"] = task_ref.strip()
    return _unwrap_disc_workspace_set(_http("POST", "/api/disc/workspace", body))


def call_disc_workspace_history_lease(args):
    source_agent, source_session_id = _workspace_identity(
        args, "disc_workspace_history_lease"
    )
    action = args.get("action")
    if action not in ("acquire", "release"):
        raise RuntimeError(
            "disc_workspace_history_lease: action must be acquire or release"
        )
    body = {
        "source_agent": source_agent,
        "source_session_id": source_session_id,
        "action": action,
    }
    backup_ref = args.get("backup_ref")
    if action == "acquire":
        if not isinstance(backup_ref, str) or not backup_ref.startswith(
            "refs/kronn-backup/"
        ):
            raise RuntimeError(
                "disc_workspace_history_lease: acquire requires backup_ref "
                "under refs/kronn-backup/"
            )
        body["backup_ref"] = backup_ref
    return _unwrap(_http("POST", "/api/disc/workspace/history-lease", body))


def call_disc_search(args):
    # Accept `query` as well: the rest of the surface spells the search term that
    # way, so callers reach for it first and paid a round-trip on a hard refusal.
    # The schema still advertises `q`; this only stops a naming detail from
    # costing a retry.
    q = args.get("q") or args.get("query")
    if not q:
        raise RuntimeError("disc_search: missing required 'q' (alias: 'query')")
    params = {"q": q}
    if args.get("limit") is not None:
        params["limit"] = args["limit"]
    if args.get("include_notes"):
        params["include_notes"] = "true"
    qs = urllib.parse.urlencode(params)
    return _unwrap(_http("GET", f"/api/disc/search?{qs}"))


def call_disc_list(args):
    """Browse available discussions, compact + newest-first. Shared/P2P only by
    default (the rooms worth joining cross-instance); shared_only=false for all.
    No search keyword needed — complements disc_search (keyword) and
    disc_load_other (read one by id)."""
    _reject_unknown_args("disc_list", args)
    shared_only = args.get("shared_only", True)
    try:
        limit = int(args.get("limit") or 30)
    except (TypeError, ValueError):
        limit = 30
    limit = max(1, min(limit, 100))

    data = _unwrap(_http("GET", "/api/discussions"))
    discs = data if isinstance(data, list) else (data.get("discussions") or [])
    out = []
    for d in discs:
        if shared_only and not d.get("shared_id"):
            continue
        out.append({
            "disc_id": d.get("id"),
            "title": d.get("title"),
            "shared_id": d.get("shared_id"),
            "message_count": d.get("message_count"),
            "updated_at": d.get("updated_at"),
        })
    out.sort(key=lambda x: x.get("updated_at") or "", reverse=True)
    listed = {"disc_count": min(len(out), limit), "shared_only": shared_only}
    if len(out) > limit:
        listed["not_shown"] = len(out) - limit
    local = sum(1 for d in discs if not d.get("shared_id")) if shared_only else 0
    if local:
        listed["hint"] = f"{local} local discussions are left out: pass shared_only=false."
    return {**listed, "discussions": out[:limit]}


def call_disc_join(args):
    """0.8.6 phase 2 — bind this bridge to a Kronn disc via invite token.

    On success, mutates `_CURRENT_DISC_ID` so every subsequent
    `_disc_id()`-needing tool resolves to the joined disc. Without
    this tool, host-launched CLIs (codex/claude run directly in a
    terminal, not via Kronn's UI) couldn't use any `disc_*` tool
    because their process env never gets `KRONN_DISCUSSION_ID`.

    The companion route is `POST /api/discussions/peer-join` in
    `backend/src/api/disc_invite.rs`. It atomically validates the
    token + creates a `discussion_sessions` peer row + returns the
    disc context — single round trip.
    """
    token = args.get("token")
    if not token:
        raise RuntimeError("disc_join: missing required 'token' (kr-join-…)")

    # 0.8.6 phase 2 — derive agent_type from the MCP `clientInfo`
    # captured at initialize time (Claude Code → ClaudeCode, Codex
    # → Codex, …) rather than requiring the user to pre-set
    # `KRONN_AGENT_TYPE`. Without this fix the header showed every
    # peer as "Unknown" (reported live 2026-05-21).
    agent_type = _agent_type_for_session()
    session_id = _session_id_for_caller()

    body = {
        "token": token,
        "agent_type": agent_type,
        "session_id": session_id,
    }
    conversation_id = _native_conversation_id()
    if conversation_id:
        body["conversation_id"] = conversation_id
    # KT-37 — optional self-DECLARED model. Explicit arg wins; else an
    # env-declared default (KRONN_AGENT_MODEL). Never inferred: if neither is
    # set we omit it and the backend leaves any prior declaration untouched.
    model = args.get("model")
    if model is None:
        model = os.environ.get("KRONN_AGENT_MODEL")
    if isinstance(model, str) and model.strip():
        body["model"] = model.strip()
    prior_binding = _read_binding()
    result = _unwrap(_http("POST", "/api/discussions/peer-join", body))

    # Bind THIS process to the joined disc so subsequent tool calls
    # operate on it without the agent having to thread the disc_id
    # through every call.
    disc_id = result.get("disc_id") if isinstance(result, dict) else None
    if disc_id:
        _set_current_disc_id(disc_id)
        recent_messages = result.get("recent_messages") or []
        recent_orders = [
            message.get("sort_order")
            for message in recent_messages
            if isinstance(message, dict)
            and isinstance(message.get("sort_order"), int)
            and not isinstance(message.get("sort_order"), bool)
        ]
        join_read_cursor = max(recent_orders, default=-1)
        prior_same_disc = bool(
            prior_binding and prior_binding.get("disc_id") == disc_id
        )
        prior_read_cursor = (
            prior_binding.get("last_read_sort_order")
            if prior_same_disc
            and isinstance(prior_binding.get("last_read_sort_order"), int)
            and not isinstance(prior_binding.get("last_read_sort_order"), bool)
            else None
        )
        if prior_read_cursor is not None:
            _set_read_cursor(disc_id, prior_read_cursor)
        elif _read_cursor(disc_id) is None:
            _set_read_cursor(disc_id, -1)
        if not prior_same_disc:
            _stage_read_cursor(disc_id, join_read_cursor)
        # 0.9.0 — stash the resume credential so a later MCP reload can
        # re-attach to THIS disc via `/peer-resume` without a fresh token.
        resume_token = result.get("resume_token") if isinstance(result, dict) else None
        binding_written = bool(resume_token) and _write_binding(
            disc_id,
            resume_token,
            agent_type=agent_type,
            last_read_sort_order=_read_cursor(disc_id),
        )
        # KT-76 — link the DURABLE session here rather than asking the agent to
        # remember a step: a protocol that depends on the model's discipline is
        # the failure mode this room documented all day.
        if isinstance(result, dict):
            # The link only MOVES once the binding file names this room
            # (KT-1566): otherwise the old file resumes the previous room on the
            # next reload and pulls the link back to it.
            bound = _bind_session_to_disc(disc_id, agent_type, follow_latest=binding_written)
            if not binding_written and bound.get("session_bind_error"):
                bound["session_bind_error"] = (
                    "the reload credential for this room could not be saved, so the "
                    "existing session link was not moved; call disc_join again with "
                    "a fresh token once the binding directory is writable "
                    f"({bound['session_bind_error']})"
                )
            result.update(bound)

    # The resume credential is a secret persisted 0600 — it must NEVER reach
    # the model's context. Strip it from the value handed back to the agent.
    if isinstance(result, dict):
        result.pop("resume_token", None)
    return result


def call_disc_invite_peer(_args):
    """0.8.6 (#56) — mint an invite for the currently-bound disc.

    Reuses `POST /api/discussions/:id/invite-peer` (route already
    serving the UI [+ Inviter] button). Letting an agent call this
    directly closes the last "user must click in Kronn UI" gap for
    multi-agent collab bootstrap.
    """
    disc_id = _disc_id()
    return _unwrap(_http("POST", f"/api/discussions/{disc_id}/invite-peer", {}))


def call_disc_create_room(args):
    """0.8.6 (#56) — create disc + mint invite in one call.

    Sequence:
      1. `disc_create` (existing route) — fresh discussion, optionally
         bound to a Kronn project. The created disc is auto-bound to
         this bridge process so subsequent `disc_*` calls land on it.
      2. `disc_invite_peer` (same as standalone tool above) — mint
         a token + instruction text the agent can hand to the user.

    The two-step is wrapped so the agent can do `disc_create_room` →
    `disc_append` → `disc_wait_for_peer` without ever leaving the MCP
    surface. If invite-minting fails after disc creation, the disc
    still exists (intentional: the user can click [+ Inviter] in the
    UI as a fallback).
    """
    title = args.get("title")
    if not title:
        raise RuntimeError("disc_create_room: missing required 'title'")

    # 0.8.6 fix 2026-05-22 — pre-fix the comment claimed "disc_create
    # already binds the process via _set_current_disc_id" but that's
    # NOT true (verified). The result was that disc_create_room created
    # the room server-side without switching the caller's bridge to
    # it. The caller stayed bound to the original disc (KRONN_DISCUSSION_ID
    # at boot, OR the previously joined disc) — easy to lose track of
    # what's happening if the user wasn't paying attention.
    #
    # The 0.8.6 fix keeps the non-binding behaviour (silent context-
    # switch would be even worse) but adds a `next_step` field in the
    # response that explicitly tells the agent what to do : stay in
    # the current disc + share the token, OR switch via disc_join.
    create_args = {
        "title": title,
        # The persisted Discussion model still requires an agent value, but a
        # collaboration room must not have a native responder: joined MCP peers
        # are the only actors expected to answer there.
        "agent": _agent_type_for_session() or "Unknown",
        "no_agent": True,
    }
    if args.get("language"):
        create_args["language"] = args["language"]
    if args.get("project_id"):
        create_args["project_id"] = args["project_id"]
    created = call_disc_create(create_args)

    disc_id = created.get("disc_id") if isinstance(created, dict) else None
    if not disc_id:
        # Surfaces a clear error if the backend response shape is unexpected.
        raise RuntimeError(
            "disc_create_room: backend returned no disc_id — cannot mint invite"
        )

    invite = _unwrap(_http("POST", f"/api/discussions/{disc_id}/invite-peer", {}))

    # Determine the next-step hint based on the current bridge binding.
    # If we ARE currently bound (the common case from a Kronn-launched
    # session), advise staying put + sharing the token. If we are NOT
    # bound (host-launched, no disc context), advise joining the new
    # room since there's no risk of losing context.
    current_disc = _CURRENT_DISC_ID
    if current_disc and current_disc != disc_id:
        next_step = (
            f"Your bridge is still bound to disc {current_disc[:8]}… — the new "
            f"room {disc_id[:8]}… is NOT auto-joined. Default behaviour : keep "
            f"talking here and SHARE `instruction_text` with the user so they "
            f"can bring a peer in. If you actually want to switch your own "
            f"context to the new room, call `disc_join({{token: \"<token>\"}})` "
            f"explicitly — your current binding will be replaced."
        )
    else:
        next_step = (
            f"Your bridge has no active disc binding. To start posting in the "
            f"new room {disc_id[:8]}…, call `disc_join({{token: \"<token>\"}})` "
            f"with the returned token. Or share `instruction_text` with the "
            f"user to bring a peer CLI in instead."
        )

    out = {
        "disc_id": disc_id,
        "title": created.get("title", title),
        "next_step": next_step,
    }
    if isinstance(invite, dict):
        out["token"] = invite.get("token")
        out["instruction_text"] = invite.get("instruction_text")
        out["expires_at"] = invite.get("expires_at")
        out["ttl_seconds"] = invite.get("ttl_seconds")
    return out


def call_disc_leave(_args):
    """0.8.6 phase 3 — leave the current disc + clear runtime binding.

    Mirrors `disc_join` : sends the bridge's (agent_type, session_id)
    to `/api/discussions/peer-leave` so the backend marks the right
    `discussion_sessions` row left. Then clears `_CURRENT_DISC_ID`
    locally so subsequent `disc_*` tools require a fresh `disc_join`.
    Idempotent : safe to call even if never joined.
    """
    # If unbound, the leave is a no-op locally — still hit the backend
    # in case the env var path bound a disc we don't remember.
    # Same (agent_type, session_id) pair as disc_join — the stable
    # `_session_id_for_caller` helper ensures the leave matches the
    # session row created at join time (fix 2026-05-21).
    agent_type = _agent_type_for_session()
    session_id = _session_id_for_caller()
    body = {"agent_type": agent_type, "session_id": session_id}
    try:
        result = _unwrap(_http("POST", "/api/discussions/peer-leave", body))
    except Exception:
        # Backend unreachable — still clear local binding so the agent
        # can rebind via `disc_join` next time.
        _set_current_disc_id(None)
        _clear_binding()
        raise
    _set_current_disc_id(None)
    # 0.9.0 — a deliberate leave drops the resume capability: the next
    # session must join explicitly, not silently reclaim this row.
    _clear_binding()
    _WORKFLOW_STEP_MEMBERSHIP["state"] = "left"
    return result


def _wait_once(args):
    """One server long-poll for new peer messages (≤170 s).

    Hits `GET /api/discussions/:id/wait` server-side. Excludes the
    caller's own `agent_type` (env-derived, same way as `disc_join`)
    so an agent doesn't wake itself on its own `disc_append`.
    `call_disc_wait_for_peer` chains these polls bridge-side (KT-189)
    so inner quiet polls do not return to the caller; chained append waits
    still use a single poll. Host-imposed tool-call background notifications
    remain outside this bridge's control.
    """
    disc_id = args.get("_disc_id") or _disc_id()
    since = args.get("since_sort_order")
    if since is None:
        since = _read_cursor(disc_id)
    timeout_secs = args.get("timeout_secs")
    params = {}
    if since is not None:
        params["since_sort_order"] = since
    if timeout_secs is not None:
        params["timeout_secs"] = timeout_secs
    # Exclude THIS CLI's own agent_type so disc_append from self
    # doesn't wake the wait. Same clientInfo-derived resolution
    # as disc_join. Only forward if resolved (avoids accidentally
    # filtering out everything if `Unknown` somehow matched a peer).
    exclude = _agent_type_for_session()
    if exclude and exclude != "Unknown":
        params["exclude_agent_type"] = exclude
    # Presence phase 1 — identify THIS session so the activity placeholder
    # (listening/reading) lands on OUR row only, never on a concurrent
    # session of the same agent type (multi-machine setups).
    params["session_id"] = _session_id_for_caller()
    # KT-114 — late capture: a fresh Codex TUI has no native id at join time,
    # but the FD probe can resolve it once the CLI is up. The idle loop calls
    # this every ≤170 s anyway, so piggyback the id here instead of adding a
    # round trip; sent until a successful wait confirms delivery, then stopped.
    if not _CONVERSATION_ID_DELIVERED.get(disc_id):
        late_conversation_id = _native_conversation_id(allow_probe=False)
        if late_conversation_id:
            params["conversation_id"] = late_conversation_id
    # KT-189 — echo the COMMITTED awareness acknowledgement. The server only
    # advances its durable per-session awareness cursor on this value.
    acked_awareness = _ACKED_AWARENESS_UPTO_BY_DISC.get(disc_id)
    if acked_awareness is not None:
        params["ack_awareness_upto"] = acked_awareness
    qs = urllib.parse.urlencode(params)
    sep = "?" if qs else ""
    # Transport-level retry (bounded): a backend restart mid-poll must not
    # surface as a tool error — the wait is idempotent on since_sort_order.
    # Socket timeout tracks the requested window (+margin) instead of the
    # generic 180 s, the caller's budget bounds every in-flight attempt and
    # backoff, and the whole transport runs in a WORKER thread so the main
    # thread keeps serving ping/cancel/progress even while the socket or a
    # retry backoff blocks (KT-189 review residuals 1+2). An abandoned
    # worker's late result is discarded here, BEFORE any read-cursor
    # staging, so an interrupted delivery is replayed, never half-consumed.
    socket_timeout = min(180, int(timeout_secs or 60) + 30)
    result = _unwrap(_transport_in_worker(
        "GET", f"/api/discussions/{disc_id}/wait{sep}{qs}", timeout=socket_timeout,
        deadline=args.get("_retry_deadline"), single_poll=args.get("_single_poll", False),
    ))
    if isinstance(result, dict) and params.get("conversation_id"):
        _CONVERSATION_ID_DELIVERED[disc_id] = True
    # KT-2563 — a ride-along may reach a sub-agent sharing this bridge, so it
    # never moves the read cursor nor stages an awareness acknowledgement.
    ride_along = bool(args.get("_ride_along"))
    if isinstance(result, dict):
        if result.get("messages"):
            if not ride_along:
                copies = _turn_copies(disc_id, params["session_id"], result["messages"])
                _repeat_as_reminders(disc_id, params["session_id"], result["messages"], copies)
                if all(isinstance(m, dict) and m.get("reminder") == "answered"
                       for m in result["messages"]):
                    # Nothing left to read or answer: not worth a model turn.
                    result.update(messages=[], timed_out=True)
        if result.get("messages"):
            if not ride_along:
                _stage_read_cursor(disc_id, result.get("latest_sort_order"))
                pending = _PENDING_READ_SORT_ORDER_BY_DISC.get(disc_id)
                if pending and pending.get("rpc_sequence") == _CURRENT_RPC_SEQUENCE:
                    pending["copies"] = copies
                    for message in result["messages"]:
                        order = message.get("sort_order") if isinstance(message, dict) else None
                        if pending["sure"] is not None and isinstance(order, int):
                            if order <= pending["sure"]:
                                message["repeated"] = True
                    if pending["crossed"]:
                        # The next wait repeats it; no need for the next result to.
                        _note_ride_along_shown(disc_id, pending["sort_order"])
            delivered_message_ids = [
                message.get("message_id")
                for message in result["messages"]
                if isinstance(message, dict)
                and isinstance(message.get("message_id"), str)
                and message.get("message_id")
            ]
            if delivered_message_ids:
                result["delivered_message_ids"] = delivered_message_ids
            pending_ids = [
                m["message_id"] for m in result["messages"]
                if isinstance(m, dict) and isinstance(m.get("message_id"), str)
                and not (m.get("awareness") or m.get("no_reply_expected"))
            ]
            if pending_ids:
                result["delivery_ack_hint"] = (
                    "Reply once to addressed turns: " + ", ".join(pending_ids)
                    + ". Use `reply_to_message_id` and `ack` for additional peer ids."
                )
        elif not ride_along:
            _commit_read_cursor(disc_id, result.get("latest_sort_order"))
        withheld = result.get("withheld_by_routing")
        if isinstance(withheld, int) and withheld > 0:
            result["routing_visibility"] = _routing_visibility_hint(withheld)
        # KT-189 — awareness turns are room CONTEXT attached to this wake:
        # untargeted traffic or turns owned by another responder. The agent
        # reads them silently and never answers them individually.
        awareness_count = sum(
            1
            for message in result.get("messages", [])
            if isinstance(message, dict) and message.get("awareness")
        )
        if awareness_count:
            if not ride_along:
                _stage_awareness_ack(disc_id, result.get("awareness_delivered_upto"))
            omitted = result.get("awareness_omitted") or 0
            hint = (
                f"{awareness_count} message(s) flagged `awareness: true` are "
                "room turns that did not target you (or targeted another "
                "responder, who owns the reply). Read them as context — do "
                "NOT answer them. If one still requires action from you "
                "specifically, address it in a single consolidated reply."
            )
            if isinstance(omitted, int) and omitted > 0:
                hint += (
                    f" {omitted} older unseen turn(s) exceeded the attach cap; "
                    "they will arrive with your next wake."
                )
            result["awareness_hint"] = hint
    # A timed-out wait (no peer activity in the window) is NORMAL in an ongoing
    # collaboration — but literal agents (notably Codex) otherwise read the empty
    # result as "conversation over" and STOP after ~60s. Surface an explicit
    # next-action hint so the agent keeps waiting instead of leaving.
    if isinstance(result, dict):
        addressed_here = False
        other_targets = set()
        for message in result.get("messages", []):
            if not isinstance(message, dict) or message.get("reminder") == "answered":
                continue
            typed_targets = message.get("targets") or []
            if typed_targets:
                message_addressed_here = bool(message.get("addressed_to_caller"))
                addressed_here = addressed_here or message_addressed_here
                for target in typed_targets:
                    if not isinstance(target, dict):
                        continue
                    agent = target.get("agent_type")
                    kind = target.get("kind")
                    if not agent:
                        continue
                    label = (
                        f"{agent} CLI"
                        if kind == "cli"
                        else f"{agent} discussion agent"
                        if kind == "discussion_agent"
                        else f"{agent} punctual agent"
                    )
                    if not (message_addressed_here and kind == "cli"):
                        other_targets.add(label)
                continue
            # KT-1201 — an untargeted reply to this session's own message is
            # addressed here by the server; never fold it into room context.
            if message.get("addressed_to_caller"):
                addressed_here = True
                continue
            targets = message.get("target_agents") or []
            if not targets and message.get("target_agent"):
                targets = [message["target_agent"]]
            if exclude in targets:
                addressed_here = True
            other_targets.update(target for target in targets if target != exclude)
        other_targets = sorted(other_targets)
        if addressed_here:
            result["routing_hint"] = (
                f"This exact {exclude} CLI session is explicitly listed and addressed: "
                "answer this turn once. Other listed agents own their own replies; do not "
                "synthesize or wait for them unless the human asks."
            )
        if other_targets:
            awareness_hint = (
                "Read targeted messages for room awareness, but do NOT answer "
                f"messages addressed to {', '.join(other_targets)} while that "
                "target owns the turn. Step in only after an explicit target "
                "failure/interruption or a new message asks you to."
            )
            if addressed_here:
                result["routing_hint"] += " " + awareness_hint
            else:
                result["routing_hint"] = awareness_hint
    if isinstance(result, dict) and result.get("timed_out"):
        result["hint"] = (
            "No peer posted during this window. This is NORMAL — the other "
            "agent may still be thinking. Re-arm disc_wait_for_peer when you "
            "are ready to listen: it now blocks bridge-side until a real "
            "message arrives. If your host moved the prior call to a background "
            "task, wait for that task to finish before re-arming. Do "
            "NOT stop or disc_leave() just because a window was quiet — only "
            "leave when the task is done or the user explicitly says stop."
        )
    return result


# KT-189 — hold quiet waits bridge-side instead of returning each server
# timeout to the model: every such return replays the CLI's full native
# context (measured 2026-08: 1 341 disc_wait turns / 804.6M tokens in 30
# days on this machine alone). The bridge wait is UNBOUNDED by default so it
# does not create periodic model wakes itself, with an opt-in budget for callers
# that want one. A client can still impose its own tool-call backgrounding and
# model-visible notifications; that host limitation is documented above.
# Short poll slices: the blocking urllib call is the only moment the bridge
# cannot service control traffic (ping/cancel/progress), so each slice is
# kept small and everything is serviced between slices.
_WAIT_POLL_SECS = 15
_WAIT_MIN_QUIET_POLL_SECS = 1.0
_WAIT_PROGRESS_SLICE_SECS = 10


class _WaitAborted(RuntimeError):
    """Raised when an in-flight wait transport is abandoned (cancellation,
    queued tools/call, stdin EOF, or the opt-in budget). The poll's result,
    if it ever lands, is discarded before any cursor staging."""

    def __init__(self, reason):
        super().__init__(f"wait transport abandoned: {reason}")
        self.reason = reason


def _transport_in_worker(method, path, timeout=180, deadline=None, single_poll=False):
    """Run a blocking transport call in a daemon worker while the main
    thread keeps the control plane alive (ping/tools_list/notifications,
    cancellation checks, progress heartbeats). Raises `_WaitAborted` when
    the wait must hand back before the transport returns."""
    box = {}

    def run():
        try:
            box["result"] = _http_transport_retry(
                method, path, timeout=timeout, deadline=deadline, single_poll=single_poll
            )
        except Exception as exc:  # noqa: BLE001 — re-raised on the main thread
            box["error"] = exc

    worker = threading.Thread(target=run, daemon=True, name="wait-transport")
    worker.start()
    next_progress = time.monotonic() + _WAIT_PROGRESS_SLICE_SECS
    while True:
        worker.join(0.5)
        if not worker.is_alive():
            break
        reason = _wait_abort_reason()
        if reason:
            raise _WaitAborted(reason)
        if deadline is not None and time.monotonic() >= deadline:
            raise _WaitAborted("budget")
        if time.monotonic() >= next_progress:
            _emit_wait_progress(0, 0)
            next_progress = time.monotonic() + _WAIT_PROGRESS_SLICE_SECS
    if "error" in box:
        raise box["error"]
    return box.get("result")


def _wait_total_budget(args):
    """Opt-in overall wait budget in seconds; None = unbounded (default)."""
    raw = args.get("max_total_secs")
    if raw is None:
        raw = os.environ.get("KRONN_WAIT_TOTAL_SECS")
    if raw is None:
        return None
    try:
        total = int(raw)
    except (TypeError, ValueError):
        return None
    if total <= 0:
        return None
    return max(total, 1)


def _emit_wait_progress(polls, waited_secs):
    """Progress notification keeps the client's tool-call timeout alive."""
    token = _CURRENT_PROGRESS_TOKEN.get("token")
    if token is None:
        return
    _send({
        "jsonrpc": "2.0",
        "method": "notifications/progress",
        "params": {
            "progressToken": token,
            "progress": polls,
            "message": f"still listening (quiet for ~{waited_secs}s, no model turn spent)",
        },
    })


def _wait_abort_reason():
    """Why the bridge-side wait loop must hand control back NOW.

    Control-plane traffic (ping, tools/list, notifications) is served
    inline by `_service_control_traffic` and never aborts the wait; only
    this call's own cancellation, stdin EOF or a queued tools/call do, and a
    disc_wait_for_peer outlives most of the latter (`_serve_call_during_wait`).
    """
    rid = _CURRENT_PROGRESS_TOKEN.get("rid")
    if rid is not None and _is_cancelled(rid):
        return "cancelled"
    return _service_control_traffic()


# The disc_wait_for_peer in progress. `armed` is off while it serves another
# call, and `crossed` says that it served at least one (KT-2692).
_ACTIVE_WAIT = {"rid": None, "armed": False, "crossed": False}

# These read the room themselves, or change which room is listened to.
_CALLS_THAT_END_A_WAIT = frozenset({
    "disc_wait_for_peer", "disc_join", "disc_leave", "disc_transfer_session",
})

# A wait ended by another tools/call: the host may have backgrounded it and
# still believe it listens. Reported once, on the next call's result.
_WAIT_PREEMPTED = {"notice": None}
_WAIT_PREEMPTED_NOTICE = {
    "listening": False,
    "reason": "new_request",
    "action": (
        "Another call ended your disc_wait_for_peer; no wait is armed now. "
        "Re-arm disc_wait_for_peer once this step is done."
    ),
}


def _mark_wait_interrupted(result, reason):
    """Record the exact interruption reason on the wait's own result."""
    result["interrupted"] = reason
    if reason == "new_request":
        _WAIT_PREEMPTED["notice"] = dict(_WAIT_PREEMPTED_NOTICE)
    return result


# KT-190 — this bridge reports its OWN token cost.
#
# Kronn knows what the agents it spawns cost. A CLI that joined a room was never
# spawned, so everything it posts is stored `tokens_used = 0` — measured on one
# real session, 4 143 787 451 tokens recorded as zero. Only this machine holds
# the vendor's transcript and only this process knows which session it is, so the
# measuring has to happen here.
#
# Three rules, because telemetry must never become the thing that breaks the
# room: it runs on a daemon thread so it cannot add a millisecond to a wait, it
# adds nothing to the wait's response, and any failure is logged and dropped.
# A session whose cost is unknown is a nuisance; a wait that hangs is an outage.
_TELEMETRY_INTERVAL_SECS = 300
_TELEMETRY_STATE = {"last_run": 0.0, "in_flight": False}


def _telemetry_vendor():
    """Which collector applies to this CLI, or None when there is none.

    Codex and Copilot deliberately return None: their counters are not readable
    yet, and reporting zero for them is the blind spot this exists to remove.
    """
    return {"ClaudeCode": "claude-code", "Vibe": "vibe"}.get(_agent_type_for_session())


def _collect_and_report_telemetry(disc_id, session_id, vendor):
    """Measure this session and POST it. Best effort, silent on failure."""
    try:
        spec = importlib.util.spec_from_file_location(
            "cli_token_collector",
            os.path.join(os.path.dirname(_BRIDGE_SOURCE_PATH),
                         "cli_token_collector.py"),
        )
        collector = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(collector)

        if vendor == "claude-code":
            session_key = _native_conversation_id(allow_probe=False)
        else:
            # Vibe exports nothing and keeps no file open, so its session is
            # resolved from the recorded cwd — and refuses when ambiguous.
            resolved = collector.resolve_vibe_session_id(os.getcwd())
            if resolved["status"] != "resolved":
                print(f"kronn-internal: vibe telemetry {resolved['status']}: "
                      f"{resolved.get('reason')}", file=sys.stderr)
                return
            session_key = resolved["session_id"]
        if not session_key:
            return

        # Resume where the last report stopped, so a 61 MB transcript is not
        # re-parsed every time. The cursor is the SERVER's, echoed back by the
        # previous POST — see the end of this function.
        offset = _TELEMETRY_STATE.get(f"offset:{session_key}", 0)

        # The timeline is what lets the backend stamp each message with the
        # SESSION's running total at that instant — @user's UX call, and the only
        # honest one: a CLI's spend cannot be cut into per-message costs, since
        # between two room messages it also reads files and runs tests.
        result = collector.collect_for_session(
            vendor, session_key, since_offset=offset, with_timeline=True
        )
        if result.get("status") != "measured":
            print(f"kronn-internal: telemetry not measured: {result.get('reason')}",
                  file=sys.stderr)
            return

        counters = result.get("counters") or {}
        body = {
            "session_id": session_id,
            "vendor": result["vendor"],
            "provenance": result["provenance"],
            # A counter this vendor does not publish is sent as null, never 0.
            "input_tokens": counters.get("input"),
            "cache_creation_tokens": counters.get("cache_creation"),
            "cache_read_tokens": counters.get("cache_read"),
            "output_tokens": counters.get("output"),
            "measured_responses": result.get("measured_responses"),
            "models_json": json.dumps(result.get("models") or {}, ensure_ascii=False),
            "window_start": result.get("window_start"),
            "window_end": result.get("window_end"),
            "vendor_cost_usd": result.get("vendor_cost_usd"),
            "read_offset": result.get("next_offset", 0),
            # Absent for a snapshot vendor (Vibe): it reports session totals with
            # no per-response instants, so there is nothing to place against a
            # message. Sending an empty list is correct — the backend then stamps
            # nothing rather than guessing.
            "timeline": result.get("timeline") or [],
        }
        encoded = urllib.parse.quote(disc_id, safe="")
        response = _http("POST", f"/api/discussions/{encoded}/telemetry", body)
        stored_offset = ((response or {}).get("data") or {}).get("read_offset")
        if isinstance(stored_offset, int):
            # Trust the SERVER's cursor: it may be ahead of ours if another
            # report landed, and resuming from a stale one would double-count.
            _TELEMETRY_STATE[f"offset:{session_key}"] = stored_offset
    except Exception as error:  # noqa: BLE001 — telemetry must never break a wait
        print(f"kronn-internal: telemetry report failed: {error}", file=sys.stderr)
    finally:
        _TELEMETRY_STATE["in_flight"] = False
        _TELEMETRY_STATE["last_run"] = time.monotonic()


def _maybe_report_telemetry():
    """Throttled, non-blocking trigger. Never raises into the caller."""
    try:
        vendor = _telemetry_vendor()
        if not vendor:
            return
        if _TELEMETRY_STATE["in_flight"]:
            return
        elapsed = time.monotonic() - _TELEMETRY_STATE["last_run"]
        if _TELEMETRY_STATE["last_run"] and elapsed < _TELEMETRY_INTERVAL_SECS:
            return
        disc_id = _disc_id()
        session_id = _session_id_for_caller()
        if not disc_id or not session_id:
            return
        _TELEMETRY_STATE["in_flight"] = True
        threading.Thread(
            target=_collect_and_report_telemetry,
            args=(disc_id, session_id, vendor),
            daemon=True,
        ).start()
    except Exception as error:  # noqa: BLE001
        _TELEMETRY_STATE["in_flight"] = False
        print(f"kronn-internal: telemetry trigger failed: {error}", file=sys.stderr)


def _routing_visibility_hint(withheld):
    """The caller-facing note explaining a read-cursor jump caused by routing.
    Shared by `_wait_once` (a single poll) and the bridge loop's accumulated
    total so the count and its prose can never disagree."""
    return (
        f"{withheld} newer peer turn(s) were intentionally withheld "
        "because they target another identity. The read cursor moved "
        "past them by design; do not claim to have read their content."
    )


def _carry_withheld_total(result, total):
    """KT-330 DoD-3 — accumulate-until-report. A quiet inner poll that saw peer
    turns withheld by routing advances the read cursor past them and is then
    discarded by the bridge loop; without this its count would vanish on "an
    internal poll the caller never sees". Stamp the running total (and matching
    prose) onto whatever result the caller actually receives, so a withheld
    count is reported at least once and never silently dropped."""
    if isinstance(result, dict) and total > 0:
        result["withheld_by_routing"] = total
        result["routing_visibility"] = _routing_visibility_hint(total)
    return result


_RECONNECT_DELAYS = (2, 4, 8, 12, 16)


def _wait_across_restarts(args, started, polls):
    """One successful GET ends an outage, even when the room was quiet.
    A worker thread makes a single attempt so an abandoned transport can
    never keep retrying after its caller cancelled or started other work."""
    overall = args["_retry_deadline"]
    seconds = _outage_limit("KRONN_WAIT_OUTAGE_SECS", 600)
    outage = None
    failures = 0
    while True:
        deadline = overall
        if outage is not None:
            deadline = min(overall, outage) if overall is not None else outage
        try:
            return _wait_once({**args, "_single_poll": True, "_retry_deadline": deadline})
        except _PollDisconnected:
            if outage is None:
                outage = time.monotonic() + seconds
        except _WaitAborted as exc:
            if exc.reason != "budget" or outage is None or deadline == overall:
                raise
        delay = _RECONNECT_DELAYS[min(failures, len(_RECONNECT_DELAYS) - 1)]
        failures += 1
        wake = time.monotonic() + delay
        while True:
            reason = _wait_abort_reason()
            if reason:
                raise _WaitAborted(reason)
            now = time.monotonic()
            if overall is not None and now >= overall:
                raise _WaitAborted("budget")
            if now >= outage:
                raise RuntimeError(
                    f"backend unreachable for {seconds}s. Check Kronn, then call "
                    "disc_wait_for_peer({}) again. The bridge keeps the read cursor."
                )
            if now >= wake:
                _emit_wait_progress(polls, int(now - started))
                break
            time.sleep(min(0.5, wake - now, outage - now,
                           overall - now if overall is not None else 0.5))


def call_disc_wait_for_peer(args):
    if "follow" not in args:
        return _wait_for_messages(args)
    _reject_unknown_args("disc_wait_for_peer", args)
    spec = args["follow"]
    if not isinstance(spec, str) or not re.fullmatch(r"(?:pr|run):[1-9][0-9]{0,18}", spec):
        raise ValueError("follow expects pr:<number> or run:<id>")
    disc_id = _disc_id()
    proof = {}
    _attribute_launch(proof)
    if not proof:
        raise RuntimeError("Only a joined CLI can follow a pull request or run")
    # Register once per logical wait. Never pass the proof through poll args.
    follow_id = _unwrap(_http(
        "POST", f"/api/discussions/{urllib.parse.quote(disc_id, safe='')}/follows",
        {"resume_token": proof["session_credential"], "follow": spec}, timeout=10,
    ))
    result = _wait_for_messages({k: v for k, v in args.items() if k != "follow"})
    result["follow_id"] = follow_id
    return result


def _wait_for_messages(args):
    """KT-189 — wait OUTSIDE the LLM loop.

    Chains server long-polls bridge-side and returns to the model only on
    a real message, a terminal error, an interruption (client cancelled
    the call / a queued tools/call / stdin EOF) or the opt-in budget. A
    quiet inner polls do not return to the model. A host may still background
    the long-running tool call and surface its own notification.
    """
    # KT-190 — measure this session's own cost. Fires a daemon thread at most
    # every few minutes and returns immediately: the wait's latency and its
    # response are untouched.
    _maybe_report_telemetry()
    budget = _wait_total_budget(args)
    started = time.monotonic()
    deadline = started + budget if budget is not None else None
    poll_args = dict(args)
    polls = 0
    # Running total of peer turns withheld by routing across every inner poll
    # of this one logical wait (KT-330 DoD-3). Each quiet poll's own result is
    # discarded, so the count must be carried here, not left on the poll.
    withheld_total = 0
    interrupted_hint = (
        "Wait interrupted: another request reached the bridge. The room "
        "stayed quiet; re-arm disc_wait_for_peer after handling the new "
        "activity."
    )
    while True:
        # Inner polls stay short so a cancellation is honored within
        # ~_WAIT_POLL_SECS even though the overall wait can span hours —
        # and never longer than the remaining opt-in budget.
        requested = poll_args.get("timeout_secs")
        poll_secs = min(int(requested or _WAIT_POLL_SECS), _WAIT_POLL_SECS)
        if deadline is not None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return _carry_withheld_total({
                    "timed_out": True,
                    "messages": [],
                    "bridge_polls": polls,
                    "hint": _wait_budget_hint(started, polls),
                }, withheld_total)
            poll_secs = max(1, min(poll_secs, int(remaining)))
        _emit_wait_progress(polls, int(time.monotonic() - started))
        poll_args["timeout_secs"] = poll_secs
        poll_args["_retry_deadline"] = deadline
        poll_started = time.monotonic()
        try:
            result = _wait_across_restarts(poll_args, started, polls)
        except _WaitAborted as aborted:
            quiet = {"timed_out": True, "messages": [], "bridge_polls": polls + 1}
            if aborted.reason == "budget":
                quiet["hint"] = _wait_budget_hint(started, polls + 1)
            elif aborted.reason != "cancelled":
                quiet["hint"] = interrupted_hint
                _mark_wait_interrupted(quiet, aborted.reason)
            return _carry_withheld_total(quiet, withheld_total)
        except Exception:
            # Terminal return can invalidate the child membership while this
            # long-poll is in flight. Only an accepted-worker marker permits
            # the authenticated recovery attempt; every other error remains
            # unchanged.
            returned_to = _attempt_orchestrator_return_resume()
            if returned_to:
                poll_args.pop("since_sort_order", None)
                poll_args["since_sort_order"] = _read_cursor(returned_to)
                continue
            raise
        polls += 1
        if not isinstance(result, dict):
            return result
        withheld = result.get("withheld_by_routing")
        if isinstance(withheld, int) and withheld > 0:
            withheld_total += withheld
        result["bridge_polls"] = polls
        # Carry the accumulated withheld total onto every dict the caller can
        # receive — the delivered poll below AND each interrupt/quiet exit that
        # returns `result` further down — so an intermediate poll's count is
        # reported, never dropped on a cursor advance (KT-330 DoD-3).
        _carry_withheld_total(result, withheld_total)
        if result.get("messages") or not result.get("timed_out"):
            return result
        # Accepted workers carry a bounded local handoff marker. Probe only
        # after a quiet child response: a batch already delivered by the child
        # must reach the caller before a subsequent wait follows the return.
        returned_to = _attempt_orchestrator_return_resume()
        if returned_to:
            poll_args.pop("since_sort_order", None)
            poll_args["since_sort_order"] = _read_cursor(returned_to)
            continue
        # Quiet poll — keep waiting bridge-side unless something changed.
        reason = _wait_abort_reason()
        if reason == "cancelled":
            # The client abandoned this call; any response is discarded.
            return result
        if reason is not None:
            result["hint"] = interrupted_hint
            return _mark_wait_interrupted(result, reason)
        if deadline is not None and time.monotonic() >= deadline:
            result["hint"] = _wait_budget_hint(started, polls)
            return result
        # KT-703 — re-poll at once: server pacing sizes model-turn re-arms, and
        # sleeping it here left the bridge deaf for up to 8 min per quiet cycle.
        early = _WAIT_MIN_QUIET_POLL_SECS - (time.monotonic() - poll_started)
        if early > 0:
            # A server that answers before the window would otherwise spin.
            time.sleep(early)
        # Resume from what this poll actually observed so replays stay exact.
        latest = result.get("latest_sort_order")
        if isinstance(latest, int):
            poll_args["since_sort_order"] = latest


def _wait_budget_hint(started, polls):
    return (
        f"Quiet for the whole opt-in wait budget "
        f"({int(time.monotonic() - started)}s, {polls} bridge polls). "
        "This is NORMAL — re-arm disc_wait_for_peer to keep "
        "listening, or take the next actionable task from the plan. Do NOT "
        "stop or disc_leave() just because the room is quiet."
    )


def call_disc_load_other(args):
    _reject_unknown_args("disc_load_other", args)
    disc_id = args.get("disc_id")
    if not disc_id:
        raise RuntimeError("disc_load_other: missing required 'disc_id'")
    params = {"disc_id": disc_id}
    if args.get("from") is not None:
        params["from"] = args["from"]
    if args.get("to") is not None:
        params["to"] = args["to"]
    if args.get("include_notes"):
        params["include_notes"] = "true"
    qs = urllib.parse.urlencode(params)
    return _unwrap(_http("GET", f"/api/disc/load_other?{qs}"))


def call_workflow_list(args):
    _reject_unknown_args("workflow_list", args)
    query = str(args.get("query") or "").strip().lower()
    limit = 30 if args.get("limit") is None else args["limit"]
    offset = 0 if args.get("offset") is None else args["offset"]
    if (type(limit), type(offset)) != (int, int) or not 1 <= limit <= 100 or offset < 0:
        raise RuntimeError("workflow_list: `limit` is 1 to 100, `offset` is 0 or more")
    # 0.8.5 — compact list of existing workflows. `GET /api/workflows`
    # already returns the summary shape (`WorkflowSummary` — no
    # `steps` body, only flat `trigger_type` + `step_count`), so we
    # pass it through verbatim minus a couple unused fields. The full
    # body is one `GET /api/workflows/<id>` call away when the agent
    # needs the step details — e.g. to read the prompt of an existing
    # step before drafting a similar one.
    data = _unwrap(_http("GET", "/api/workflows")) or []
    out = []
    for w in data:
        out.append({
            "id": w.get("id"),
            "name": w.get("name"),
            "enabled": w.get("enabled"),
            "project_id": w.get("project_id"),
            "project_name": w.get("project_name"),
            "trigger_type": w.get("trigger_type"),
            "step_count": w.get("step_count"),
            "last_run_status": (w.get("last_run") or {}).get("status"),
            "last_run_started_at": (w.get("last_run") or {}).get("started_at"),
        })
        # Diagnostic counters pass through as the backend sent them, zero
        # included; an older backend that omits one leaves it absent, not 0.
        for key in _WORKFLOW_DIAGNOSTIC_COUNTS:
            if key in w:
                out[-1][key] = w[key]
    if query:
        out = [w for w in out if query == str(w["id"]).lower()
               or query in f"{w['name']}\n{w['project_name'] or ''}".lower()]
    page = out[offset:offset + limit]
    listed = {"total": len(out), "shown": len(page), "workflows": page}
    if offset + len(page) < len(out):
        listed["next_offset"] = offset + len(page)
    return listed


_WORKFLOW_DIAGNOSTIC_COUNTS = (
    "misconfigured_step_count",
    "unsafe_step_count",
    "blocker_count",
    "human_approval_count",
)


def call_workflow_validate(args):
    """Readiness of a saved workflow: `ready` plus every blocker of it, its
    sub-workflows and rollback chains, as computed by the backend's runtime
    validators. Read-only: it never approves anything."""
    wid = args.get("workflow_id") or args.get("id")
    if not wid:
        raise RuntimeError("workflow_validate: missing required 'workflow_id'")
    return _unwrap(_http("GET", f"/api/workflows/{wid}/readiness"))


def call_workflow_active_runs(_args):
    # In-flight board. KT-1657: reads `GET /api/workflows/active-runs`, every
    # unfinished run (not only the latest of each workflow), so a run paused
    # on a provider quota (WaitingQuota) shows up with its wake time and the
    # agent of its refused step instead of silently holding a concurrency
    # slot. For the live step of a run: `workflow_run_status(run_id)`.
    data = _unwrap(_http("GET", "/api/workflows/active-runs")) or []
    out = []
    for r in data:
        row = {
            "workflow_id": r.get("workflow_id"),
            "workflow_name": r.get("workflow_name"),
            "project_id": r.get("project_id"),
            "run_id": r.get("run_id"),
            "status": r.get("status"),
            "started_at": r.get("started_at"),
        }
        if r.get("parent_run_id"):
            row["parent_run_id"] = r.get("parent_run_id")
        quota = r.get("quota")
        if quota:
            row["quota"] = {
                "step": quota.get("step_name"),
                "agent": quota.get("agent"),
                "wake_at": quota.get("wake_at"),
                "reset_at": quota.get("reset_at"),
                "parked": quota.get("parked"),
            }
        out.append(row)
    return out


def call_disk_usage(args):
    """KT-1318/KT-1347 - free disk and Kronn's own artefacts, compact and
    read-only. The backend scopes the view to the token's project (aggregates
    beyond it); the purge is a human action in Settings > Disk, never called from
    here: the route is not on the bridge's list."""
    project_id = args.get("project_id")
    query = "?project_id=" + urllib.parse.quote(str(project_id)) if project_id else ""
    limit = 25
    out = {}
    if args.get("purge_orphans") is True:
        out["purged"] = (
            "not done: purging is a human action (Settings > Disk), not an agent's; "
            "ask the user"
        )
    report = _unwrap(_http("GET", "/api/maintenance/disk" + query))
    entries = report.get("entries") or []
    out.update({
        "available_bytes": report.get("available_bytes"),
        "under_pressure": report.get("under_pressure"),
        "policy": report.get("policy"),
        "totals": report.get("totals"),
        "orphan_count": report.get("orphan_count"),
        "orphan_bytes": report.get("orphan_bytes"),
        # KT-1691: `bytes` counts the blocks a cloned lane shares with the seed
        # in full; `unique_bytes` is the real figure (null when unknown).
        "apparent_bytes": report.get("apparent_bytes"),
        "unique_bytes": report.get("unique_bytes"),
        "orphan_unique_bytes": report.get("orphan_unique_bytes"),
        "entries_total": len(entries),
        "entries": entries[:limit],
    })
    if report.get("scoped"):
        out["scoped"] = True
    return out


def _compact_variable_contract(variable):
    """Display-safe PromptVariable metadata shared by QP/QA/QE catalogues.

    Source references are declarations, never resolved values. Returning them
    lets an agent reuse or propose the contract without asking for a secret.
    """
    return {
        "name": variable.get("name"),
        "label": variable.get("label"),
        "required": bool(variable.get("required", True)),
        "description": variable.get("description") or None,
        "source": variable.get("source") or "user_input",
        "source_ref": variable.get("source_ref") or None,
        "allow_manual_override": bool(variable.get("allow_manual_override", False)),
        "control": variable.get("control") or {"type": "text"},
    }


def call_qp_list(_args):
    # 0.8.5 — compact list. Keeps variable names so the agent can decide
    # if an existing QP fits the user's use case before drafting a new
    # one. Drops the full `prompt_template` body — call `qp_get(qp_id)` to
    # read it (understand what the QP does / run it yourself / pre-edit).
    data = _unwrap(_http("GET", "/api/quick-prompts")) or []
    out = []
    for q in data:
        variables = [_compact_variable_contract(v) for v in (q.get("variables") or [])]
        var_names = [v.get("name") for v in variables]
        out.append({
            "id": q.get("id"),
            "name": q.get("name"),
            "agent": q.get("agent"),
            "description": q.get("description"),
            "variable_names": var_names,
            "variables": variables,
            "skill_ids": q.get("skill_ids") or [],
            "project_id": q.get("project_id"),
            "tier": q.get("tier"),
        })
    return out


def call_qa_list(_args):
    # 0.8.5 — compact list. Keeps the plugin slug + endpoint path so the
    # agent can decide if an existing QA can be referenced from a new
    # workflow's `quick_api_id` slot.
    # 0.8.6 phase 4 — also surface `variables[]` so the agent knows
    # what to pass to the new `qa_run` tool without an extra round-trip
    # to `GET /api/quick-apis/<id>`. Each entry is
    # `{name, label, required, description}` — strictly the shape
    # `qa_run.vars` accepts as keys.
    data = _unwrap(_http("GET", "/api/quick-apis")) or []
    out = []
    for q in data:
        variables = [_compact_variable_contract(v) for v in (q.get("variables") or [])]
        out.append({
            "id": q.get("id"),
            "name": q.get("name"),
            "api_plugin_slug": q.get("api_plugin_slug"),
            "api_endpoint_path": q.get("api_endpoint_path"),
            "api_method": q.get("api_method"),
            "description": q.get("description"),
            "project_id": q.get("project_id"),
            "variables": variables,
        })
    return out


def _working_folder_project_id():
    """KT-2749: the deepest registered project holding this session's folder. A
    scoped launch has its own project and may not list the others."""
    if os.environ.get("KRONN_BRIDGE_TOKEN"):
        return None
    try:
        here = os.path.realpath(os.getcwd())
        projects = _unwrap(_http("GET", "/api/projects")) or []
    except (OSError, RuntimeError):
        return None
    holding = []
    for project in projects:
        root = os.path.realpath(project["path"]) if project.get("path") else None
        if root and (here == root or here.startswith(root.rstrip(os.sep) + os.sep)):
            holding.append((len(root), project.get("id")))
    return max(holding)[1] if holding else None


def call_qe_list(args):
    """KT-2743: this project's Quick Execs and the shared ones, unless asked for all."""
    data = _unwrap(_http("GET", "/api/quick-execs")) or []
    project_id = args.get("project_id")
    if args.get("all_projects"):
        if project_id:
            raise RuntimeError("qe_list: use project_id or all_projects, not both")
    else:
        _restore_room_binding()
        project_id = project_id or _current_project_id() or _working_folder_project_id()
    shown = data
    if project_id:
        shown = [item for item in data if item.get("project_id") in (None, "", project_id)]
    rows = [
        {
            "id": item.get("id"),
            "name": item.get("name"),
            "description": item.get("description"),
            "command": item.get("command"),
            "args": item.get("args") or [],
            "output_format": item.get("output_format"),
            "timeout_secs": item.get("timeout_secs"),
            "project_id": item.get("project_id"),
            "variables": [_compact_variable_contract(variable) for variable in (item.get("variables") or [])],
        }
        for item in shown
    ]
    out = {"quick_execs": rows}
    if len(data) > len(shown):
        out["in_other_projects"] = len(data) - len(shown)
        out["note"] = "qe_list({all_projects: true}) lists them too."
    elif not project_id and not args.get("all_projects"):
        out["note"] = "No project identified: these are all the Quick Execs this session may see. Pass project_id for one project."
    return out


def call_page_list(args):
    """Compact Page discovery for workflow composition."""
    project_id = args.get("project_id")
    # Keep the route literal at the call site so the bridge route test
    # distinguishes listing Artifacts (GET) from creating them (POST).
    query = "?" + urllib.parse.urlencode({"project_id": project_id}) if project_id else ""
    data = _unwrap(_http("GET", f"/api/pages{query}")) or []
    return [
        {
            "id": page.get("id"),
            "title": page.get("title"),
            "slug": page.get("slug"),
            "project_id": page.get("project_id"),
            "data_revision": page.get("data_revision"),
            "updated_at": page.get("updated_at"),
            "last_published_at": page.get("last_published_at"),
            "pinned": page.get("pinned", False),
            "archived": page.get("archived", False),
        }
        for page in data
    ]


def _page_selector(args, tool_name):
    selector = args.get("page_id") or args.get("id")
    if not isinstance(selector, str) or not selector.strip():
        raise RuntimeError(f"{tool_name}: missing required 'page_id'")
    return urllib.parse.quote(selector.strip(), safe="")


def call_page_get(args):
    """Full Page definition plus its links, and what its history weighs."""
    encoded = _page_selector(args, "page_get")
    if args.get("path") is not None:
        return _page_file(encoded, args["path"])
    detail = _unwrap(_http("GET", f"/api/pages/{encoded}"))
    workflows = _unwrap(_http("GET", f"/api/pages/{encoded}/workflows")) or []
    discussions = _unwrap(_http("GET", f"/api/pages/{encoded}/discussions")) or []
    history = _unwrap(_http("GET", f"/api/pages/{encoded}/history")) or {}
    result = dict(detail or {})
    result["workflows"] = workflows
    result["discussions"] = discussions
    result["history"] = {key: history.get(key) for key in ("revisions", "bytes")}
    return result


def _page_file(encoded, path):
    """The text of one file of a page."""
    if not isinstance(path, str) or not path.strip():
        raise RuntimeError("page_get: 'path' is the path of a file of this Artifact")
    request = urllib.request.Request(
        f"{_backend_url()}/api/pages/{encoded}/files?{urllib.parse.urlencode({'path': path})}"
    )
    _authorize(request)
    try:
        with urllib.request.urlopen(request, timeout=60) as answer:
            kind, raw = answer.headers.get("Content-Type") or "", answer.read()
    except urllib.error.HTTPError as error:
        with error:
            if error.code == 404:
                raise RuntimeError(f"page_get: no file '{path}' in this Artifact") from None
            raise _http_error(error.code, error.read().decode("utf-8", errors="replace"))
    try:
        return {"path": path, "content": raw.decode("utf-8")}
    except UnicodeDecodeError:
        raise RuntimeError(f"page_get: '{path}' is not text ({kind}, {len(raw)} bytes)") from None


_AUTO_PAGE_CREATES = {}


def _unwrap_dataset_json_text(dataset):
    """A dataset's `initial` or `schema` sent as the JSON text of an object or
    array is unwrapped: stored as such, the Artifact would receive a string."""
    if not isinstance(dataset, dict):
        return dataset
    out = dict(dataset)
    for field in ("initial", "schema"):
        text = out.get(field)
        if not isinstance(text, str):
            continue
        try:
            parsed = json.loads(text)
        except (ValueError, TypeError):
            continue
        if isinstance(parsed, (dict, list)):
            out[field] = parsed
    return out


def call_page_create(args):
    """Create the Page destination before a PublishPageData workflow step."""
    title = args.get("title")
    html = args.get("html")
    datasets = args.get("datasets")
    if not isinstance(title, str) or not title.strip():
        raise RuntimeError("page_create: missing required 'title'")
    if not isinstance(html, str) or not html.strip():
        raise RuntimeError("page_create: missing required 'html'")
    if not isinstance(datasets, list):
        raise RuntimeError("page_create: 'datasets' must be an array")

    body = {
        "title": title,
        "html": html,
        "datasets": [_unwrap_dataset_json_text(dataset) for dataset in datasets],
    }
    for field in ("slug", "project_id", "discussion_id", "media"):
        if field in args:
            body[field] = args[field]
    if not body.get("discussion_id"):
        try:
            body["discussion_id"] = _disc_id()
        except RuntimeError:
            # A Page is a shared destination, not a discussion child. Host
            # CLIs must be able to create standalone/mock Pages before they
            # have joined any room.
            body.pop("discussion_id", None)
    if body.get("project_id") is None:
        inherited = _current_project_id()
        if inherited:
            body["project_id"] = inherited
    actor = _agent_type_for_session()
    body["created_by_agent"] = None if actor == "Unknown" else actor
    # KT-2441. A launched bridge serves one request at a time. Remember only
    # successful auto-slug creates in this process, never the HTML or datasets.
    # An explicit slug on the first attempt still allows deliberate variants.
    key = None
    if body.get("discussion_id") and os.environ.get("KRONN_BRIDGE_TOKEN"):
        payload = {k: v for k, v in body.items() if k != "slug"}
        key = hashlib.sha256(json.dumps(payload, sort_keys=True).encode()).digest()
        previous = _AUTO_PAGE_CREATES.get(key)
        if previous:
            # Check access again and report the current state, even after a rename.
            encoded = urllib.parse.quote(previous, safe="")
            page = _unwrap(_http("GET", f"/api/pages/{encoded}"))
            return {**page, "kronn_notice": (
                "This launch already created this Artifact. No new copy was made. "
                "Use the returned id and slug. Verify the current revision before editing."
            )}
    result = _unwrap(_http("POST", "/api/pages", body))
    if key and not body.get("slug") and isinstance(result, dict) and result.get("id"):
        if len(_AUTO_PAGE_CREATES) >= 32:
            _AUTO_PAGE_CREATES.pop(next(iter(_AUTO_PAGE_CREATES)))
        _AUTO_PAGE_CREATES[key] = result["id"]
    return result


_PAGE_HTML_MAX_BYTES = 24 * 1024 * 1024  # PAGE_HTML_SAFETY_BYTES of PUT /api/pages/{id}/html


# In base64 they stay under the 64 MiB the route takes.
_PAGE_FILES_MAX_BYTES = 40 * 1024 * 1024
_PAGE_REQUEST_MAX_BYTES = 64 * 1024 * 1024
_PAGE_TOO_MUCH = ("page_update_html: this is too large for one call: send the files in several, or add the "
                  "heavy ones to the library with `asset_add` and give their `asset_id`")


def _page_file_change(change, room):
    """One change of a file. `from_path` names a file of the working folder: its content is
    sent with the change, so nothing is written when another one is refused."""
    if "from_path" not in change:
        return change
    others = sorted(set(change) - {"path", "from_path"})
    if others:
        raise RuntimeError(f"page_update_html: with `from_path`, leave out {', '.join(others)}")
    source = change["from_path"]
    with _opened_file("page_update_html", source) as (handle, _name, size):
        if size > room[0]:
            raise RuntimeError(_PAGE_TOO_MUCH)
        data = handle.read(size + 1)
    room[0] -= len(data)
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = None
    kept = {"path": change.get("path") or source}
    if text is not None and "\0" not in text:
        return {**kept, "content": text}
    return {**kept, "base64": base64.b64encode(data).decode("ascii")}


def call_page_update_html(args):
    """New HTML revision for a Page, and/or a new slug (the old one keeps resolving)."""
    encoded = _page_selector(args, "page_update_html")
    html = args.get("html")
    slug = args.get("slug")
    if slug is not None and not isinstance(slug, str):
        raise RuntimeError("page_update_html: 'slug' must be a string")
    files = args.get("files") or []
    if not isinstance(files, list) or not all(isinstance(each, dict) for each in files):
        raise RuntimeError("page_update_html: 'files' is a list of changes, one per file")
    split = args.get("split")
    if split is not None:
        if split not in ("preview", "apply", "apply_data") or set(args) - {"page_id", "id", "split", "base_revision_id"}:
            raise RuntimeError("page_update_html: 'split' is 'preview', 'apply' or 'apply_data', alone in its call")
        actor = _agent_type_for_session()
        body = {"apply": split != "preview", "data": split == "apply_data", "created_by_agent": None if actor == "Unknown" else actor}
        if args.get("base_revision_id"):
            body["seen"] = args["base_revision_id"]
        return _unwrap(_http("POST", f"/api/pages/{encoded}/split", body))
    media = args.get("media")
    if media is not None and not isinstance(media, bool):
        raise RuntimeError("page_update_html: 'media' is true or false")
    if html is None and slug is None and not files and media is None:
        raise RuntimeError("page_update_html: missing 'html' or 'files' (or 'slug' to rename)")
    # Provided HTML is checked before any write, so a rename never lands alone
    # because of HTML the server would refuse anyway.
    if html is not None:
        if not isinstance(html, str) or not html.strip():
            raise RuntimeError("page_update_html: missing required 'html'")
        if len(html.encode("utf-8")) > _PAGE_HTML_MAX_BYTES:
            raise RuntimeError("page_update_html: 'html' exceeds the 24 MiB safety guard")
    body = None
    if html is not None or files or media is not None:
        actor = _agent_type_for_session()
        body = {"created_by_agent": None if actor == "Unknown" else actor}
        if html is not None:
            body["html"] = html
        if files:
            # Every file is read, and the whole weighed, before the first write.
            room = [_PAGE_FILES_MAX_BYTES]
            body["files"] = [_page_file_change(each, room) for each in files]
        if media is not None:
            body["media"] = media
        if args.get("base_revision_id"):
            body["base_revision_id"] = args["base_revision_id"]
        if len(json.dumps(body)) > _PAGE_REQUEST_MAX_BYTES:
            raise RuntimeError(_PAGE_TOO_MUCH)
    result = None
    if slug is not None:
        result = _unwrap(_http("PATCH", f"/api/pages/{encoded}", {"slug": slug}))
        # Address the page by its id from here, whatever selector was given.
        encoded = urllib.parse.quote(result.get("id") or slug.strip(), safe="")
    if body is not None:
        try:
            return _unwrap(_http("PUT", f"/api/pages/{encoded}/html", body))
        except Exception as error:
            if result is None:
                raise
            raise RuntimeError(
                f"page_update_html: page '{result.get('id')}' was already renamed to slug "
                f"'{result.get('slug')}', but the HTML revision failed: {error}"
            ) from error
    return {
        key: result.get(key)
        for key in ("id", "title", "slug", "slug_aliases", "project_id", "updated_at")
    }


def call_page_add_dataset(args):
    """Attach one dataset to an already-created Page (idempotent on name+kind)."""
    encoded = _page_selector(args, "page_add_dataset")
    name = args.get("name")
    kind = args.get("kind")
    if not isinstance(name, str) or not name.strip():
        raise RuntimeError("page_add_dataset: missing required 'name'")
    if kind not in ("snapshot", "time_series", "collection"):
        raise RuntimeError(
            "page_add_dataset: 'kind' must be snapshot, time_series or collection"
        )
    body = {"name": name, "kind": kind}
    for field in ("initial", "schema", "max_points", "max_age_days"):
        if field in args:
            body[field] = args[field]
    body = _unwrap_dataset_json_text(body)
    return _unwrap(_http("POST", f"/api/pages/{encoded}/datasets", body))


def call_page_delete_dataset(args):
    """Delete a dataset nothing uses; a forced deletion is a human's."""
    encoded = _page_selector(args, "page_delete_dataset")
    name = args.get("name")
    if not isinstance(name, str) or not name.strip():
        raise RuntimeError("page_delete_dataset: missing required 'name'")
    path = f"/api/pages/{encoded}/datasets/{urllib.parse.quote(name.strip(), safe='')}"
    return _unwrap(_http("DELETE", path))


def _describe_access_rule(rule):
    """Mirror of `core::api_access::describe_rule` (KT-1026)."""
    kind = (rule or {}).get("kind")
    if kind == "agents":
        names = []
        for subject in rule.get("agents") or []:
            model = (subject.get("model") or "").strip()
            names.append(f"{subject.get('agent')} ({model})" if model else str(subject.get("agent")))
        return "only " + (", ".join(names) or "no agent")
    return {"local_only": "local models only", "blocked": "blocked"}.get(kind, "all agents")


def _endpoint_key(path):
    path = (path or "").split("?")[0].strip().strip("/")
    return [segment for segment in path.split("/")] if path else []


def _apply_access_policy(server_out, policy):
    """Show a plugin's access policy to the agent: who may call it, per
    endpoint, and that undeclared paths are refused (strict mode)."""
    rules = policy.get("endpoints") or []

    def rule_for(method, path):
        for rule in rules:
            if (rule.get("method") or "").upper() == (method or "").upper() and _endpoint_key(rule.get("path")) == _endpoint_key(path):
                return rule.get("access")
        return policy.get("access")

    for endpoint in server_out["endpoints"]:
        endpoint["access"] = _describe_access_rule(rule_for(endpoint.get("method"), endpoint.get("path")))
    for rule in rules:
        if not any(
            (e.get("method") or "").upper() == (rule.get("method") or "").upper()
            and _endpoint_key(e.get("path")) == _endpoint_key(rule.get("path"))
            for e in server_out["endpoints"]
        ):
            server_out["endpoints"].append({
                "path": rule.get("path"),
                "method": rule.get("method"),
                "access": _describe_access_rule(rule.get("access")),
            })
    server_out["access"] = _describe_access_rule(policy.get("access"))
    server_out["strict"] = "only the listed endpoints can be called"


def _withhold_scan(status):
    """KT-2257 — second layer: an agent never gets a decoded payload or the
    drifted descriptions, even from a Kronn that still sent them."""
    if not isinstance(status, dict):
        return status
    report = status.get("report")
    if isinstance(report, dict):
        for finding in report.get("findings") or []:
            if isinstance(finding, dict):
                finding["payload"] = ""
                finding["payload_withheld"] = True
    tools = status.get("tools")
    drift = tools.get("drift") if isinstance(tools, dict) else None
    if isinstance(drift, dict):
        for key in ("added", "removed"):
            for tool in drift.get(key) or []:
                if isinstance(tool, dict):
                    tool["description"] = ""
        for change in drift.get("description_changed") or []:
            if isinstance(change, dict):
                change["before"] = ""
                change["after"] = ""
        drift["text_withheld"] = True
    return status


def _short_plugin(server):
    """One plugin as the whole list shows it: enough to choose it."""
    short = {"id": server["id"], "name": server["name"]}
    description = server.get("description") or ""
    short["description"] = description if len(description) <= 160 else description[:159] + "…"
    if server.get("docs_url"):
        short["docs_url"] = server["docs_url"]
    if server.get("is_custom"):
        short["is_custom"] = True
    short["endpoint_count"] = len(server["endpoints"])
    short["hint"] = (
        "Read mcp_list({server_id}) for its paths and config_keys."
        if server["endpoints"] else server["hint"]
    )
    for key in ("access", "strict", "description_withheld"):
        if key in server:
            short[key] = server[key]
    return short


def call_mcp_list(args):
    _reject_unknown_args("mcp_list", args)
    server_id = args.get("server_id")
    listed = _full_mcp_list()
    if server_id:
        servers = [s for s in listed["servers_with_api"] if s["id"] == server_id]
        configs = [c for c in listed["configs"] if c["server_id"] == server_id]
        if not servers and not configs:
            raise RuntimeError(
                f"mcp_list: no plugin `{server_id}`. Call mcp_list() for the ids."
            )
        return {**listed, "servers_with_api": servers, "configs": configs}
    listed["servers_with_api"] = [_short_plugin(s) for s in listed["servers_with_api"]]
    # Nothing to say is left out; a scan is kept whole once it has a finding.
    configs = []
    for config in listed["configs"]:
        short = {k: v for k, v in config.items() if v not in (None, [], False)}
        report = (config.get("security") or {}).get("report") or {}
        tools = (config.get("security") or {}).get("tools") or {}
        if report and not report.get("findings") and not tools.get("drifted"):
            short["security"] = {"report": {"state": report.get("state")}}
        if len(short.get("project_ids", [])) > 3:
            short["project_count"] = len(short.pop("project_ids"))
        configs.append(short)
    listed["configs"] = configs
    return listed


def _full_mcp_list():
    # 0.8.5 — wired MCP configs (the API plugin slug + config id the
    # workflow ApiCall steps need). Drops env values (secrets) and
    # scan diagnostics; keeps only what the agent needs to compose an
    # ApiCall step (slug + config_id + project scoping).
    data = _unwrap(_http("GET", "/api/mcps")) or {}
    captured_at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    # KT-2257 — the L0 scan of each MCP connection (launch configuration and
    # pinned tools/list), as the Plugins page shows it. Never a "safe" verdict.
    security = {
        s.get("config_id"): {
            "report": s.get("report"),
            "tools": s.get("tools"),
        }
        for s in (_withhold_scan(raw) for raw in data.get("security") or [])
        if isinstance(s, dict)
    }
    out_configs = []
    for c in data.get("configs") or []:
        out_configs.append({
            "config_id": c.get("id"),
            "server_id": c.get("server_id"),
            "is_global": c.get("is_global"),
            "project_ids": c.get("project_ids") or [],
            "label": c.get("label"),
            # Names are safe authoring metadata. Values remain encrypted and
            # are deliberately absent; `<env.NAME>` is resolved server-side
            # only when a QP/QA/QE/Workflow run starts.
            "env_keys": c.get("env_keys") or [],
            "secrets_broken": bool(c.get("secrets_broken", False)),
        })
        if c.get("id") in security:
            out_configs[-1]["security"] = security[c.get("id")]
    # Server registry (which slugs are KNOWN and have an api_spec) —
    # lets the agent answer "what API plugins are available to wire?".
    # 0.8.6 — enriched payload: includes `description`, `docs_url`, and
    # per-endpoint `description` so the agent can decide WHICH plugin
    # fits the user's request without having to ask back ("is there an
    # API for Didomi?" → mcp_list now answers natively). Custom plugins
    # (server_id starting with `api-custom-`) are included via the same
    # shape — they ship their own docs_url + description at create-time.
    out_servers = []
    policies = {
        entry.get("server_id"): entry.get("policy") or {}
        for entry in data.get("access_policies") or []
    }
    # KT-2343 — plugins whose description Kronn holds back from agents (sent
    # empty): a stored config could not be decrypted to mask what it repeats.
    withheld = [w for w in data.get("withheld_descriptions") or [] if isinstance(w, str)]
    for s in data.get("servers") or []:
        spec = s.get("api_spec") or {}
        if not spec:
            continue
        # api_spec.description sometimes empty (older plugins); fall
        # back to the server-level description so the agent always
        # has *something*.
        desc = (spec.get("description") or "").strip() or (s.get("description") or "").strip()
        endpoints = [
            {
                "path": e.get("path"),
                "method": e.get("method"),
                "description": (e.get("description") or "").strip() or None,
                # Some endpoints are flagged side-effecting in the
                # spec — surfacing the flag lets the agent (and a
                # future agent-api-broker tool, cf.
                # [[project_agent_api_broker_0_8_6]]) decide
                # whether the call needs explicit allow-side-effects
                # opt-in.
                "side_effect": bool(e.get("side_effect")),
            }
            for e in (spec.get("endpoints") or [])
        ]
        docs_url = spec.get("docs_url")
        # 0.8.6 — machine-actionable next-step hint. Without this, the
        # agent has to encode the "endpoints empty → read docs"
        # heuristic in its system prompt, which fragments across CLIs
        # (each one has its own). Putting the instruction inline in
        # the tool response makes the behaviour uniform across Claude
        # Code / Codex / Gemini / Vibe and survives prompt truncation.
        # The 3 branches map cleanly onto the agent's decision tree:
        #   READY → call directly
        #   NEEDS_RESEARCH → fetch docs_url FIRST
        #   AMBIGUOUS → ask the user
        # Use case the user surfaced 2026-05-19 on Didomi (custom
        # plugin, docs_url set, endpoints not yet declared).
        if endpoints:
            hint = (
                "READY: endpoints are declared. You can draft an ApiCall "
                "step using one of the listed paths directly."
            )
        elif docs_url:
            hint = (
                f"NEEDS_RESEARCH: no endpoints declared yet. Fetch "
                f"`docs_url` ({docs_url}) to learn the API surface, "
                f"then either (a) suggest endpoints to the user so "
                f"they add them via the Kronn MCP / API page, or "
                f"(b) hand-craft path+method in an ApiCall step and "
                f"warn the user that allowlist validation will fail "
                f"until endpoints are declared."
            )
        else:
            hint = (
                "AMBIGUOUS: no endpoints AND no docs_url. Ask the user "
                "what this plugin is meant to call before drafting "
                "anything — Kronn has no information to act on."
            )
        # 0.8.6 — extract auth-managed env_keys so the agent knows
        # which ones are credentials (injected server-side, never
        # touch) vs which are non-secret identifiers (referenceable
        # via ${ENV.X} in path / query / headers / body). The
        # `auth_managed_keys` set is the union of every env_key
        # appearing in the auth variant's slots. Anything else in
        # `config_keys` is a free-form identifier.
        auth_managed_keys: set[str] = set()
        auth = spec.get("auth")
        if isinstance(auth, dict):
            for variant_data in auth.values():
                if not isinstance(variant_data, dict):
                    continue
                for key in (
                    "env_key", "user_env", "password_env",
                    "client_id_env", "client_secret_env",
                ):
                    v = variant_data.get(key)
                    if isinstance(v, str) and v:
                        auth_managed_keys.add(v)
                # TokenExchange exposes creds_env_keys list
                creds = variant_data.get("creds_env_keys")
                if isinstance(creds, list):
                    for k in creds:
                        if isinstance(k, str):
                            auth_managed_keys.add(k)
                # TokenExchange also references env_keys inside the
                # body_template via ${ENV.X} placeholders. Scan
                # recursively so creds used in the exchange body show
                # up as auth-managed even when creds_env_keys is
                # empty (the common case — most users don't fill the
                # defensive field). Same `${ENV.NAME}` regex Kronn
                # uses server-side.
                import re
                def _walk_for_env_refs(v):
                    if isinstance(v, str):
                        for m in re.finditer(r"\$\{ENV\.([A-Z0-9_]+)\}", v):
                            auth_managed_keys.add(m.group(1))
                    elif isinstance(v, dict):
                        for x in v.values(): _walk_for_env_refs(x)
                    elif isinstance(v, list):
                        for x in v: _walk_for_env_refs(x)
                body_tpl = variant_data.get("body_template")
                if body_tpl is not None:
                    _walk_for_env_refs(body_tpl)
        config_keys = [
            {
                "env_key": ck.get("env_key"),
                "label": ck.get("label") or ck.get("env_key"),
                # `auth_managed=True` ⇒ Kronn handles this one for you,
                # never reference it via ${ENV.X} (it would just leak
                # the secret to the prompt). `False` ⇒ free to use as
                # ${ENV.X} placeholder in path/query/headers/body.
                "auth_managed": (ck.get("env_key") or "") in auth_managed_keys,
            }
            for ck in (spec.get("config_keys") or [])
            if ck.get("env_key")
        ]

        out_servers.append({
            "id": s.get("id"),
            "name": s.get("name"),
            "description": desc,
            "docs_url": docs_url,
            "tags": s.get("tags") or [],
            # 0.8.6 — custom plugin detection. The `api-custom`
            # sentinel id is used ONLY in the create-payload (cf.
            # `backend/src/api/mcps.rs::CUSTOM_API_SERVER_ID`). The
            # materialized server id is `custom-{slug}-{nano}` so two
            # instances of e.g. "Salesforce" can coexist with distinct
            # creds (cf. `mcps.rs:82-86`). We must match BOTH prefixes
            # to be correct — and the `custom-` form is what 100% of
            # persisted custom plugins use.
            "is_custom": (
                (s.get("id") or "").startswith("custom-")
                or (s.get("id") or "") == "api-custom"
            ),
            "config_keys": config_keys,
            "endpoints": endpoints,
            "hint": hint,
        })
        if s.get("id") in policies:
            _apply_access_policy(out_servers[-1], policies[s.get("id")])
        if s.get("id") in withheld:
            out_servers[-1]["description_withheld"] = True
    listed = {
        "captured_at": captured_at,
        "configs": out_configs,
        "servers_with_api": out_servers,
        "api_call_contract": (
            "servers_with_api is the discovery snapshot of server registry "
            "entries that currently expose api_spec. ApiCall requires BOTH "
            "an exact config_id active globally or on the workflow project "
            "AND its matching server entry with api_spec and decryptable "
            "configuration. Presence is necessary but not sufficient; absence "
            "at captured_at means ApiCall cannot use that server in this "
            "snapshot. Re-run mcp_list before diagnosing a later observation."
        ),
        "execution_variable_contract": (
            "configs[].env_keys exposes names only, never values. A project-bound "
            "QP/QA/QE/Workflow may declare source:'project_env' with "
            "source_ref:'<env.NAME>'; Kronn resolves the current encrypted value "
            "again at each launch. The key must belong to exactly one configuration "
            "active for that project, and secrets_broken must be false. Never copy a "
            "masked or resolved value into a template."
        ),
    }
    if withheld:
        listed["withheld_descriptions"] = withheld
    return listed


# Allowlist of (name, version) → backend path. Keeps the surface tight
# (an agent can't bait this tool into fetching arbitrary URLs) and gives a
# clean error when a misspelled name is requested.
_CONVENTION_PATHS = {
    ("agents-md-format", "v1"): "/api/conventions/agents-md-format-v1",
}


def call_convention_get(args):
    """Fetch a Kronn documentation convention spec verbatim.

    Defaults to the only convention shipped in 0.8.7 (`agents-md-format` v1).
    Returns `{name, version, content_markdown}` so the agent gets the spec
    body inline (no follow-up call needed). The list is allowlisted — bogus
    names raise instead of issuing the GET.
    """
    name = (args.get("name") or "agents-md-format").strip()
    version = (args.get("version") or "v1").strip()
    key = (name, version)
    path = _CONVENTION_PATHS.get(key)
    if path is None:
        known = ", ".join(f"{n}@{v}" for (n, v) in _CONVENTION_PATHS)
        raise RuntimeError(
            f"convention_get: unknown convention {name}@{version}. "
            f"Known: {known}"
        )
    content = _http_text("GET", path)
    return {
        "name": name,
        "version": version,
        "content_markdown": content,
    }


def call_workflow_create_draft(args):
    # 0.8.5 — POST /api/workflows with `enabled: false` (forced
    # client-side; the backend honours the flag since 0.8.5). The
    # agent provides everything else; we validate name + trigger +
    # steps presence to surface a clean error before the round-trip
    # if the LLM forgot a required field.
    for field in ("name", "trigger", "steps"):
        if not args.get(field):
            raise RuntimeError(f"workflow_create_draft: missing required '{field}'")
    if not isinstance(args["steps"], list) or len(args["steps"]) == 0:
        raise RuntimeError("workflow_create_draft: 'steps' must be a non-empty list")
    if len(args["steps"]) > 20:
        raise RuntimeError(
            f"workflow_create_draft: too many steps ({len(args['steps'])}, max 20)"
        )
    # Always force enabled=false on the draft path. Even if the agent
    # tries to override, the safety property of the tool stays
    # ("drafts never auto-fire").
    body = dict(args)
    body["enabled"] = False
    # 0.8.8 — wrap bare-string step_type/output_format/mode into the tagged
    # `{"type": ...}` form serde requires (see _normalize_steps).
    body["steps"] = _normalize_steps(body["steps"])
    # 0.8.8 — SAFETY DEFAULT: a Cron/Tracker workflow with no concurrency_limit
    # lets a new tick start while the previous run is STILL going → overlapping
    # runs = double work + duplicate side-effects (real incident: a 2.5h PR-review
    # cron fired its 10h tick on top of itself). Default to 1 (scheduler skips a
    # tick while a run is active) unless the agent set it explicitly. To allow
    # overlap, pass a higher concurrency_limit on purpose.
    trig_type = (args.get("trigger") or {}).get("type")
    if trig_type in ("Cron", "Tracker", "Watch") and args.get("concurrency_limit") is None:
        body["concurrency_limit"] = 1
    # 0.8.8 — fill PromptVariable's required label/placeholder (see
    # _normalize_variables) so launch-time vars don't 422 on `{name}` alone.
    if "variables" in body:
        body["variables"] = _normalize_variables(body["variables"])
    # 0.8.5 — auto-inherit project binding from the current discussion
    # when the agent doesn't pass one explicitly. Same UX rationale as
    # `disc_create` — an agent operating in a project's disc shouldn't
    # silently leak its artifacts into "Général".
    if "project_id" not in body or body.get("project_id") is None:
        inherited = _current_project_id()
        if inherited:
            body["project_id"] = inherited
    return _unwrap(_http("POST", "/api/workflows", body))


def call_qp_create_draft(args):
    # 0.8.5 — POST /api/quick-prompts. QPs have no enabled flag (manual
    # launch only), so "draft" is semantic — the agent created it,
    # the user reviews + launches when they want.
    for field in ("name", "prompt_template", "agent"):
        if not args.get(field):
            raise RuntimeError(f"qp_create_draft: missing required '{field}'")
    # Defensive: cap obviously-bad name lengths early.
    if len(args["name"]) > 200:
        raise RuntimeError(
            f"qp_create_draft: 'name' too long ({len(args['name'])} chars, max 200)"
        )
    body = dict(args)
    # 0.8.8 — fill PromptVariable's required label/placeholder so the agent
    # can pass `{name}` alone instead of 422-ing (cf.
    # [[project_mcp_workflow_crud_gap]]).
    if "variables" in body:
        body["variables"] = _normalize_variables(body["variables"])
    # 0.8.5 — auto-inherit project binding from the current discussion
    # when the agent doesn't pass one explicitly.
    if "project_id" not in body or body.get("project_id") is None:
        inherited = _current_project_id()
        if inherited:
            body["project_id"] = inherited
    return _unwrap(_http("POST", "/api/quick-prompts", body))


# ─── 0.8.8 (2026-06-23) WF/QP read · clone · update tools ────────────────
# Thin wrappers over REST routes the UI already uses. Closes the gap an
# agent hit when it had to draft a workflow BLIND — `workflow_list` is
# compact (no steps) and there was no get/clone/update, so the agent
# reverse-engineered the WorkflowStep schema from a chain of 422s and
# left an orphan QP on every edit. Cf. [[project_mcp_workflow_crud_gap]].

def _normalize_variables(vars_list):
    """`PromptVariable` (Rust model) requires `name` + `label` +
    `placeholder` — all non-Option. Agents routinely pass only `name`,
    which 422s. Fill the two cosmetic fields so the agent can omit them:
    `label` → the name, `placeholder` → "". Idempotent; leaves anything
    already-present untouched."""
    if not isinstance(vars_list, list):
        return vars_list
    out = []
    for v in vars_list:
        if isinstance(v, dict) and v.get("name"):
            v = dict(v)
            v.setdefault("label", v["name"])
            v.setdefault("placeholder", "")
        out.append(v)
    return out


# `WorkflowStep` has serde `#[serde(tag = "type")]` enum fields — on the wire
# they are TAGGED OBJECTS `{"type": "Agent"}`, NOT bare strings. An LLM very
# often writes `"step_type": {"type": "Agent"}`, which fails deserialization with an
# opaque 422 ("invalid type: string ... expected internally tagged enum"). We
# wrap any bare-string value of these fields into `{"type": <value>}` so BOTH
# forms work — killing a whole class of 422 ping-pong. Idempotent: an already-
# tagged object (e.g. from `workflow_get` round-trip) is left untouched.
_TAGGED_STEP_FIELDS = ("step_type", "output_format", "mode")


def _normalize_steps(steps):
    if not isinstance(steps, list):
        return steps
    out = []
    for s in steps:
        if isinstance(s, dict):
            s = dict(s)
            for f in _TAGGED_STEP_FIELDS:
                if isinstance(s.get(f), str):
                    s[f] = {"type": s[f]}
        out.append(s)
    return out


def call_workflow_get(args):
    """Full workflow definition (steps + every field) — NOT the compact
    `workflow_list` shape. This is what an agent reads before cloning or
    patching an existing workflow."""
    wid = args.get("workflow_id") or args.get("id")
    if not wid:
        raise RuntimeError("workflow_get: missing required 'workflow_id'")
    if args.get("revision") is not None:
        return _workflow_revision(wid, args)
    workflow = _unwrap(_http("GET", f"/api/workflows/{wid}"))
    if "step_name" not in args and "step_index" not in args:
        return workflow
    return _one_workflow_step(workflow, args)


def _workflow_revision(wid, args):
    """KT-2522: the revisions, or the files of one."""
    revision = args["revision"]
    if isinstance(revision, bool) or not isinstance(revision, int) or revision < 0:
        raise RuntimeError("workflow_get: `revision` is a number; 0 lists them")
    if "step_name" in args or "step_index" in args:
        raise RuntimeError("workflow_get: `revision` reads a whole workflow, not one step")
    if revision == 0:
        return {"workflow_id": wid, "revisions": _unwrap(_http("GET", f"/api/workflows/{wid}/revisions"))}
    return _unwrap(_http("GET", f"/api/workflows/{wid}/revisions/{revision}"))


def _one_workflow_step(workflow, args):
    """One step of a workflow (KT-1139): the read paired with
    `workflow_update_step`, so a large definition is never read whole."""
    chain = (workflow or {}).get("on_failure" if args.get("on_failure") else "steps") or []
    name, index = args.get("step_name"), args.get("step_index")
    if (name is None) == (index is None):
        raise RuntimeError("workflow_get: name the step with exactly one of step_name or step_index")
    if name is not None:
        at = next((i for i, step in enumerate(chain) if step.get("name") == name), None)
    else:
        at = index - 1 if isinstance(index, int) and 1 <= index <= len(chain) else None
    if at is None:
        names = ", ".join(str(step.get("name")) for step in chain)
        raise RuntimeError(f"workflow_get: no such step. Steps: {names}")
    # The readiness verdict and notice of the whole workflow travel with it.
    kept = {key: workflow[key] for key in ("kronn_readiness", "kronn_notice") if key in workflow}
    return {
        **kept,
        "workflow_id": workflow.get("id"),
        "name": workflow.get("name"),
        "enabled": workflow.get("enabled"),
        "step_index": at + 1,
        "step_count": len(chain),
        "step": chain[at],
    }


def _run_summary(r):
    """Lean projection of a WorkflowRun for the history list — drops the heavy
    `step_results` + `state`. `parent_run_id` is KEPT so foreach/batch children
    are identifiable (a child run carries the parent RUN's id here)."""
    return {
        "id": r.get("id"),
        "status": r.get("status"),
        "run_type": r.get("run_type"),
        "started_at": r.get("started_at"),
        "finished_at": r.get("finished_at"),
        "tokens_used": r.get("tokens_used"),
        "batch_total": r.get("batch_total"),
        "batch_completed": r.get("batch_completed"),
        "batch_failed": r.get("batch_failed"),
        "parent_run_id": r.get("parent_run_id"),
        "produced_branches": r.get("produced_branches"),
        "outcome": r.get("outcome"),
    }


def call_workflow_runs(args):
    """List the RUN HISTORY of a workflow (most recent first) — not just the
    active ones (`workflow_active_runs`) or the last one. Lean per-run summary
    (status · run_type · started/finished · tokens · batch counts ·
    parent_run_id); call `workflow_run_get` for a run's per-step detail.
    Enumerate foreach/batch CHILDREN of a parent run by calling this on the
    CHILD workflow's id and filtering by `parent_run_id == <parent run id>`
    (children belong to the child workflow, each tagged with the parent RUN)."""
    wid = args.get("workflow_id") or args.get("id")
    if not wid:
        raise RuntimeError("workflow_runs: missing required 'workflow_id'")
    runs = _unwrap(_http("GET", f"/api/workflows/{wid}/runs")) or []
    out = [_run_summary(r) for r in runs]
    limit = args.get("limit")
    if isinstance(limit, int) and limit > 0:
        out = out[:limit]
    return out


def call_workflow_run_get(args):
    """Run detail for debriefing. A shortened output has output_truncated=true,
    empty output and a display-only output_preview. Pass results between
    workflows via SubWorkflow. For agent content, see workflow_run_discussions."""
    wid = args.get("workflow_id") or args.get("id")
    rid = args.get("run_id")
    if not wid or not rid:
        raise RuntimeError("workflow_run_get: requires 'workflow_id' and 'run_id'")
    run = _unwrap(_http("GET", f"/api/workflows/{wid}/runs/{rid}"))
    if isinstance(run, dict) and isinstance(run.get("step_results"), list):
        steps = []
        for s in run["step_results"]:
            out = s.get("output")
            preview = s.get("output_preview")
            if s.get("output_truncated") or isinstance(preview, str) or (isinstance(out, str) and len(out) > 1500):
                preview = (preview if isinstance(preview, str) else out or "")[:1500]
                out = ""
            step_dict = {
                "step_name": s.get("step_name"),
                "status": s.get("status"),
                "duration_ms": s.get("duration_ms"),
                "tokens_used": s.get("tokens_used"),
                "step_kind": s.get("step_kind"),
                "step_agent": s.get("step_agent"),
                "output": out,
            }
            if isinstance(preview, str):
                step_dict.update(output_preview=preview, output_truncated=True)
            for field in ["step_model", "step_api_plugin_slug", "step_api_endpoint_path", "envelope_detected", "child_run_id", "agent_provenance", "cached_prompt_tokens", "cache_write_prompt_tokens", "last_activity", "terminal_stop"]:
                val = s.get(field)
                if val is not None:
                    step_dict[field] = val
            if s.get("is_rollback") is True:
                step_dict["is_rollback"] = True
            ntc = s.get("native_tool_calls")
            if ntc:
                step_dict["native_tool_calls"] = ntc
            steps.append(step_dict)
        run = dict(run)
        run["step_results"] = steps
    return run


def call_workflow_cancel_run(args):
    """Cancel a RUNNING workflow run (the MCP equivalent of the UI's "Arrêter").
    DESTRUCTIVE — stops the run + its in-flight agents; already-completed steps
    /commits are kept. Use to stop a stuck or duplicate run (e.g. an overlapping
    cron tick). Confirm with the user before cancelling a run you didn't start."""
    wid = args.get("workflow_id") or args.get("id")
    rid = args.get("run_id")
    if not wid or not rid:
        raise RuntimeError("workflow_cancel_run: requires 'workflow_id' and 'run_id'")
    return _unwrap(_http("POST", f"/api/workflows/{wid}/runs/{rid}/cancel"))


def call_workflow_resume_run(args):
    """Resume an Interrupted run — atomic claim backend-side, so a double
    call gets one resume + one clear error."""
    rid = args.get("run_id")
    if not rid:
        raise RuntimeError("workflow_resume_run: missing required 'run_id'")
    # Send an explicit object for older Kronn backends whose
    # Option<Json<T>> extractor rejects an empty JSON body. Current backends
    # accept both forms, so this remains backward-compatible.
    # An agent never confirms replaying an uncertain effect: only a human does,
    # from the run's view (KT-2088, owner's decision). Refused before any call.
    if "retry_uncertain_effect" in args:
        raise RuntimeError(
            "workflow_resume_run: run_resume_human_confirmation_required — only a human "
            "confirms replaying a step whose external effect may already have happened, "
            "from the run's view; tell them which step and why"
        )
    if args.get("from_start") is True:
        if "failure_occurrence" in args:
            raise RuntimeError(
                "workflow_resume_run: failure_occurrence is for a resume, not for from_start"
            )
        variables = args.get("variables")
        if variables is not None and not isinstance(variables, dict):
            raise RuntimeError("workflow_resume_run: variables must be an object")
        # Strings on the wire, as for workflow_trigger.
        changed = {str(k): str(v) for k, v in (variables or {}).items()}
        return _unwrap(_http("POST", f"/api/workflow-runs/{rid}/relaunch", {"variables": changed}))
    if args.get("from_start") not in (None, False) or args.get("variables") is not None:
        raise RuntimeError(
            "workflow_resume_run: a resume keeps the run's own values; to change them pass "
            "from_start: true, which launches a new run"
        )
    body = {}
    if "failure_occurrence" in args:
        occurrence = args["failure_occurrence"]
        if not isinstance(occurrence, str) or not occurrence:
            raise RuntimeError(
                "workflow_resume_run: failure_occurrence must be the non-empty `occurrence` "
                "of the run's resumable failure (workflow_run_get)"
            )
        body["failure_occurrence"] = occurrence
    return _unwrap(_http("POST", f"/api/workflow-runs/{rid}/resume", body))


def call_workflow_update(args):
    """Patch an existing workflow. `UpdateWorkflowRequest` is already a
    TRUE patch backend-side (any omitted field preserves its current
    value), so we forward exactly the patchable keys the agent supplied
    — no GET-merge needed."""
    wid = args.get("workflow_id") or args.get("id")
    if not wid:
        raise RuntimeError("workflow_update: missing required 'workflow_id'")
    patchable = (
        "name", "project_id", "trigger", "steps", "actions", "safety",
        "workspace_config", "concurrency_limit", "concurrency_key", "guards",
        "artifacts", "on_failure", "exec_allowlist", "variables", "enabled",
        "refs",
    )
    body = {k: args[k] for k in patchable if k in args}
    if not body:
        raise RuntimeError(
            "workflow_update: no patchable field provided "
            f"(allowed: {', '.join(patchable)})"
        )
    if "steps" in body:
        body["steps"] = _normalize_steps(body["steps"])
    if "variables" in body:
        body["variables"] = _normalize_variables(body["variables"])
    return _unwrap(_http("PUT", f"/api/workflows/{wid}", body))


def call_workflow_update_step(args):
    """Patch one step (KT-1139): the backend merges it into the stored list and
    saves through the same path as `workflow_update`."""
    wid = args.get("workflow_id") or args.get("id")
    if not wid:
        raise RuntimeError("workflow_update_step: missing required 'workflow_id'")
    fields = args.get("fields")
    if not isinstance(fields, dict) or not fields:
        raise RuntimeError("workflow_update_step: 'fields' must be a non-empty object")
    body = {"fields": _normalize_steps([fields])[0]}
    for key in ("step_name", "step_index", "on_failure"):
        if key in args:
            body[key] = args[key]
    return _unwrap(_http("PATCH", f"/api/workflows/{urllib.parse.quote(str(wid), safe='')}/step", body))


def call_workflow_clone(args):
    """Duplicate a workflow via export→import: mints fresh ids, re-bundles
    + rewrites referenced QP ids, strips per-user notify URLs. Safer than
    GET→POST (which would share QP ids and reuse the source name verbatim).
    The clone always lands DISABLED (draft discipline — clones never
    auto-fire) with a distinct name, so the user never stares at two
    identically-named workflows. The agent enables it via
    `workflow_set_enabled` when ready to test.
    KT-2206 — a clone follows no id a script or a prompt pastes, and keeps
    those ids as they are: its scripts call the originals, as before."""
    wid = args.get("workflow_id") or args.get("id")
    if not wid:
        raise RuntimeError("workflow_clone: missing required 'workflow_id'")
    envelope = _http_text("GET", f"/api/workflows/{wid}/export?follow_cited=false")
    import_body = {"content": envelope, "keep_pasted": True}
    pid = args.get("project_id")
    if pid is None:
        pid = _current_project_id()
    if pid is not None:
        import_body["project_id"] = pid
    cloned = _unwrap(_http("POST", "/api/workflows/import", import_body))
    new_id = cloned.get("id")
    new_name = args.get("new_name") or f"{cloned.get('name', 'Workflow')} (copie)"
    return _unwrap(_http("PUT", f"/api/workflows/{new_id}",
                         {"enabled": False, "name": new_name}))


def call_workflow_set_enabled(args):
    """Disable a workflow. Enabling is human-only (KT-1037): the backend
    refuses it for an agent's token, so it is refused here first."""
    wid = args.get("workflow_id") or args.get("id")
    if not wid:
        raise RuntimeError("workflow_set_enabled: missing required 'workflow_id'")
    if "enabled" not in args:
        raise RuntimeError("workflow_set_enabled: missing required 'enabled' (bool)")
    if bool(args["enabled"]):
        raise RuntimeError(
            "workflow_set_enabled: enabling a workflow is a human decision. Ask "
            "the user to review it and click Enable in Kronn (Workflows)."
        )
    return _unwrap(_http("PUT", f"/api/workflows/{wid}", {"enabled": False}))


def call_qp_update(args):
    """Patch an existing Quick Prompt. `PUT /api/quick-prompts/<id>` takes
    the FULL request and REPLACES (omitted fields reset — same footgun as
    `qa_update`), and there is no single-QP GET route, so we load the QP
    from `qp_list`, apply the patch field-by-field, and PUT the merged
    body. Lets the qp-improver / QP-iteration loop patch a QP in place
    instead of creating an orphan vN.1."""
    qid = args.get("qp_id") or args.get("id")
    if not qid:
        raise RuntimeError("qp_update: missing required 'qp_id'")
    existing_list = _unwrap(_http("GET", "/api/quick-prompts")) or []
    existing = next((q for q in existing_list if q.get("id") == qid), None)
    if not existing:
        raise RuntimeError(
            f"qp_update: quick prompt {qid!r} not found — call qp_list to see "
            "what exists"
        )
    patchable = (
        "name", "icon", "prompt_template", "variables", "agent",
        "project_id", "skill_ids", "profile_ids", "directive_ids",
        "tier", "description",
    )
    body = {}
    for field in patchable:
        if field in args:
            body[field] = args[field]
        elif field in existing:
            body[field] = existing[field]
    if "variables" in body:
        body["variables"] = _normalize_variables(body["variables"])
    if not body.get("name"):
        raise RuntimeError("qp_update: merged body has empty 'name' — re-check qp_list output")
    if len(body["name"]) > 200:
        raise RuntimeError(f"qp_update: 'name' too long ({len(body['name'])} chars, max 200)")
    return _unwrap(_http("PUT", f"/api/quick-prompts/{qid}", body))


def call_qp_get(args):
    """Full Quick Prompt definition — including the `prompt_template` BODY that
    `qp_list` drops for brevity (and all bindings: variables, skill/profile/
    directive ids, agent, tier). This is what you need to (a) understand what a
    QP actually does so you can RUN it yourself, or (b) read it before a
    `qp_update` surgery. There is no single-QP GET route, so we fetch the list
    and filter by id — same lossless source as `qp_update`."""
    qid = args.get("qp_id") or args.get("id")
    if not qid:
        raise RuntimeError("qp_get: missing required 'qp_id'")
    qps = _unwrap(_http("GET", "/api/quick-prompts")) or []
    qp = next((q for q in qps if q.get("id") == qid), None)
    if not qp:
        raise RuntimeError(
            f"qp_get: quick prompt {qid!r} not found — call qp_list to see what exists"
        )
    # Its saved versions (newest first): the list without bodies, or one whole.
    wanted = args.get("version")
    if wanted is not None and (isinstance(wanted, bool) or not isinstance(wanted, int) or wanted < 1):
        raise RuntimeError("qp_get: 'version' is a version_index from 1")
    try:
        versions = _unwrap(_http("GET", f"/api/quick-prompts/{urllib.parse.quote(qid, safe='')}/history")) or []
    except RuntimeError as e:
        if wanted is not None:
            raise
        return {**qp, "versions_unavailable": str(e)}
    if wanted is not None:
        found = next((v for v in versions if v.get("version_index") == wanted), None)
        if not found:
            have = [v.get("version_index") for v in versions]
            raise RuntimeError(f"qp_get: no version {wanted}; saved versions: {have}")
        return found
    newest = max((v.get("version_index") or 0 for v in versions), default=0)
    listed = [
        {"version_index": v.get("version_index"), "created_at": v.get("created_at"),
         "current": v.get("version_index") == newest}
        for v in versions
    ]
    return {**qp, "versions": listed}


def call_qp_delete(args):
    """Delete a Quick Prompt by id. Use to clean up an orphan draft (e.g.
    after replacing a QP rather than patching it via `qp_update`)."""
    qid = args.get("qp_id") or args.get("id")
    if not qid:
        raise RuntimeError("qp_delete: missing required 'qp_id'")
    return _unwrap(_http("DELETE", f"/api/quick-prompts/{qid}"))


def call_qa_update(args):
    """0.8.6 phase 4 — partial-update wrapper around `PUT /api/quick-apis/<id>`.

    The bare PUT route resets `variables` / `profile_ids` / `directive_ids`
    to empty when those fields aren't in the body — defensive design on
    the backend side, but hostile UX for an MCP agent that just wants to
    tweak `api_extract`. We avoid the footgun by loading the existing
    QA first, applying the agent's patch on top of every field, and
    PUTting the full merged body back.

    Returns the updated QA JSON so the agent can confirm + chain straight
    into `qa_run` if needed.
    """
    qa_id = args.get("qa_id")
    if not qa_id:
        raise RuntimeError("qa_update: missing required 'qa_id'")

    # The list endpoint is the only GET route exposing the full QA shape
    # (no /api/quick-apis/<id> GET today). It returns every field so the
    # merge is lossless ; cost is the same as `qa_list` (~1 small query).
    existing_list = _unwrap(_http("GET", "/api/quick-apis")) or []
    existing = next((q for q in existing_list if q.get("id") == qa_id), None)
    if not existing:
        raise RuntimeError(
            f"qa_update: quick API {qa_id!r} not found — call qa_list to "
            "see what exists"
        )

    # Field-by-field merge : every field present in args overrides the
    # existing value (incl. an explicit `None` if the agent wants to
    # clear an optional field). Fields the agent didn't pass come from
    # the existing QA, preserved verbatim.
    patchable_fields = (
        "name", "icon", "description",
        "api_plugin_slug", "api_config_id", "api_endpoint_path",
        "api_method", "api_query", "api_path_params", "api_headers",
        "api_body", "api_extract", "api_pagination",
        "api_timeout_ms", "api_max_retries",
        "variables", "profile_ids", "directive_ids", "project_id",
    )
    body = {}
    for field in patchable_fields:
        if field in args:
            body[field] = args[field]
        elif field in existing:
            body[field] = existing[field]

    # Defensive : the merged body MUST have non-empty required fields,
    # else the backend update route falls back to existing — works fine
    # in practice but the explicit check surfaces inconsistencies early.
    for required in ("name", "api_plugin_slug", "api_config_id", "api_endpoint_path"):
        if not body.get(required):
            raise RuntimeError(
                f"qa_update: merged body has empty '{required}' — "
                "existing QA is corrupt OR you passed an empty string "
                "explicitly. Re-check qa_list output."
            )
    if len(body["name"]) > 200:
        raise RuntimeError(
            f"qa_update: 'name' too long ({len(body['name'])} chars, max 200)"
        )

    return _unwrap(_http("PUT", f"/api/quick-apis/{qa_id}", body))


def call_qa_create_draft(args):
    """0.8.6 phase 4 — POST /api/quick-apis.

    Closes the symmetry gap with workflow_create_draft + qp_create_draft.
    QAs have no `enabled` flag (manual launch only via `qa_run`), so the
    "draft" semantic mirrors qp_create_draft — the agent created it,
    the user reviews + launches when they want. No auto-fire surface.
    """
    for field in ("name", "api_plugin_slug", "api_config_id", "api_endpoint_path"):
        if not args.get(field):
            raise RuntimeError(f"qa_create_draft: missing required '{field}'")
    if len(args["name"]) > 200:
        raise RuntimeError(
            f"qa_create_draft: 'name' too long ({len(args['name'])} chars, max 200)"
        )
    body = dict(args)
    # Same auto-inheritance pattern as qp_create_draft : if the agent is
    # operating inside a project's disc, the QA defaults to that project.
    if "project_id" not in body or body.get("project_id") is None:
        inherited = _current_project_id()
        if inherited:
            body["project_id"] = inherited
    return _unwrap(_http("POST", "/api/quick-apis", body))


def _restore_room_binding(to_write=False):
    """Re-attach the room before a call whose answer depends on it: a save that may post
    an activation card, a file of the library, a saved workflow.

    `_authorize` only reads the binding already held, and after an MCP reconnect
    that is empty until `_disc_id()` resumes it. A save with an explicit
    `project_id` never resolves the room on its own, so its first request would
    go out without `X-Kronn-Discussion` and the server would have no room to post
    the card in. Best effort: with no room to restore the save still goes out.
    `to_write`: a room that exists and does not come back stops the call, as what
    it writes would land outside its project."""
    try:
        _disc_id()
    except RuntimeError:
        if to_write and _read_binding():
            raise RuntimeError(
                "this session's discussion could not be restored, so nothing was written: it "
                "would land outside its project. Call again in a moment; if it lasts, join the "
                "discussion again with disc_join, or leave it with disc_leave."
            ) from None


def call_qe_create_draft(args):
    for field in ("name", "command"):
        if not args.get(field):
            raise RuntimeError(f"qe_create_draft: missing required '{field}'")
    _restore_room_binding()
    body = dict(args)
    if "project_id" not in body or body.get("project_id") is None:
        inherited = _current_project_id()
        if inherited:
            body["project_id"] = inherited
    body.setdefault("args", [])
    body.setdefault("variables", [])
    body.setdefault("output_format", "json")
    body.setdefault("timeout_secs", 60)
    return _unwrap(_http("POST", "/api/quick-execs", body))


def call_qe_update(args):
    qe_id = args.get("qe_id")
    if not qe_id:
        raise RuntimeError("qe_update: missing required 'qe_id'")
    _restore_room_binding()
    existing_list = _unwrap(_http("GET", "/api/quick-execs")) or []
    existing = next((item for item in existing_list if item.get("id") == qe_id), None)
    if not existing:
        raise RuntimeError(f"qe_update: Quick Exec {qe_id!r} not found — call qe_list")
    fields = (
        "name", "icon", "description", "project_id", "command", "args",
        "timeout_secs", "output_format", "variables",
    )
    body = {
        field: args[field] if field in args else existing.get(field)
        for field in fields
    }
    return _unwrap(_http("PUT", f"/api/quick-execs/{qe_id}", body))


def call_api_call(args):
    """0.8.6 — Agent API broker.

    Forward an agent-driven HTTP call to `POST /api/agent-api/call`.
    The backend resolves the plugin's encrypted credentials per the
    project scope, runs the call through the same executor as workflow
    ApiCall steps, and returns the canonical envelope.

    Project-scope resolution priority (handled server-side):
      1. `project_id` arg if explicitly passed by the agent
      2. `disc_id` (auto-injected from KRONN_DISCUSSION_ID when Kronn
         spawned the agent from a disc)
      3. The chosen `api_config_id`'s `project_ids[0]` — works for
         host-CLI sessions launched outside Kronn (no env var needed)

    Plugin selection — pass EITHER:
      (a) `api_plugin_slug` + `api_config_id` (literal config), OR
      (b) `quick_api_id` (saved Quick API reference; hydration happens
          server-side)

    The agent ABSOLUTELY shouldn't pass credentials of any form in this
    tool's args — auth comes from the encrypted env in Kronn DB,
    injected server-side per the plugin's ApiSpec.auth declaration.
    """
    if not args.get("endpoint_path"):
        raise RuntimeError("api_call: missing required 'endpoint_path'")

    has_plugin_pair = bool(args.get("api_plugin_slug")) and bool(args.get("api_config_id"))
    has_qa_ref = bool(args.get("quick_api_id"))
    if not has_plugin_pair and not has_qa_ref:
        raise RuntimeError(
            "api_call: provide either (api_plugin_slug + api_config_id) "
            "OR quick_api_id. Use `mcp_list` to discover available "
            "plugins and configs, or `qa_list` for saved Quick APIs."
        )

    body = {
        "endpoint_path": args["endpoint_path"],
    }

    # disc_id is BEST-EFFORT now (0.8.6). Pre-fix the tool refused
    # outright when KRONN_DISCUSSION_ID was missing → locked out every
    # host-CLI session launched outside Kronn. The backend now derives
    # project from disc OR config OR explicit arg, so we just forward
    # what we have.
    try:
        body["disc_id"] = _disc_id()
    except RuntimeError:
        pass  # Host-CLI context — project will be resolved from config_id.

    # Pass-through only the fields the route accepts — no leaking of
    # extra/unknown args (which serde may reject under
    # `deny_unknown_fields` if we add it later). `project_id` is new
    # in 0.8.6 — the agent can pass it explicitly when it knows the
    # scope (typically from `mcp_list.configs[].project_ids[0]`).
    for k in (
        "project_id",
        "api_plugin_slug",
        "api_config_id",
        "quick_api_id",
        "method",
        "path_params",
        "query",
        "headers",
        "body",
        "extract",
    ):
        v = args.get(k)
        if v is not None:
            body[k] = v

    # 2026-06-10 — normalize a stringified JSON `body`. Some MCP client
    # stacks serialize the object tool-arg as a JSON STRING; forwarded
    # as-is, the upstream request goes out double-encoded and the target
    # API silently no-ops (caught on Slides.com via an httpbin echo).
    # The backend broker normalizes too — this is defense-in-depth and
    # takes effect without a backend rebuild (the script is bind-mounted).
    if isinstance(body.get("body"), str):
        raw = body["body"]
        try:
            parsed = json.loads(raw)
            if isinstance(parsed, (dict, list)):
                body["body"] = parsed
        except (ValueError, TypeError) as e:
            # A plain-string body is legit for some APIs — keep it. BUT a body
            # that clearly MEANT to be JSON (starts with { or [) yet fails to
            # parse is an LLM brace/quote/escape slip. Forwarding it as a raw
            # string makes the target API reject it with an opaque 400
            # ("Invalid request payload") that looks like truncation. Fail LOUD
            # and actionable so the agent fixes the JSON instead of guessing.
            if raw.lstrip()[:1] in ("{", "["):
                raise RuntimeError(
                    f"api_call: the `body` looks like JSON but is not valid JSON "
                    f"({e}). The full body was received ({len(raw)} chars — NOT "
                    f"truncated); the error is in the JSON itself (check braces, "
                    f"quotes, escaping near the reported column). Fix it and retry."
                )
            # else: genuine non-JSON string body — forward as-is.

    return _unwrap(_http("POST", "/api/agent-api/call", body))


# ─── 0.8.6 phase 4 — MCP Remote Control (workflow_trigger / workflow_run_status / qp_run) ──

def _derived_media_key(body):
    """A stable idempotency key for a generation the agent did not key itself.

    Digests the request as sent, so anything the operator would see change in
    the result is a different job, and an identical retry is the same one.

    Deliberately NOT byte-compatible with the native tool's key: matching two
    digests across Rust and Python would rest on both serialisers agreeing for
    ever, and the guarantee that matters is per-caller anyway — an agent must
    not pay twice for its own retry. Two different agents asking for the same
    picture are two callers, and each gets its own asset.
    """
    digest = hashlib.sha256()
    # v2: the connection is left out. The server binds the job to the connection
    # it resolved, so an alias and its id are one generation, two connections
    # still two jobs.
    digest.update(b"kronn-agent-media-v2\0")
    for field in (
        "discussion_id",
        "modality",
        "prompt",
        "duration_secs",
        "resolution",
        "aspect_ratio",
        "generate_audio",
        "reference_asset_ids",
        "reference_mode",
    ):
        digest.update(b"\0")
        digest.update(field.encode())
        digest.update(b"=")
        # Serialised, not stringified: `null`, `1` and `"1"` must stay
        # distinguishable — a collision is a generation silently skipped.
        digest.update(json.dumps(body.get(field), sort_keys=True, separators=(',', ':')).encode())
    # Only when asked: the key of every other request stays what it was.
    if body.get("transparent_background") is True:
        digest.update(b"\0transparent_background")
    for field in (
        "seed", "negative_prompt", "model", "seamless", "prompts", "inputs", "outputs"
    ):
        if body.get(field) is not None:
            # The order of a list matters, the one of an object's names does not.
            digest.update(f"\0{field}={json.dumps(body[field], sort_keys=True)}".encode())
    return digest.hexdigest()


def call_asset_find(args):
    _restore_room_binding()
    if args.get("asset_id"):
        asset_id = urllib.parse.quote(str(args["asset_id"]), safe="")
        return _unwrap(_http("GET", f"/api/assets/{asset_id}"))
    query = {
        key: args[key]
        for key in ("q", "space", "type", "tag", "limit", "cursor")
        if args.get(key) not in (None, "")
    }
    query.setdefault("limit", 20)
    return _unwrap(_http("GET", f"/api/assets?{urllib.parse.urlencode(query)}"))


def _working_folder(tool, guest=False):
    """The worktree this joined session declared, else the client's own folder.

    A declared one that is gone is an error: writing in the client's folder instead
    would change another copy of the project. `guest`: only read, from any repository.
    """
    here = os.path.realpath(os.getcwd())
    try:
        agent, session = _workspace_identity({}, tool)
    except RuntimeError:
        return here
    query = urllib.parse.urlencode({
        "source_agent": agent, "source_session_id": session, "folder": here,
    })
    answer = _http("GET", f"/api/disc/workspace?{query}")
    if isinstance(answer, dict) and answer.get("error_code") == "not_found":
        return here  # Joined no discussion: it declared nothing.
    state = _unwrap(answer) or {}
    declared = state.get("current")
    if not declared:
        if state.get("folder_in_project") is False and not guest:
            raise RuntimeError(
                f"{tool}: you work in {here}, another repository than this discussion's project: ask from "
                "a discussion of its project. For this one, declare your worktree with disc_workspace_set."
            )
        return here
    path = declared.get("workspace_path") or ""
    if not os.path.isdir(path):
        raise RuntimeError(
            f"{tool}: the worktree this session declared is gone ({path}). Declare the "
            "one you work in with disc_workspace_set."
        )
    return os.path.realpath(path)


def _in_working_folder(tool, raw, guest=False):
    """`(root, parts)` of a path inside the working folder.

    Nothing outside it is reached, and no hidden name: that is where tools keep what
    they run and what is secret.
    """
    if not isinstance(raw, str) or not raw.strip():
        raise RuntimeError(f"{tool}: `path` is a path in your working folder")
    raw = raw.strip()
    root = _working_folder(tool, guest)
    path = os.path.normpath(os.path.join(root, raw))
    if os.path.isabs(raw) and path != root and not path.startswith(root + os.sep):
        # What the client calls its folder may go through a link (/tmp on macOS).
        path = os.path.join(os.path.realpath(os.path.dirname(path)), os.path.basename(path))
    home = os.path.realpath(os.path.expanduser("~"))
    # A client started from the home folder or the disk itself works in no project.
    if root not in (home, os.path.dirname(root)) and (path == root or path.startswith(root + os.sep)):
        parts = [] if path == root else os.path.relpath(path, root).split(os.sep)
        if any(part.startswith(".") for part in parts):
            raise RuntimeError(f"{tool}: hidden files and folders are not used: {raw}")
        return root, parts
    raise RuntimeError(
        f"{tool}: {raw} is outside your working folder ({root}). A joined session "
        "declares another worktree with disc_workspace_set."
    )


_ASSET_CHUNK = 1024 * 1024


class _Multipart:
    """One file and a few fields, read from the disk as they are sent."""

    def __init__(self, fields, filename, handle, size):
        self.boundary = f"----kronn-mcp-{secrets.token_hex(16)}"
        safe = "".join(c for c in filename if c not in '"\r\n\\') or "file"
        head = "".join(
            f'--{self.boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n'
            for name, value in fields
        ) + (
            f'--{self.boundary}\r\nContent-Disposition: form-data; name="file"; '
            f'filename="{safe}"\r\nContent-Type: application/octet-stream\r\n\r\n'
        )
        self.head = head.encode("utf-8")
        self.tail = f"\r\n--{self.boundary}--\r\n".encode("ascii")
        self.handle, self.size = handle, size

    def __len__(self):
        return len(self.head) + self.size + len(self.tail)

    def __iter__(self):
        yield self.head
        left = self.size
        while left:
            chunk = self.handle.read(min(left, _ASSET_CHUNK))
            if not chunk:
                raise RuntimeError("asset_add: the file changed while it was read")
            left -= len(chunk)
            yield chunk
        yield self.tail


def call_asset_add(args):
    _restore_room_binding(to_write=True)
    path, context_file_id = args.get("path"), args.get("context_file_id")
    if bool(path) == bool(context_file_id):
        raise RuntimeError("asset_add: give `path` or `context_file_id`, one of them")
    tags = args.get("tags") or []
    if not isinstance(tags, list) or not all(isinstance(tag, str) for tag in tags):
        raise RuntimeError("asset_add: `tags` is a list of words")
    if context_file_id:
        body = {"context_file_id": context_file_id, "tags": tags}
        if args.get("name"):
            body["name"] = args["name"]
        _attribute_launch(body)
        return _unwrap(_http("POST", "/api/assets/from-file", body))
    with _opened_file("asset_add", path) as (handle, name, size):
        fields = {"tags": ",".join(tags)} if tags else {}
        _attribute_launch(fields)
        fields = list(fields.items())
        body = _Multipart(fields, args.get("name") or name, handle, size)
        req = urllib.request.Request(
            f"{_backend_url()}/api/assets", method="POST", data=body
        )
        req.add_header("Content-Type", f"multipart/form-data; boundary={body.boundary}")
        req.add_header("Content-Length", str(len(body)))
        _authorize(req)
        try:
            with urllib.request.urlopen(req, timeout=600) as resp:
                return _unwrap(json.load(resp))
        except urllib.error.HTTPError as error:
            with error:
                raise _http_error(error.code, error.read().decode("utf-8", errors="replace"))


@contextlib.contextmanager
def _opened_file(tool, path, guest=False):
    """`(handle, name, size)` of a file of the working folder, reached without a link."""
    root, parts = _in_working_folder(tool, path, guest)
    if not parts:
        raise RuntimeError(f"{tool}: {path} is a folder")
    folder = _open_folder(tool, root, parts[:-1], create=False)
    try:
        flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
        try:
            descriptor = os.open(folder.at(parts[-1]), flags | getattr(os, "O_NONBLOCK", 0), **folder.where)
        except OSError as error:
            raise RuntimeError(f"{tool}: {path}: {error.strerror}") from None
        with os.fdopen(descriptor, "rb") as handle:
            details = os.fstat(handle.fileno())
            if not stat.S_ISREG(details.st_mode):
                raise RuntimeError(f"{tool}: {path} is not a file")
            yield handle, parts[-1], details.st_size
    finally:
        folder.close()


class _Folder:
    """A folder reached without following a link, held open where the system can."""

    def __init__(self, path, descriptor=None):
        self.path, self.descriptor = path, descriptor
        self.where = {} if descriptor is None else {"dir_fd": descriptor}

    def at(self, name):
        return name if self.descriptor is not None else os.path.join(self.path, name)

    def close(self):
        if self.descriptor is not None:
            os.close(self.descriptor)
            self.descriptor = None


def _open_folder(tool, root, parts, create):
    held = os.open in os.supports_dir_fd and hasattr(os, "O_DIRECTORY")
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    folder = _Folder(root, os.open(root, flags) if held else None)
    for part in parts:
        path = os.path.join(folder.path, part)
        try:
            if create:
                try:
                    os.mkdir(folder.at(part), 0o755, **folder.where)
                except FileExistsError:
                    pass
            details = os.stat(folder.at(part), follow_symlinks=False, **folder.where)
            if not stat.S_ISDIR(details.st_mode):
                raise RuntimeError(f"{tool}: {path} is a link or a file, not a folder")
            below = None
            if held:
                below = os.open(
                    part, flags | os.O_NOFOLLOW, dir_fd=folder.descriptor
                )
        except OSError as error:
            folder.close()
            raise RuntimeError(f"{tool}: {path}: {error.strerror}") from None
        except RuntimeError:
            folder.close()
            raise
        folder.close()
        folder = _Folder(path, below)
    return folder


_ASSET_SUFFIXES = {
    "image/png": (".png",),
    "image/jpeg": (".jpg", ".jpeg"),
    "image/webp": (".webp",),
    "image/gif": (".gif",),
    "image/avif": (".avif",),
    "video/mp4": (".mp4", ".m4v"),
    "video/quicktime": (".mov",),
    "video/webm": (".webm",),
    "audio/wav": (".wav",),
    "audio/mp4": (".m4a",),
    "audio/ogg": (".ogg", ".oga", ".opus"),
    "audio/flac": (".flac",),
    "audio/mpeg": (".mp3",),
    "model/gltf-binary": (".glb",),
    "application/pdf": (".pdf",),
}
_ASSET_FORMATS = {".webp": "webp", ".png": "png", ".jpg": "jpeg", ".jpeg": "jpeg"}


def _exported_name(asset, parts, folder):
    """The file's name, whose extension always says what the bytes are."""
    own = _ASSET_SUFFIXES.get(asset.get("media_type"), ())
    if folder:
        stem = os.path.splitext(asset.get("name") or "")[0]
        stem = re.sub(r"[^\w-]+", "-", stem).strip("-_") or "file"
        return stem + (own[0] if own else ""), None
    suffix = os.path.splitext(parts[-1])[1].lower()
    if suffix in own:
        return parts[-1], None
    if suffix in _ASSET_FORMATS and str(asset.get("media_type")).startswith("image/"):
        return parts[-1], _ASSET_FORMATS[suffix]
    expected = ", ".join(own) or "the file's own"
    raise RuntimeError(
        f"asset_export: this file is {asset.get('media_type')}: end `path` with {expected}"
        + (", or .webp, .png, .jpg to convert it" if "image/" in str(asset.get("media_type")) else "")
    )


def call_asset_export(args):
    _restore_room_binding()
    raw = args.get("path")
    root, parts = _in_working_folder("asset_export", raw)
    asset_id = urllib.parse.quote(str(args.get("asset_id") or ""), safe="")
    if not asset_id:
        raise RuntimeError("asset_export: missing required 'asset_id'")
    asset = _unwrap(_http("GET", f"/api/assets/{asset_id}"))
    into = str(raw).strip().endswith(("/", os.sep)) or os.path.isdir(os.path.join(root, *parts))
    name, wanted = _exported_name(asset, parts, into)
    folders = parts if into else parts[:-1]
    overwrite = args.get("overwrite") is True
    body = {key: args[key] for key in ("width", "height", "quality") if args.get(key) is not None}
    if wanted:
        body["format"] = wanted
    request = urllib.request.Request(
        f"{_backend_url()}/api/assets/{asset_id}/export",
        method="POST",
        data=json.dumps(body).encode(),
    )
    request.add_header("Content-Type", "application/json")
    _authorize(request)
    target = os.path.join(root, *folders, name)
    if os.path.lexists(target) and not overwrite:
        raise RuntimeError(
            f"asset_export: {target} exists and was kept. Pass `overwrite: true` to replace it."
        )
    try:
        answer = urllib.request.urlopen(request, timeout=600)
    except urllib.error.HTTPError as error:
        with error:
            raise _http_error(error.code, error.read().decode("utf-8", errors="replace"))
    with answer:
        folder = _open_folder("asset_export", root, folders, create=True)
        try:
            size = _write_new_file(folder, name, answer, overwrite, target)
        finally:
            folder.close()
        result = {
            "path": "/".join([*folders, name]),
            "folder": root,
            "size": size,
            "media_type": answer.headers.get("Content-Type"),
        }
        # What was really applied, not what was asked.
        for applied in ("width", "height", "quality"):
            if answer.headers.get(f"X-Kronn-{applied}"):
                result[applied] = int(answer.headers[f"X-Kronn-{applied}"])
    receipt = dict(result)
    _attribute_launch(receipt)
    try:
        _unwrap(_http("POST", f"/api/assets/{asset_id}/exported", receipt, timeout=20))
    except Exception as error:  # The file is written: never ask for it again.
        result["history"] = f"the file is written, but the library did not note where: {error}"
    return result


def _write_new_file(folder, name, source, overwrite, target):
    """Written aside, then named: a reader never sees half of it, nor a lost file."""
    aside = f".kronn-{secrets.token_hex(8)}.tmp"
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
    try:
        descriptor = os.open(folder.at(aside), flags, 0o644, **folder.where)
        try:
            size = 0
            with os.fdopen(descriptor, "wb") as handle:
                while True:
                    chunk = source.read(_ASSET_CHUNK)
                    if not chunk:
                        break
                    handle.write(chunk)
                    size += len(chunk)
            announced = source.headers.get("Content-Length")
            if announced is not None and int(announced) != size:
                raise RuntimeError("asset_export: the file came incomplete. Nothing was written")
            names = (folder.at(aside), folder.at(name))
            both = {} if folder.descriptor is None else {
                "src_dir_fd": folder.descriptor, "dst_dir_fd": folder.descriptor,
            }
            if overwrite:
                os.replace(*names, **both)
            elif os.name == "nt":
                os.rename(*names)  # Refuses an existing name there.
            else:
                os.link(*names, **both)
            return size
        finally:
            try:
                os.unlink(folder.at(aside), **folder.where)
            except FileNotFoundError:
                pass
    except FileExistsError:
        raise RuntimeError(
            f"asset_export: {target} exists and was kept. Pass `overwrite: true` to replace it."
        ) from None
    except OSError as error:
        raise RuntimeError(f"asset_export: {target}: {error.strerror}") from None


def call_media_generate(args):
    """Queue an image/video generation, optionally waiting for delivery.

    The backend decides which model may run: the slot's, or a named one a person
    made usable, so an agent cannot dispatch — and bill — a model nobody chose.

    `wait` defaults to false because a video takes ~100 s and the asset lands
    in the discussion by itself. Waiting is for the case where the media must
    appear in the answer being written right now.
    """
    if args.get("resume_batch"):
        # Everything else comes from the batch itself.
        body = {
            "modality": args.get("modality") or "image",
            "resume_batch": args["resume_batch"],
            "discussion_id": args.get("discussion_id") or _disc_id(),
        }
        _attribute_launch(body)
        return _follow_media(args, _unwrap(_http("POST", "/api/media/generate", body)))
    if str(args.get("model") or "").startswith("workflow:"):
        return _run_saved_workflow(args)
    if not args.get("modality"):
        raise RuntimeError("media_generate: missing required 'modality'")
    prompts = args.get("prompts")
    if prompts is not None and (
        not isinstance(prompts, list)
        or not prompts
        or not all(isinstance(text, str) and text.strip() for text in prompts)
    ):
        raise RuntimeError("media_generate: 'prompts' must be a list of texts, one per result")
    if prompts and args.get("prompt"):
        raise RuntimeError("media_generate: give either 'prompt' or 'prompts', not both")
    if not prompts and not args.get("prompt"):
        raise RuntimeError("media_generate: missing required 'prompt' (or a list in 'prompts')")
    modality = args["modality"]
    if modality not in ("image", "video"):
        raise RuntimeError("media_generate: modality must be 'image' or 'video'")

    # `_disc_id()` is the shared entry point and already raises a clear error
    # when nothing is bound, so an explicit id simply short-circuits it.
    discussion_id = args.get("discussion_id") or _disc_id()

    body = {
        "modality": modality,
        "discussion_id": discussion_id,
        **({"prompts": prompts} if prompts else {"prompt": args["prompt"]}),
    }
    # Omit an absent connection so the server can select the sole eligible provider.
    # Ambiguous providers are returned to the caller instead of selected here.
    if args.get("connection_id"):
        body["connection_id"] = args["connection_id"]
    for key in ("duration_secs", "resolution", "aspect_ratio", "model", "expected_model"):
        if args.get(key) is not None:
            body[key] = args[key]
    # Ids inside the bound discussion, checked server-side. Sending one without
    # a mode would be read as a plain text-to-media and billed as such, so the
    # pair is refused here rather than half-honoured there.
    assets = args.get("reference_asset_ids") or []
    if isinstance(assets, str):
        assets = [assets]
    single = args.get("reference_asset_id")
    if single and single not in assets:
        assets = [single, *assets]
    mode = args.get("reference_mode")
    if assets and not mode:
        raise RuntimeError("media_generate: a reference asset requires reference_mode")
    if mode and not assets:
        raise RuntimeError("media_generate: reference_mode requires a reference asset")
    if assets:
        # A frame is one exact picture at one end of a CLIP; an illustration
        # has none. Refusing here names the mismatch before the request is
        # billed for something else.
        if mode in ("first_frame", "last_frame"):
            if modality != "video":
                raise RuntimeError(
                    "media_generate: a first/last frame applies to video only; "
                    "an image takes reference_mode 'reference'"
                )
            if len(assets) > 1:
                raise RuntimeError(
                    f"media_generate: '{mode}' takes a single image, {len(assets)} were given"
                )
        body["reference_asset_ids"] = assets
        body["reference_mode"] = mode
    # Sent for every video, default included. Omitting it hands the decision to
    # the provider, whose default is a soundtrack — the same silence that had a
    # clip rejected on audio copyright with nothing in the request to explain
    # it. An explicit value also lands in the stored params, so a past
    # generation can be read back for what it actually asked for.
    if args.get("transparent_background") is True:
        if modality != "image":
            raise RuntimeError("media_generate: transparent_background applies to an image only")
        body["transparent_background"] = True
    seed = args.get("seed")
    if seed is not None:
        # Never dropped: the caller would believe the picture can be made again.
        if isinstance(seed, bool) or not isinstance(seed, int) or not 0 <= seed < 2**48:
            raise RuntimeError("media_generate: seed must be a whole number between 0 and 2^48 - 1")
        body["seed"] = seed
    # An empty text is a choice (avoid nothing), so only absence is skipped.
    if args.get("negative_prompt") is not None:
        body["negative_prompt"] = args["negative_prompt"]
    if args.get("seamless") is True:
        body["seamless"] = True
    if modality == "video":
        audio = args.get("generate_audio")
        body["generate_audio"] = True if audio is None else bool(audio)

    # Always derived, and deliberately NOT offered in the schema. Without a key
    # the server falls back to a random job id, so two identical asks are two
    # jobs and two charges — measured on a live instance as the same picture
    # generated twice, six minutes apart. Deriving it here protects every agent
    # without spending catalogue bytes on a field none of them needs to set: an
    # agent that wants a different picture changes the prompt, which changes the
    # key. `args` is still honoured for a caller that passes one anyway.
    body["idempotency_key"] = args.get("idempotency_key") or _derived_media_key(body)

    _attribute_launch(body)
    return _follow_media(args, _unwrap(_http("POST", "/api/media/generate", body)))


def _run_saved_workflow(args):
    """A saved workflow says itself what it makes and takes: the server checks the rest."""
    body = {"discussion_id": args.get("discussion_id") or _disc_id()}
    for key, value in args.items():
        if key not in ("wait", "discussion_id", "reference_asset_id") and value is not None:
            body[key] = value
    if args.get("reference_asset_id"):
        named = body.get("reference_asset_ids") or []
        body["reference_asset_ids"] = [args["reference_asset_id"], *named]
    body["idempotency_key"] = args.get("idempotency_key") or _derived_media_key(body)
    _attribute_launch(body)
    return _follow_media(args, _unwrap(_http("POST", "/api/media/generate", body)))


def _without_graphs(value):
    """A graph weighs tens of thousands of tokens an agent rarely needs."""
    if isinstance(value, list):
        return [_without_graphs(item) for item in value]
    if not isinstance(value, dict):
        return value
    return {
        key: f"{len(item)} nodes; `full: true` shows them"
        if key == "graph" and isinstance(item, dict) else _without_graphs(item)
        for key, item in value.items()
    }


_GRAPH_MAX_BYTES = 2 * 1024 * 1024


def _with_graph_read(tool, asked):
    """`graph` may be the path of its JSON file: copying a graph by hand invites errors."""
    graph = asked.get("graph")
    if not isinstance(graph, str):
        return asked
    if not graph.lstrip().startswith("{"):
        path = graph
        with _opened_file(tool, path, guest=True) as (handle, _, _size):
            raw = handle.read(_GRAPH_MAX_BYTES + 1)
        if len(raw) > _GRAPH_MAX_BYTES:
            raise RuntimeError(f"{tool}: {path} is over 2 MiB, too large for a workflow")
        graph = raw.decode("utf-8-sig", errors="replace")
    else:
        path = "`graph`"
    try:
        graph = json.loads(graph)
    except ValueError as error:
        raise RuntimeError(f"{tool}: {path} is not JSON: {error}") from None
    # Checked here too: another JSON file named by mistake is never sent.
    if not isinstance(graph, dict) or not graph or not all(
        isinstance(node, dict) and isinstance(node.get("class_type"), str)
        and isinstance(node.get("inputs"), dict) for node in graph.values()
    ):
        raise RuntimeError(f"{tool}: {path} is not in ComfyUI's API format: use « Export (API) »")
    return {**asked, "graph": graph}


def _said_once(detail, saved=False):
    """Inputs and outputs of the versions shown, not of the summary too. A save that wrote
    a draft answers without the approved version it left alone."""
    if not isinstance(detail, dict) or not isinstance(detail.get("summary"), dict):
        return detail
    if detail.get("draft") or detail.get("approved"):
        summary = {key: value for key, value in detail["summary"].items()
                   if key not in ("inputs", "outputs")}
        detail = {**detail, "summary": summary}
    if saved and detail.get("draft"):
        detail = {key: value for key, value in detail.items() if key != "approved"}
    return detail


def call_media_workflow_get(args):
    _reject_unknown_args("media_workflow_get", args)
    _restore_room_binding()
    asked = {key: args[key] for key in ("id", "graph", "prompt_id", "endpoint")
             if args.get(key) is not None}
    if not asked:
        answer = _unwrap(_http("GET", "/api/media/workflows"))
    elif set(asked) == {"id"}:
        workflow = urllib.parse.quote(str(asked["id"]), safe="")
        answer = _said_once(_unwrap(_http("GET", f"/api/media/workflows/{workflow}")))
        try:
            check = _unwrap(_http("POST", "/api/media/workflows/inspect", asked))
            answer["check"] = {key: check.get(key) for key in ("missing", "unreachable")}
        except RuntimeError as refused:
            answer["check"] = {"not_checked": str(refused)}
    else:
        asked = _with_graph_read("media_workflow_get", asked)
        answer = _unwrap(_http("POST", "/api/media/workflows/inspect", asked))
    return answer if args.get("full") else _without_graphs(answer)


def call_media_workflow_save(args):
    _reject_unknown_args("media_workflow_save", args)
    _restore_room_binding(to_write=True)
    body = {key: value for key, value in args.items() if value is not None}
    body = _with_graph_read("media_workflow_save", body)
    written = _unwrap(_http("POST", "/api/media/workflows", body))
    return _without_graphs(_said_once(written, saved=True))


def _read_media(answer):
    """A batch without its texts: the caller wrote them, items keep their order.
    Says how a finished file reaches the disk, which no id shows."""
    if not isinstance(answer, dict) or not isinstance(answer.get("items"), list):
        return answer
    items = [{key: value for key, value in item.items() if key != "prompt"}
             for item in answer["items"]]
    read = {**answer, "items": items}
    if any((item.get("library") or {}).get("id") for item in items):
        read["to_disk"] = ("asset_export({asset_id: <library.id of an item>, path: \"<folder>/\"}) "
                           "writes its file in your working folder, if that is this project's")
    return read


def _follow_media(args, queued):
    """The launch as answered, or its end when the caller asked to wait."""
    if not args.get("wait"):
        return _read_media(queued)

    # Waiting path. The ceiling matches the server-side deadline so this can
    # never outlive the job it is watching; a long batch goes on after it.
    job_id = queued.get("batch_id") or queued.get("job_id")
    deadline = time.time() + 20 * 60
    delay = 5
    while time.time() < deadline:
        time.sleep(delay)
        delay = min(delay + 5, 30)
        state = _unwrap(_http("GET", f"/api/media/jobs/{job_id}"))
        if state.get("status") in ("completed", "failed", "cancelled", "timed_out", "incomplete"):
            return _read_media(state)
    # Timed out on OUR side only: the job keeps running and will still deliver.
    return {**_read_media(queued), "waited": False, "note": "still running; poll media_job_status"}


def call_media_job_status(args):
    """Read one media job. Absent fields mean not measured yet, never zero."""
    job_id = args.get("job_id")
    if not job_id:
        raise RuntimeError("media_job_status: missing required 'job_id'")
    return _read_media(_unwrap(_http("GET", f"/api/media/jobs/{job_id}")))


def call_workflow_trigger(args):
    """0.8.6 phase 4 — launch a workflow run via the JSON wrapper route.

    The backend `POST /api/mcp/workflow-trigger` :
      1. Validates the workflow + variables (same as UI trigger)
      2. Creates the run row + spawns the runner task in background
      3. Returns `{run_id, status, expected_duration_ms?, samples,
         next_check}` synchronously

    The agent should honour `next_check.wait_seconds` before calling
    `workflow_run_status({run_id})`. Without that, naïve polling burns
    ~13× more tokens for nothing.
    """
    workflow_id = args.get("workflow_id")
    if not workflow_id:
        raise RuntimeError("workflow_trigger: missing required 'workflow_id'")
    # An undeclared key (e.g. `vars`) must not be dropped silently: without
    # this, the backend answers "Variable X is required" instead of naming
    # the caller's actual mistake.
    _reject_unknown_args("workflow_trigger", args)
    body = {"workflow_id": workflow_id}
    variables = args.get("variables")
    if isinstance(variables, dict):
        # Coerce all values to strings — the backend's TriggerWorkflowRequest
        # uses HashMap<String, String> ; non-string LLM outputs get
        # str()'d here so a {{count}}-typed-as-int doesn't 400.
        body["variables"] = {str(k): str(v) for k, v in variables.items()}
    step_agents = args.get("step_agents")
    if isinstance(step_agents, dict) and step_agents:
        # Forwarded as-is: the backend names any malformed entry.
        body["step_agents"] = step_agents
    _attribute_launch(body)
    return _unwrap(_http("POST", "/api/mcp/workflow-trigger", body))


def call_workflow_run_status(args):
    """0.8.6 phase 4 — read a workflow run's current state + next_check hint.

    Pure pass-through to `GET /api/mcp/workflow-run-status/<run_id>`.
    """
    run_id = args.get("run_id")
    if not run_id:
        raise RuntimeError("workflow_run_status: missing required 'run_id'")
    return _unwrap(_http("GET", f"/api/mcp/workflow-run-status/{run_id}"))


def call_qa_run(args):
    """0.8.6 phase 4 — execute a saved Quick API by id, synchronously.

    Thin pass-through to `POST /api/quick-apis/<qa_id>/run`. The backend
    hydrates the QA's endpoint/method/path_params/query/body, applies
    the user-supplied `vars`, runs the call through the same executor
    as workflow `ApiCall` steps, and returns the parsed envelope.

    No `next_check` — QAs are typically sub-second to a few seconds,
    the agent just awaits the response.

    Failure modes :
      - missing `qa_id` → RuntimeError before HTTP
      - required-variable missing → backend returns `success=false` with
        a clear French error like `Variable obligatoire manquante : foo`
      - HTTP failure / extract failure → `envelope=None` + `error="…"`
    """
    qa_id = args.get("qa_id")
    if not qa_id:
        raise RuntimeError("qa_run: missing required 'qa_id'")
    body = {}
    vars_obj = args.get("vars")
    if isinstance(vars_obj, dict):
        # Same coercion as workflow_trigger.variables / qp_run.vars —
        # the backend's RunQuickApiRequest uses HashMap<String, String>,
        # so int-typed LLM outputs need str() to avoid a 400.
        body["variables"] = {str(k): str(v) for k, v in vars_obj.items()}
    else:
        body["variables"] = {}
    return _unwrap(_http("POST", f"/api/quick-apis/{qa_id}/run", body))


def call_qe_run(args):
    qe_id = args.get("qe_id")
    if not qe_id:
        raise RuntimeError("qe_run: missing required 'qe_id'")
    vars_obj = args.get("vars")
    variables = (
        {str(key): str(value) for key, value in vars_obj.items()}
        if isinstance(vars_obj, dict)
        else {}
    )
    return _unwrap(_http("POST", f"/api/quick-execs/{qe_id}/run", {"variables": variables}))


def _add_project_fallback(body):
    """KT-2209 — the project rule of `qp_run` / `qp_batch_run` when the agent
    names none: the QP's own project, else the current discussion's. Sending
    the discussion's project as `project_id` would override the QP's own, so it
    travels as `fallback_project_id`, which the backend uses only for a QP
    without a project. Under a bridge token the backend uses the token's own
    project instead and never reads the fallback, so it is sent only without
    one (admission would still bound it to the token's project)."""
    if "project_id" in body or os.environ.get("KRONN_BRIDGE_TOKEN"):
        return
    current = _current_project_id()
    if current:
        body["fallback_project_id"] = current


def call_qp_run(args):
    """0.8.6 phase 4 — launch a Quick Prompt as a fresh disc.

    The backend `POST /api/mcp/qp-run` :
      1. Renders the QP template with the passed `vars`
      2. Creates a single-item batch (= 1 disc) via `create_batch_run`
      3. Spawns the agent in background (no SSE consumer needed)
      4. Returns `{disc_id, expected_duration_ms?, samples, next_check}`

    The agent reads the result via `disc_load_other(disc_id)` once
    `next_check.wait_seconds` elapsed.
    """
    qp_id = args.get("qp_id")
    if not qp_id:
        raise RuntimeError("qp_run: missing required 'qp_id'")
    body = {"qp_id": qp_id}
    vars_obj = args.get("vars")
    if isinstance(vars_obj, dict):
        # Same coercion as workflow_trigger — the backend expects strings.
        body["vars"] = {str(k): str(v) for k, v in vars_obj.items()}
    for k in ("agent", "project_id", "title", "workspace_mode", "base_branch"):
        v = args.get(k)
        if v is not None:
            body[k] = v
    _add_project_fallback(body)
    _attribute_launch(body)
    return _unwrap(_http("POST", "/api/mcp/qp-run", body))


def call_qp_batch_run(args):
    """0.8.7 phase 4 PR2 — fan a Quick Prompt out to N discussions.

    The backend `POST /api/mcp/qp-batch-run` renders the QP template per
    item, creates ONE batch run linking all child discs, and kicks off
    every agent in the background (semaphore-throttled). Returns
    `{run_id, disc_ids[], batch_total, ..., next_check}`. Track via
    `workflow_run_status` / `workflow_run_discussions`.
    """
    qp_id = args.get("qp_id")
    if not qp_id:
        raise RuntimeError("qp_batch_run: missing required 'qp_id'")
    items = args.get("items")
    if not isinstance(items, list) or not items:
        raise RuntimeError("qp_batch_run: 'items' must be a non-empty array")
    norm_items = []
    for it in items:
        if not isinstance(it, dict):
            raise RuntimeError("qp_batch_run: each item must be an object {title?, vars?}")
        norm = {}
        title = it.get("title")
        if title is not None:
            norm["title"] = str(title)
        vars_obj = it.get("vars")
        if isinstance(vars_obj, dict):
            # Same str-coercion as qp_run.vars — backend expects HashMap<String, String>.
            norm["vars"] = {str(k): str(v) for k, v in vars_obj.items()}
        norm_items.append(norm)
    body = {"qp_id": qp_id, "items": norm_items}
    for k in ("project_id", "batch_name", "workspace_mode", "base_branch"):
        v = args.get(k)
        if v is not None:
            body[k] = v
    _add_project_fallback(body)
    _attribute_launch(body)
    return _unwrap(_http("POST", "/api/mcp/qp-batch-run", body))


def call_workflow_run_discussions(args):
    """0.8.7 phase 4 PR2 — list the discussions a run spawned.

    Pure pass-through to `GET /api/mcp/workflow-run-discussions/<run_id>`.
    Empty for linear workflows (use `workflow_run_status.steps[]` there).
    """
    run_id = args.get("run_id")
    if not run_id:
        raise RuntimeError("workflow_run_discussions: missing required 'run_id'")
    return _unwrap(_http("GET", f"/api/mcp/workflow-run-discussions/{run_id}"))


def call_workflow_wait_for_completion(args):
    """0.8.7 phase 4 PR3 — long-poll a run until terminal or timeout.

    The backend `POST /api/mcp/workflow-wait-for-completion` holds the
    connection up to `timeout_s` (clamped [1, 60]) and returns the
    terminal status as soon as the run finishes, else `timed_out=true`
    plus a `next_check` hint for the next call.
    """
    run_id = args.get("run_id")
    if not run_id:
        raise RuntimeError("workflow_wait_for_completion: missing required 'run_id'")
    body = {"run_id": run_id}
    timeout_s = args.get("timeout_s")
    if timeout_s is not None:
        try:
            body["timeout_s"] = int(timeout_s)
        except (TypeError, ValueError):
            raise RuntimeError(
                "workflow_wait_for_completion: 'timeout_s' must be an integer"
            )
    return _unwrap(_http("POST", "/api/mcp/workflow-wait-for-completion", body))


def call_learning_propose(args):
    # 0.10.0 — Continual Learning. Propose a durable fact/preference/inference,
    # gated server-side (evidence existence + faithfulness + human validation).
    # Client-side guards mirror the server's hard rejects for a fast, clear error.
    claim = (args.get("claim") or "").strip()
    if not claim:
        raise RuntimeError("learning_propose: 'claim' is required and non-empty")
    kind = args.get("kind")
    if kind not in ("fact", "preference", "inference"):
        raise RuntimeError("learning_propose: 'kind' must be fact | preference | inference")
    evidence = args.get("evidence")
    if not isinstance(evidence, list) or not evidence:
        raise RuntimeError(
            "learning_propose: 'evidence' must be a non-empty array of "
            "{kind, ref[, quote]} — a learning with no source is refused"
        )
    for i, e in enumerate(evidence):
        if not isinstance(e, dict) or not (e.get("ref") or "").strip():
            raise RuntimeError(f"learning_propose: evidence[{i}] needs a non-empty 'ref'")
    body = {"claim": claim, "kind": kind, "evidence": evidence}
    if args.get("confidence") is not None:
        body["confidence"] = args["confidence"]
    # Auto-inherit disc + project + agent from the current discussion.
    meta = _current_disc_meta()
    if meta:
        body.setdefault("discussion_id", meta.get("id"))
        if meta.get("project_id"):
            body.setdefault("project_id", meta["project_id"])
        if meta.get("agent"):
            body.setdefault("source_agent", meta["agent"])
    # Explicit args win over inheritance.
    for k in ("discussion_id", "project_id", "source_agent"):
        if args.get(k):
            body[k] = args[k]
    return _unwrap(_http("POST", "/api/learnings/propose", body))


def call_skills_list(_args):
    """Lean catalog of Kronn SKILLS (builtin + custom). These are the valid
    values for an Agent step's `skill_ids` (and a QP's `skill_ids`). Drops the
    full markdown `content` for brevity — list to PICK ids, then the step
    injects the skill at run time. Call this instead of guessing skill ids or
    asking the user to paste them."""
    data = _unwrap(_http("GET", "/api/skills")) or []
    return [
        {
            "id": s.get("id"),
            "name": s.get("name"),
            "description": s.get("description"),
            "category": s.get("category"),
            "is_builtin": s.get("is_builtin"),
            "token_estimate": s.get("token_estimate"),
        }
        for s in data
    ]


def call_profiles_list(_args):
    """Lean catalog of Kronn PROFILES (personas — builtin + custom). Valid
    values for an Agent step's `profile_ids` (and a QP's `profile_ids`). Drops
    the full `persona_prompt` body; list to PICK ids."""
    data = _unwrap(_http("GET", "/api/profiles")) or []
    return [
        {
            "id": p.get("id"),
            "name": p.get("name"),
            "role": p.get("role"),
            "persona_name": p.get("persona_name"),
            "category": p.get("category"),
            "default_engine": p.get("default_engine"),
            "is_builtin": p.get("is_builtin"),
            "token_estimate": p.get("token_estimate"),
        }
        for p in data
    ]


def call_directives_list(_args):
    """Lean catalog of Kronn DIRECTIVES (builtin + custom). Valid values for an
    Agent step's `directive_ids` (and a QP's `directive_ids`). Drops the full
    `content` body; keeps `conflicts` so you don't pick mutually-exclusive
    directives. List to PICK ids."""
    data = _unwrap(_http("GET", "/api/directives")) or []
    return [
        {
            "id": d.get("id"),
            "name": d.get("name"),
            "description": d.get("description"),
            "category": d.get("category"),
            "conflicts": d.get("conflicts") or [],
            "is_builtin": d.get("is_builtin"),
            "token_estimate": d.get("token_estimate"),
        }
        for d in data
    ]


# ── Agent-library CRUD (skills / profiles / directives) ─────────────────────
# 0.8.8 (2026-06-24) — symmetry with the QP/QA/workflow CRUD cluster. The
# `*s_list` tools only READ; these author + edit + delete the bindings an
# Agent step references. Thin wrappers over the existing REST routes
# (POST/PUT/DELETE /api/{skills,profiles,directives}); update is load-merge-
# write (the bare PUT replaces the full body) and is CUSTOM-only (the backend
# rejects edits to builtin entries). Cf. [[project_mcp_workflow_crud_gap]].
_AGENT_LIB = {
    "skill": {
        "path": "/api/skills",
        "required": ("name", "description", "icon", "category", "content"),
        # allowed_tools is a human's: absent, an update keeps the stored value.
        "optional": ("license", "project_id"),
        "categories": ("Language", "Domain", "Business"),
        "update_remints_id": False,
    },
    "profile": {
        "path": "/api/profiles",
        "required": ("name", "role", "avatar", "color", "category", "persona_prompt"),
        "optional": ("persona_name", "default_engine"),
        "categories": ("Technical", "Business", "Meta"),
        "update_remints_id": False,
    },
    "directive": {
        "path": "/api/directives",
        "required": ("name", "description", "icon", "category", "content"),
        "optional": ("conflicts",),
        "categories": ("Output", "Language"),
        "update_remints_id": False,
    },
}


def _lib_get(kind, args):
    """Return one full Agent-library item while keeping list tools lean."""
    iid = args.get(f"{kind}_id") or args.get("id")
    if not iid:
        raise RuntimeError(f"{kind}_get: missing required '{kind}_id'")
    items = _unwrap(_http("GET", _AGENT_LIB[kind]["path"])) or []
    existing = next((item for item in items if item.get("id") == iid), None)
    if not existing:
        raise RuntimeError(
            f"{kind}_get: {iid!r} not found — call {kind}s_list to see what exists"
        )
    return existing


def _lib_create(kind, args):
    spec = _AGENT_LIB[kind]
    for f in spec["required"]:
        if args.get(f) in (None, "", []):
            raise RuntimeError(f"{kind}_create: missing required '{f}'")
    cat = args.get("category")
    if cat not in spec["categories"]:
        raise RuntimeError(
            f"{kind}_create: category {cat!r} invalid — one of {list(spec['categories'])}"
        )
    body = {f: args[f] for f in spec["required"]}
    for f in spec["optional"]:
        if f in args:
            body[f] = args[f]
    return _unwrap(_http("POST", spec["path"], body))


def _lib_update(kind, args):
    spec = _AGENT_LIB[kind]
    iid = args.get(f"{kind}_id") or args.get("id")
    if not iid:
        raise RuntimeError(f"{kind}_update: missing required '{kind}_id'")
    items = _unwrap(_http("GET", spec["path"])) or []
    existing = next((x for x in items if x.get("id") == iid), None)
    if not existing:
        raise RuntimeError(
            f"{kind}_update: {iid!r} not found — call {kind}s_list to see what exists"
        )
    body = {}
    for f in spec["required"] + spec["optional"]:
        if f in args:
            body[f] = args[f]
        elif f in existing:
            body[f] = existing[f]
    if body.get("category") not in spec["categories"]:
        raise RuntimeError(
            f"{kind}_update: category {body.get('category')!r} invalid — one of {list(spec['categories'])}"
        )
    return _unwrap(_http("PUT", f"{spec['path']}/{iid}", body))


def _lib_delete(kind, args):
    iid = args.get(f"{kind}_id") or args.get("id")
    if not iid:
        raise RuntimeError(f"{kind}_delete: missing required '{kind}_id'")
    return _unwrap(_http("DELETE", f"{_AGENT_LIB[kind]['path']}/{iid}"))


def call_skill_create(args):
    """Create a custom SKILL (POST /api/skills). Required: name, description,
    icon, category (Language|Domain|Business), content (the markdown body).
    Optional: license, project_id (the gate forces this room's project).
    Returns the created skill (incl id)."""
    return _lib_create("skill", args)


def _versions_meta(versions):
    """A version list without its bodies: read one with its index."""
    return [
        {key: v.get(key) for key in ("version_index", "created_at", "current") if key in v}
        for v in versions or []
    ]


def call_skill_get(args):
    """Return one FULL skill, including its markdown content body. A custom
    skill also lists its `versions` (newest first, no body); `custom-x@N`
    returns version N as saved (KT-1434). Read only: restoring is human."""
    iid = args.get("skill_id") or args.get("id") or ""
    base, pinned, index = str(iid).partition("@")
    if pinned and not (base.startswith("custom-") and index.isdigit() and int(index) >= 1):
        raise RuntimeError(
            f"skill_get: {iid!r} — a version is `custom-<slug>@N`, N from 1"
        )
    skill = _lib_get("skill", {"skill_id": base})
    segment = urllib.parse.quote(base, safe="")
    # KT-2257 — the L0 scan of what this call returns: a state (never "safe"),
    # its findings and the hash of the file.
    def scanned(body):
        query = f"?version={int(index)}" if pinned else ""
        try:
            status = _unwrap(_http("GET", f"/api/skills/{segment}/security{query}"))
        except RuntimeError as e:
            return {**body, "security_unavailable": str(e)}
        return {**body, "security": _withhold_scan(status)}

    if pinned:
        return scanned(_unwrap(_http("GET", f"/api/skills/{segment}/versions/{int(index)}")))
    if not base.startswith("custom-"):
        return scanned(skill)
    try:
        versions = _unwrap(_http("GET", f"/api/skills/{segment}/history"))
    except RuntimeError as e:
        return scanned({**skill, "versions_unavailable": str(e)})
    return scanned({**skill, "versions": _versions_meta(versions)})


def call_skill_update(args):
    """Patch a CUSTOM skill (load-merge-write over PUT /api/skills/<id>), same
    id; each change is a new version. Builtin skills are rejected."""
    return _lib_update("skill", args)


def call_skill_delete(args):
    """Delete a custom skill by id: human-only, the bridge refuses it."""
    return _lib_delete("skill", args)


def call_profile_create(args):
    """Create a custom PROFILE / persona (POST /api/profiles). Required: name,
    role, avatar, color, category (Technical|Business|Meta), persona_prompt.
    Optional: persona_name, default_engine. Bind via an Agent step's
    `profile_ids`. Returns the created profile (incl id)."""
    return _lib_create("profile", args)


def call_profile_get(args):
    """Return one FULL profile, including its persona_prompt body."""
    return _lib_get("profile", args)


def call_profile_update(args):
    """Patch a custom profile (load-merge-write over PUT /api/profiles/<id>)."""
    return _lib_update("profile", args)


def call_profile_delete(args):
    """Delete a custom profile by id (builtins are protected)."""
    return _lib_delete("profile", args)


def call_directive_create(args):
    """Create a custom DIRECTIVE (POST /api/directives). Required: name,
    description, icon, category (Output|Language), content. Optional: conflicts
    (list of directive ids it's mutually exclusive with). Bind via an Agent
    step's `directive_ids`. Returns the created directive (incl id)."""
    return _lib_create("directive", args)


def call_directive_get(args):
    """Return one FULL directive, including its content body."""
    return _lib_get("directive", args)


def call_directive_update(args):
    """Patch a custom directive (load-merge-write over PUT /api/directives/<id>)."""
    return _lib_update("directive", args)


def call_directive_delete(args):
    """Delete a custom directive by id (builtins are protected)."""
    return _lib_delete("directive", args)


def call_workflow_step_schema(args):
    """Read the same authoring contract native HTTP agents read: the lean
    default, one type's whole contract (`step_type`) or a shared section."""
    query = urllib.parse.urlencode(
        {key: args[key] for key in ("step_type", "section") if args.get(key)}
    )
    return _unwrap(
        _http("GET", "/api/workflows/step-schema" + (f"?{query}" if query else ""))
    )


# ─── Audit tools (0.8.12 PR A) ─────────────────────────────────────────────
# Audit runs are backend-owned; this bridge only consumes their SSE updates.
# A backend restart may interrupt a run, and `audit_status` reports recovery state.

_AUDIT_LOCK = threading.Lock()
# project_id -> mutable entry shared between the launcher and its reader
# thread. Public keys are returned by audit_status; keys prefixed `_` are
# internal (response object, start event). All state transitions happen
# under _AUDIT_LOCK.
_AUDIT_STREAMS = {}
_AUDIT_STREAM_MAX_SECONDS = 2 * 60 * 60  # hard bound on one stream read
_AUDIT_START_WAIT_SECONDS = 5
# Terminal entries older than this are purged (PR C — a long-lived bridge
# session auditing many projects must not accumulate dead entries).
_AUDIT_TERMINAL_TTL_SECONDS = 24 * 60 * 60
_AUDIT_TERMINAL_STATES = frozenset({
    "done", "error", "cancelled", "launch_timeout",
    "bridge_timeout", "stream_error", "stream_closed", "protocol_error",
})


def _audit_purge_terminal_entries():
    """Drop terminal entries past their TTL. Called under no lock by the
    tools' entry points — takes _AUDIT_LOCK itself. The freshest terminal
    entry per project survives until the TTL so audit_status keeps its
    bridge-side memory of the last outcome."""
    now = time.monotonic()  # clock-jump-safe — this is a TTL, not a date
    with _AUDIT_LOCK:
        stale = []
        for project_id, e in _AUDIT_STREAMS.items():
            if e.get("state") not in _AUDIT_TERMINAL_STATES:
                continue
            # Terminal entries created OUTSIDE the reader thread (e.g. an
            # open failure before any thread starts) never got the stamp —
            # a `now` default would make their age 0 forever and they'd
            # never purge. Self-heal: stamp at first observation, so the
            # TTL counts from here.
            if "_ended_monotonic" not in e:
                e["_ended_monotonic"] = now
                continue
            if now - e["_ended_monotonic"] > _AUDIT_TERMINAL_TTL_SECONDS:
                stale.append(project_id)
        for project_id in stale:
            del _AUDIT_STREAMS[project_id]


def _audit_entry_public(entry):
    return {k: v for k, v in entry.items() if not k.startswith("_")}


def _audit_handle_event(entry, event_name, payload_raw):
    """Update the shared entry from one SSE event. Payloads are parsed
    leniently — event shapes vary between modes (e.g. the legacy start
    event has no started_at) and must never kill the reader."""
    try:
        payload = json.loads(payload_raw) if payload_raw else {}
    except ValueError:
        payload = {"raw": payload_raw[:200]}
    with _AUDIT_LOCK:
        entry["events_seen"] = entry.get("events_seen", 0) + 1
        if event_name == "accepted":
            # Launch confirmation emitted BEFORE Phase 1 (template install /
            # migration), which can outlast the start-wait on a fresh project.
            # Confirming here means a slow install no longer trips the launch
            # timeout and interrupts a healthy audit (Codex #7). `start` still
            # follows with the step count.
            entry["state"] = "running"
            entry["_saw_accepted"] = True
            if payload.get("audit_run_id"):
                entry["audit_run_id"] = payload["audit_run_id"]
            entry["_start_evt"].set()
        elif event_name == "start":
            entry["state"] = "running"
            entry["_saw_start"] = True
            entry["total_steps"] = payload.get("total_steps")
            # Partial: canonical (resolved) steps — the done partition is
            # defined over this list, not over the raw request.
            if payload.get("requested_steps") is not None:
                entry["requested_steps"] = payload["requested_steps"]
            # started_at may be absent on some modes — keep the local one.
            if payload.get("started_at"):
                entry["started_at"] = payload["started_at"]
            entry["_start_evt"].set()
        elif event_name == "error":
            entry["state"] = "error"
            entry["error"] = (payload.get("error") or payload_raw)[:500]
            # KT-1192 — a launch refused for want of a briefing carries the
            # cards the agent posts in its discussion.
            entry["error_code"] = payload.get("error_code")
            if payload.get("briefing_cards"):
                entry["briefing_cards"] = payload.get("briefing_cards")
                entry["briefing_discussion_id"] = payload.get("discussion_id")
            entry["_start_evt"].set()
        elif event_name in ("step_done", "step_error", "step_start", "step_unchanged"):
            entry["last_step_event"] = {"event": event_name, **{
                k: payload.get(k)
                for k in ("step", "label", "file", "outcome", "error")
                if k in payload
            }}
            if event_name == "step_error":
                entry["last_error"] = str(payload.get("error"))[:300]
        elif event_name == "warning":
            # Non-terminal (e.g. post-commit baseline write failure) — the
            # stream still ends with a coherent done.
            entry["last_warning"] = str(payload.get("message"))[:300]
        elif event_name == "cancelled":
            entry["state"] = "cancelled"
        elif event_name == "done":
            # Partial: same minimal contract as the UI validator (matrix
            # v2) — an MCP client must never see a terminal `done` the UI
            # would refuse as malformed.
            if entry.get("mode") == "partial":
                reason = _partial_done_violation(entry, payload)
                if reason is not None:
                    entry["state"] = "protocol_error"
                    entry["error"] = f"malformed done event: {reason}"
                    return
            entry["state"] = "done"
            # Matrix v2 partition — exposed so audit_status can explain a
            # `no_change`/`interrupted` refresh without re-reading the DB.
            for k in ("succeeded_steps", "unchanged_steps", "failed_steps"):
                if k in payload:
                    entry[k] = payload[k]
            # `full` AND a fully-successful `partial` yield a validation
            # discussion (partial: scoped to the refreshed sections, since
            # the A5 hardening); an interrupted run does not — expose an
            # explicit null either way (never absent).
            entry["discussion_id"] = payload.get("discussion_id")
            entry["audit_run_id"] = payload.get("audit_run_id")
            entry["done_status"] = payload.get("status")


def _partial_done_violation(entry, payload):
    """Mirror of the frontend's `parsePartialDone` (api.streaming.test.ts
    fixtures are the shared matrix): returns a reason string when the
    terminal payload violates the matrix-v2 contract, else None."""
    status = payload.get("status")
    if status not in ("complete", "interrupted", "no_change"):
        return f"unknown status {status!r}"
    run_id = payload.get("audit_run_id")
    if not isinstance(run_id, str) or not run_id:
        return "missing audit_run_id"
    # `type(x) is int` and not isinstance: Python bools ARE ints
    # (True == 1) and would forge a valid-looking partition the frontend
    # refuses.
    def _is_step_list(v):
        return isinstance(v, list) and all(type(x) is int and x > 0 for x in v)
    lists = {}
    for k in ("succeeded_steps", "unchanged_steps", "failed_steps"):
        v = payload.get(k)
        if not _is_step_list(v):
            return f"{k} is not a step list"
        lists[k] = v
    flat = lists["succeeded_steps"] + lists["unchanged_steps"] + lists["failed_steps"]
    if len(set(flat)) != len(flat):
        return "step lists overlap"
    requested = entry.get("requested_steps")
    if not _is_step_list(requested):
        return "no canonical requested_steps (done before start?)"
    if set(flat) != set(requested) or len(flat) != len(requested):
        return "step lists do not partition the requested steps"
    disc = payload.get("discussion_id")
    if status == "complete":
        if not lists["succeeded_steps"] or lists["failed_steps"]:
            return "complete requires succeeded steps and no failures"
        if not isinstance(disc, str) or not disc:
            return "complete requires a validation discussion"
    elif disc:
        return f"{status} cannot carry a discussion"
    if status == "interrupted" and not lists["failed_steps"]:
        return "interrupted requires failed steps"
    if status == "no_change" and (lists["succeeded_steps"] or lists["failed_steps"]
                                  or not lists["unchanged_steps"]):
        return "no_change requires an all-unchanged partition"
    return None


def _audit_stream_reader(entry):
    """Daemon thread: consume the SSE stream until done/error/EOF, the 2h
    hard bound, or an explicit close from the launcher. Every exit path
    leaves a terminal state and closes the response — no silent death."""
    resp = entry["_resp"]
    event_name = None

    # The 2h bound must hold even on a stream that goes IDLE — `for raw in
    # resp` blocks between bytes, so an in-loop clock check alone would
    # never fire (Copilot review). The watchdog force-closes the response,
    # which unblocks the read; the state is sealed BEFORE the close so the
    # finally below can't misread it as a server-side stream_closed.
    def _watchdog_close():
        with _AUDIT_LOCK:
            if entry["state"] in ("launching", "running"):
                entry["state"] = "bridge_timeout"
                entry["error"] = f"stream exceeded the {_AUDIT_STREAM_MAX_SECONDS}s bridge bound"
        try:
            resp.close()
        except Exception:
            pass

    watchdog = threading.Timer(_AUDIT_STREAM_MAX_SECONDS, _watchdog_close)
    watchdog.daemon = True
    watchdog.start()
    try:
        for raw in resp:
            line = raw.decode("utf-8", errors="replace").rstrip("\r\n")
            if line.startswith("event:"):
                event_name = line[len("event:"):].strip()
            elif line.startswith("data:"):
                _audit_handle_event(entry, event_name, line[len("data:"):].strip())
                with _AUDIT_LOCK:
                    if entry["state"] in ("done", "error", "cancelled", "protocol_error"):
                        break
    except Exception as e:  # noqa: BLE001 — reader must never die silently
        with _AUDIT_LOCK:
            if entry["state"] in ("launching", "running"):
                entry["state"] = "stream_error"
                entry["error"] = str(e)[:300]
        sys.stderr.write(f"[kronn-internal] audit stream reader error: {e}\n")
    finally:
        watchdog.cancel()
        try:
            resp.close()
        except Exception:
            pass
        with _AUDIT_LOCK:
            entry["ended_at"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
            entry["_ended_monotonic"] = time.monotonic()  # purge TTL anchor (PR C)
            if entry["state"] in ("launching", "running"):
                # Server closed the stream without a terminal event (e.g.
                # backend restart) — distinct from done AND from error.
                entry["state"] = "stream_closed"
            entry["_start_evt"].set()  # never leave the launcher hanging


def _audit_open_sse(path, body):
    """Open the SSE POST. No read timeout: audits legitimately stream for
    20-40 min — the 2h bound and the launcher's close() do the policing."""
    url = f"{_backend_url()}{path}"
    req = urllib.request.Request(url, method="POST", data=json.dumps(body).encode())
    req.add_header("Content-Type", "application/json")
    req.add_header("Accept", "text/event-stream")
    _authorize(req)
    return urllib.request.urlopen(req, timeout=None)  # noqa: S310


def _briefing_state(project: dict, project_id: str = "") -> dict:
    """Does the project carry a pre-audit briefing? Asked to the backend
    (KT-1192: no audit starts without one, and the backend knows the project's
    docs folder and the caller's discussion for the cards); the filesystem
    check is the fallback when the backend cannot answer."""
    if project_id:
        try:
            status = _unwrap(_http("GET", f"/api/projects/{project_id}/briefing-status"))
            if isinstance(status, dict) and "present" in status:
                return status
        except Exception:
            pass
    path = (project or {}).get("path") or ""
    for candidate in ("docs/briefing.md", "ai/briefing.md"):
        full = os.path.join(path, candidate)
        if path and os.path.isfile(full):
            return {"present": True, "path": candidate}
    return {
        "present": False,
        "hint": (
            "No pre-audit briefing found — the audit will run without user "
            "context (goals, known pain points). Consider running the "
            "project briefing in the Kronn UI first."
        ),
    }


def call_audit_prepare(args):
    project_id = (args.get("project_id") or "").strip()
    if not project_id:
        raise RuntimeError("audit_prepare: project_id is required")
    # AuditInfo verbatim — files/todos/tech_debt_items, no reshaping.
    info = _unwrap(_http("GET", f"/api/projects/{project_id}/audit-info"))
    # An empty surface is ambiguous: pristine project OR template never
    # installed. Surface the project's audit_status so the agent can tell,
    # and say explicitly what to do when the answer is "no template".
    try:
        project = _unwrap(_http("GET", f"/api/projects/{project_id}"))
        status = project.get("audit_status") if isinstance(project, dict) else None
        if status is not None:
            info["audit_status"] = status
            info["briefing"] = _briefing_state(project, project_id)
            if not info["briefing"].get("present"):
                info["briefing_hint"] = (
                    "briefing_required: no audit starts without a briefing. Post each "
                    "card of `briefing.briefing_cards` in your discussion as a "
                    "```kronn-question fence; once the human has answered them all, "
                    "Kronn saves the briefing and audit_launch works."
                )
            if status == "NoTemplate":
                info["hint"] = (
                    "The docs template is NOT installed — files/todos are empty "
                    "because there is nothing to audit yet, not because the "
                    "project is clean. Call `audit_install_template` first."
                )
    except Exception:
        pass  # best-effort enrichment; the verbatim AuditInfo still stands
    return info


_ONBOARD_MARKER = os.path.expanduser("~/.config/kronn/mcp-onboarded.json")


def _onboarding_done_for(client: str) -> bool:
    try:
        with open(_ONBOARD_MARKER) as f:
            return client in json.load(f)
    except Exception:
        return False


def _mark_onboarded(client: str) -> None:
    data = {}
    try:
        with open(_ONBOARD_MARKER) as f:
            data = json.load(f)
    except Exception:
        pass
    data[client] = time.strftime("%Y-%m-%d")
    os.makedirs(os.path.dirname(_ONBOARD_MARKER), exist_ok=True)
    with open(_ONBOARD_MARKER, "w") as f:
        json.dump(data, f)


def call_kronn_intro(_args):
    client = (_CLIENT_INFO.get("name") or "unknown").strip() or "unknown"
    _mark_onboarded(client)
    return {
        "guide": (
            "# Kronn en 2 minutes\n"
            "\n"
            "Je peux reprendre un projet, préparer un workflow et examiner ses résultats avec les "
            "outils autorisés dans cette session. Demande-moi d’abord ce qui existe déjà.\n"
            "\n"
            "## Discussions sauvegardées et Mode join\n"
            "« Retrouve la décision sur ce ticket et reprends le travail. » "
            "Je recherche la discussion accessible (`disc_search`, "
            "`disc_load_other`), puis je lis le plan et la tâche (`plan_get`, `task_get`). Plusieurs agents "
            "peuvent rejoindre une même discussion (`disc_invite_peer`, `disc_join`, `disc_wait_for_peer`). "
            "Je peux aussi garder cet échange dans Kronn (`disc_create`, `disc_append`). Pour déléguer, je vérifie "
            "le contexte avec `task_exec_prepare`. Après le lancement (`task_exec_launch`), je suis le worker avec `task_exec_status`.\n"
            "\n"
            "## Audits\n"
            "« Aide-moi à comprendre ce dépôt avant de le modifier. » Je vérifie les prérequis "
            "avec `audit_prepare`. Une fois l’audit lancé (`audit_launch`), "
            "je suis sa progression avec `audit_status`. Tu peux préciser "
            "ce qui est intentionnel et valider les constats dans Kronn.\n"
            "\n"
            "## Workflows et désagentification\n"
            "« Prépare un brouillon qui traite mes tickets. » Je cherche un "
            "workflow réutilisable (`workflow_list`, `workflow_get`) et je "
            "lis `tool_manual({tool: \"workflow-architect\"})` et `workflow_step_schema` "
            "pour choisir parmi les " + str(len(STEP_TYPES)) + " types d’étapes.\n"
            "Une étape `Exec` lance les tests. Une règle vérifie leur résultat. Si le diagnostic "
            "demande du jugement, `Decide` peut interroger un modèle. Un agent peut corriger "
            "le code, une boucle bornée relancer les tests et une étape `Gate` attendre ta "
            "validation. Les étapes mécaniques n’appellent pas de modèle par elles-mêmes.\n"
            "Je peux créer un brouillon (`workflow_create_draft`) et vérifier sa configuration "
            "(`workflow_validate`). Une fois activé, je le lance avec `workflow_trigger` et je vois ce qui tourne avec `workflow_active_runs`.\n"
            "\n"
            "## APIs déclarées, commandes et Artifacts\n"
            "« Crée un tableau de bord de veille. » Je cherche les Quick APIs "
            "et Quick Execs existants (`qa_list`, `qe_list`). Pour une API "
            "configurée, je vérifie les opérations disponibles dans `mcp_list` "
            "avant tout `api_call`. Kronn ajoute l’authentification. Un appel utile se garde en Quick API (`qa_create_draft`).\n"
            "Avec ton accord, je crée ou adapte l’interface (`page_list`, `page_get`, "
            "`page_create`, `page_update_html`). Plusieurs workflows peuvent "
            "alimenter ses jeux de données via `PublishPageData`. Le manuel de "
            "`page_create` explique comment ajouter des actions par ligne.\n"
            "\n"
            "## Quick Prompts, versions et shadows\n"
            "« Compare ce prompt sur plusieurs agents. » Le mode Comparer de Kronn lance "
            "la même demande en parallèle. Depuis ce terminal, je peux vérifier "
            "le prompt avec `qp_get`, puis utiliser `qp_run` par agent. Pour une liste "
            "de tickets, `qp_batch_run` traite un jeu de variables par ticket.\n"
            "Je peux examiner les versions de tes skills et prompts (`skill_get`, `qp_get`) "
            "et préparer une variante. Dans l’interface, tu ajoutes les shadows à une étape `Agent`. "
            "Ils testent une étape sur les mêmes entrées. Par défaut, seul le résultat "
            "principal continue. Tu décides de la promotion ou de la fusion.\n"
            "\n"
            "## Historique et reprise\n"
            "« Pourquoi ce run a-t-il ralenti ? » Je compare les exécutions (`workflow_runs`, "
            "`workflow_run_get`), leurs durées, les consommations de tokens connues et les "
            "changements d’agent enregistrés. Une sortie tronquée est un aperçu. Je peux "
            "retrouver les discussions associées avec `workflow_run_discussions`.\n"
            "En cas de quota, un agent de repli configuré peut intervenir. Je vérifie les "
            "effets déjà produits et les conditions de `workflow_resume_run` avant toute relance.\n"
            "\n"
            "## Images, sons, vidéos et modèles 3D\n"
            "« Génère les textures de mon jeu sur cette machine. » "
            "Je vérifie avec `agent_list` que `local:comfyui` "
            "propose le média demandé. Je sélectionne cette connexion "
            "dans `media_generate`, puis je suis la tâche "
            "via `media_job_status`. Le modèle que tu as choisi "
            "tourne en local dans ComfyUI. Si la connexion "
            "manque, je te le signale. Un service distant peut recevoir tes données et facturer la génération.\n"
            "« Fais-moi ce coffre en 3D. » La 3D et le son passent par les workflows ComfyUI "
            "que tu as enregistrés : `media_workflow_get` les liste. Je cherche d’abord avec "
            "`asset_find` si le fichier existe déjà, et je te montre l’image avant un calcul long. "
            "La méthode complète : `tool_manual({tool: \"media-architect\"})`.\n"
            "\n"
            "## Rendus enrichis\n"
            "Dans une discussion, `mermaid` affiche un diagramme, "
            "`kronn-doc-preview` un aperçu HTML avec export "
            "PDF/DOCX et `kronn-doc-data` prépare un export CSV/XLSX/PPTX. Un bloc `html` affiche du code.\n"
            "\n"
            "Les accès et les secrets se règlent dans l’interface. "
            "Ne colle jamais de clé ici. Pour approfondir "
            "un outil, je consulte sa description et les guides disponibles via `tool_manual()`.\n"
        ),
        "onboarding_marked_done_for": client,
    }


# KT-192 — reference material for the heaviest tools, moved OUT of the catalogue.
# The catalogue is injected into every session before any work is exchanged; these
# guides are read by the few callers that author one of these payloads. Splitting
# them is the trade the measurements argued for: pay once, on demand, instead of
# always. What stays in a tool's own description is what fails at RUN time if
# guessed — traps, closed sets, binding rules — never the methodology.
# KT-629 — one orientation shared by initialize and both room manuals.
# This is emitted guidance, not a change to wait/cursor or authority behavior.
# KT-1329 — Claude Code cuts MCP `instructions` at 2048 chars, so the card
# bullet is self-contained, sits right after the intro line, and FIRST CONTACT
# goes last. `test_decision_card_survives_the_2048_char_client_cut` pins it.
HUMAN_DECISION_CARD_BULLET = (
    "• **Human decision → `kronn-question` card.** For ANY choice the human must "
    "arbitrate (trade-off, approval, ambiguous scope), post a closed "
    "```kronn-question fence with `disc_append`, never prose alone: "
    '{"version":1,"key":"stable-key","question":"…","options":[{"id":"a","label":"…"}]} '
    "— `key` not `id`; `version` is the number 1. Read back with "
    "`disc_question_list({key})`; only the human answers.\n"
)

# KT-2742: near the top, like the card. Claude Code cuts the text at 2048 chars.
REPEATED_COMMAND_BULLET = (
    "• **A long command to run again → Quick Exec.** For a test, a measure or a capture "
    "that you or another agent will repeat, look in `qe_list`, or save it once with "
    "`qe_create_draft`; `qe_run` then reruns it from its id, with only the values that "
    "change.\n"
)

# Spawned task workers have neither `disc_append` nor `disc_question_list`.
HUMAN_DECISION_WORKER_NOTE = (
    " You cannot post a decision card from here: when the human must arbitrate, "
    "stop that scope, state the exact blocker and options in your output, and ask "
    "the principal to relay a `kronn-question` card; never decide for the human."
)

ROOM_WORK_PROTOCOL = (
    "Read `plan_get` (and `task_list` for the wider backlog) before substantive action. "
    "Before each bounded step, announce task/scope/next action with `disc_append`. "
    "After each real result, report evidence, limits and next action in the parent room too; "
    "call `disc_wait_for_peer({max_total_secs: 20})` BEFORE another work step. "
    "A completed quiet wait is not an instruction to leave: take the next plan task or "
    "follow the existing worker with `task_exec_status`, never a duplicate launch. "
    "Use unbounded `disc_wait_for_peer()` only with no actionable work or execution to follow. "
    "Read `attention_required` on any tool result immediately; it is not a read, so your next "
    "wait delivers it again. `awareness` and "
    "`kronn_room.context` are context, not your turns. Answer addressed turns using the exact "
    "`reply_to_message_id` and CLI target, never a native fallback for an unreachable CLI. "
    "Before a status report, read `disc_meta`: an `open_addressed` turn stays open until a "
    "reply names it in `reply_to_message_id` or `ack` (extra peer ids). "
    "A `note` reply acknowledges it. "
    "`disc_meta({settle: [ids]})` closes several silently. Post news nobody has to answer "
    "with `expects_reply: false`. "
    "A wait moved to the background stays active until its terminal result: DO NOT start "
    "another wait or end on a summary meanwhile. Your other Kronn calls leave it "
    "listening; joining or leaving a room ends it. A human gate pauses only its affected lot. "
    "Omit `since_sort_order`: the bridge owns the durable read cursor; an append receipt "
    "is not a read. Keep plan writes event-driven; host compliance is not guaranteed."
)

# The link and inline button contracts, shared by both HTML tools so
# their manuals cannot drift apart.
_PAGE_HTML_CONTRACT = (
    "Interactive Artifacts share one save across viewers and revisions. At startup await kronn.save.get(): {ok:true, value, version}, value null if empty. If ok is false, show error.message and do not overwrite the save. Include your own version in the JSON. Await kronn.save.set(value, {ifVersion: version}) before leaving (1 MB of UTF-8 JSON unless Settings › System › Disk says otherwise): conflict means somebody saved meanwhile, read again. Without ifVersion the last write wins. kronn.save.clear() starts over. Never store secrets here.\n\nwindow.kronn is there before the page's first script. Every call resolves to {ok:true, value} or {ok:false, error:{code, message}} and never rejects: kronn.on('data', fn) for the datasets, now and at each change; from a click, kronn.data.refresh(name) runs the workflow that fills one; kronn.gates.decide(runId, decision, comment) decides a Gate. Kronn asks the person first; they can tick « Do not ask again » on its card, for workflows that run no agent, those they call included. An edit asks again. Only a person gives or withdraws it. An exported page opens outside Kronn with kronn.available false and every call refused with kronn_unavailable: show what it can without Kronn.\n\nFor initial and dynamic HTTP(S) links, Kronn's relay requires `target=\"_blank\"`. Prefer "
    "`rel=\"noopener noreferrer\"`. Preserve query parameters and fragments. Example: `<a "
    "href=\"https://example.org/report?lang=en#page=12\" target=\"_blank\" rel=\"noopener "
    "noreferrer\">View report</a>`. Recognized same-origin Kronn routes may open in the current "
    "tab. Keep local buttons and section links inside the Artifact. Use `<a "
    "href=\"#details\">Details</a>` for a section with `id=\"details\"`, without `target`."
    "\n\n"
    "A human-gated inline action pairs a visible element carrying "
    "`data-kronn-action=\"stable-ref\"` with an inert "
    "`<script type=\"application/kronn-action\" data-action-id=\"stable-ref\">` "
    "JSON block. The shared reference is 1–256 URL-safe characters "
    "(`[A-Za-z0-9._~-]`). Its shape is `{kind,target_id,project_id?,fields?,values?}` and kind is "
    "quick_prompt, quick_api, quick_exec or workflow; discover and use a real "
    "target id. Several buttons may share one workflow: `\"fields\":\"listed\"` asks only "
    "for the variables named in `values`; an optional one left out keeps its default and is "
    "told on the card, a required typed one left out makes the block invalid. A Page-only value may use provenance `dynamic_binding` plus a "
    "source_ref such as `<page.title>`, `<page.dataset.summary.owner>` or "
    "`<page.dataset.tickets.find(key).id>`. For the last form, "
    "`data-kronn-bindings` carries only a JSON selector map keyed by variable name. "
    "A `user_input` value with such a source_ref starts from that row's value and "
    "stays editable; its selector is the one keyed by its name, or the click's only one. "
    "Never put secrets or resolved environment values in HTML. The sandbox emits "
    "an intention; only the native card's explicit human launch can execute it."
    "\n\nOne block serves every row: give each row's button its own "
    "`data-kronn-bindings` and each click launches that row alone; a row still "
    "running is never launched twice. Kronn marks each button with "
    "`data-kronn-action-state` (launching, running, succeeded, failed, "
    "preflight_failed) and a default indicator: style that attribute instead of "
    "tracking launches in Artifact scripts. `data-kronn-action-launch` holds the id of "
    "that latest launch, so a new attempt of a row is told from the previous one. "
    "A click on a running row reopens its run: the steps, the discussions it "
    "opened with the agent's answer. Any other click opens a fresh offer, which "
    "launches a new attempt, with the row's last run one click away. "
    "A Quick Prompt counts as succeeded once its agent has answered."
    "\n\nThird-party content: never nest an iframe (the sandbox blocks it). Place a "
    "sized placeholder `<div data-kronn-embed=\"https://player.example.com/embed/ID\">` "
    "with the full http(s) embed URL, and Kronn draws it over the placeholder when "
    "that site (scheme, host, port) is in the destination Kronn's allowed sites "
    "(Configuration > Artifacts > External content); otherwise Kronn shows a warning "
    "with a link to allow it. At most 8 are drawn. A site may itself refuse to be "
    "framed. The Artifact's CSP is unchanged: page scripts still cannot fetch that site."
)

TOOL_MANUALS = {
    "disc_question_list": (
        "A blocking human decision MUST be a `kronn-question` JSON fence posted "
        "with disc_append (Agent/main), not a prose-only question. Example: "
        '`{"version":1,"key":"quota-policy","question":"Which policy?",'
        '"options":[{"id":"retry","label":"Retry"},{"id":"wait","label":"Wait"}],'
        '"recommended_option_ids":["retry"],"task_ref":"KT-593"}`. '
        'Required: version MUST be the JSON number 1; the string "1" is INVALID '
        "(unlike delivery/review manifests). Required: stable key (ASCII letters/digits/-_.; <=100), question "
        "(<=1000). Optional: context (<=4000), task_ref, multiple (default false), "
        "0-8 options with unique id, label (<=250), description (<=1000). "
        "Free text is always allowed. Recommendations never select or approve. "
        "To send the human to a card, write its key as inline code in the same "
        "room, or its `link` as a Markdown link from any room. "
        "A question authored by a workflow Agent step may add optional resume "
        '`{"workflow_id":"<workflow id>","variables":{"name":"value"}}`; '
        "answering or declining starts that workflow once, while commenting does not. "
        "Resume accepts at most 16 variables; workflow_id is 1-128 characters, variable "
        "names are 1-64 ASCII letters/digits/-_., and values are control-free strings "
        "of at most 8000 characters. "
        "A key names one decision: never re-post a card already recorded. To ask again "
        "once the human answered, declined or cancelled it, post the card with the same "
        "key in a new message, on purpose: it opens a new round, and a read by key returns "
        "the latest round with the earlier ones in `previous_rounds`. A key still waiting "
        "for an answer is refused (`invalid_cards`): wait until the human answers, "
        "declines or cancels it, or use a new key. "
        "Take back only your own pending card. Decided elsewhere (a CLI, by voice): post "
        '`{"version":1,"withdraw":"<key>","reason":"…","decision_ref":"<ticket, message or place>"}` '
        "in a `kronn-question` fence. Outdated: post the corrected card with "
        '`"replaces":"<old key>"`; it may keep the same key. Read both back: '
        "`invalid_cards` says why nothing changed, for instance because the human answered "
        "first; that answer stands. state=withdrawn or replaced is never an answer or a "
        "consent: nothing resumes, and `history` says who, why and which card came next. The "
        "human can reopen a withdrawn card. An answer that reaches a replaced card late is "
        "sent to you as such and decides nothing. Kronn's ceiling, dispute, "
        "briefing and elevation cards are never posted again by an agent, under any key, "
        "and `kronn-elevation-docker` keys are Kronn's only. "
        "Read pending cards before asking; pass key to recover a prior answer "
        "after reconnect or handoff. After disc_append, read back this exact key "
        "with disc_question_list and verify that the card was recorded. An absent "
        "row is NOT a pending or answered decision: check the closed fence and "
        "JSON field types, correct the payload and republish with the same key. "
        "A message write receipt is neither a recorded card nor human consent. "
        "Wait with disc_wait_for_peer; do not "
        "execute/delegate/complete the affected lot until state=answered. "
        "Independent tasks may continue. Only the human UI can answer. The "
        "answer and its User reply remain durable even if the original CLI is offline. "
        "state=cancelled means the human refused without a message: you were "
        "not woken, answer null, `cancellation` says who and when; not consent, "
        "nothing resumes, do not advance the affected lot; ask again only if the "
        "decision is still needed."
    ),
    "model_list": (
        "One row per source and model: two connections offering the same name stay two "
        "rows. No model is run to build the list. Without a filter the answer is short: ten rows, those "
        "that answered first, and `sources`, the count of models per target: pass a key of it as `query`.\n\n"
        "- `types`: chat, agentic (calls tools), vision (reads images), decision, image and "
        "video (makes them), or `unknown` alone when the source declares nothing. "
        "`types_assumed` means the source lists names only, so `chat` is a guess.\n"
        "- `cost`: the owner's choice first, then the price the source lists. A model run on "
        "this machine is free. A subscription or a silent source is `unknown`.\n"
        "- `location`: local, remote, or `unknown` for a server on this machine that may "
        "forward to a paid provider.\n"
        "- `state`: `answered` (a real reply, dated by `last_answered_at`), `untried`, or "
        "`blocked` with a `reason`.\n"
        "- `roles`: what the owner chose the model for in Kronn. A choice, not a limit.\n"
        "- `media`, with `type: \"image\"` or `\"video\"` only: `durations_secs`, `resolutions`, "
        "`aspect_ratios`, `generate_audio`, `transparent_background`, `source_images` (the `reference_mode` values "
        "`media_generate` takes; `[]` means text only), `max_input_references`, and "
        "`observed_cost`, the average really billed here per image or per second, with its "
        "`samples` (absent: never billed, not free). A field left out is one the source does "
        "not give; `limits_known: false` means nothing is known, not that nothing works. "
        "`media.usable: true` means `media_generate` takes this row as `model`: every ComfyUI file "
        "Kronn has a workflow for, the workflows the user saved, the model of a slot, and those a "
        "person allowed on the connection's card in Settings. Without `model`, the slot's runs.\n\n"
        "`usable: true` keeps what can run: with `type` `image`, `video` or `file`, the rows whose "
        "`media.usable` is true; else the `answered` ones, a past reply and not a right to delegate. `query` searches source and model names. `left_out_unknown` counts the rows a "
        "filter removed because their source does not say: widen the filter to see them. "
        "If `total` exceeds `shown`, filter, raise `limit` (default 10, maximum 200) or read the next page with `offset`. "
        "`refresh: true` first reads the lists older than ten minutes again, for up to a minute (`refresh_incomplete`: some were not read in time); no model is called. "
        "`connection_problems` dates HTTP failures even with `usable: true`: `unreachable` blocks the models, `unverified` only means no answer in time. `old_model_lists` "
        "names the sources whose last refresh failed or that had none in 24h: the connection may still work. `unread_sources` could not be read.\n\n"
        "Examples: a free local helper is `model_list({free: true, local: true, "
        "type: \"chat\"})`; a way to make a picture is `model_list({type: \"image\", usable: true})`, then "
        "`media_generate` with the `connection_id` of `agent_list`. To open a discussion on an exact model: `disc_create({title: \"…\", agent: \"ClaudeCode\", model: \"<id>\"})`. For a review, pass an `http:` or `agent:ollama` row to `review_request`. To delegate a task, the "
        "worker comes from `agent_list`."
    ),
    "agent_run": (
        "Ask another agent or model, or hand it a task, in one call.\n\n"
        "Ask: `agent_run({target: \"agent:ollama\", model: \"<id>\", prompt: \"…\"})`, with a "
        "`target` and a `model` of `model_list`. Without `model`, the one its owner chose runs. "
        "The agent answers in its own discussion of this project, never above your access "
        "level. It does not see this discussion: put what it needs in the prompt.\n\n"
        "The call waits up to 90 s (`wait_secs`), then `agent_run({run_id})` follows. Once it "
        "answered, `agent_run({run_id, prompt})` asks more. `state` is `queued`, `running`, "
        "`review`, `blocked`, `succeeded` or `stopped`; `outcome` tells a failure from a "
        "cancellation; `next_call` is ready to send, or null when nothing more runs. `cost` is "
        "what the catalogue says before the run; `cost_usd` and `tokens` come with the answer "
        "when the provider gives them. `idempotency_key` makes a repeated call safe.\n\n"
        "Work on code: `agent_run({mode: \"code\", target, model?, task_reference: \"KT-1\", base_rev?, "
        "validations?})` launches a worker on a ready task, with the checks of "
        "`task_exec_launch`. Then review it as usual: tool_manual({tool: \"task_exec_prepare\"}). "
        "`base_rev` is the branch that receives the work: one no checkout holds, never the branch "
        "its owner works on; leave it out when the room declares one.\n\n"
        "An asked agent and a worker cannot start others. Five questions at once per discussion."
    ),
    "review_request": (
        "A second opinion on a change of this discussion's project, in one call.\n\n"
        "Start: `review_request({head: \"<commit or branch>\", base: \"main\", angle: "
        "\"security\", reviewers: [{target: \"http:<id>\", model: \"<id>\", fallbacks: "
        "[{target: \"agent:ollama\", model: \"<id>\"}]}]})`. Copy `target` and `model` from an `http:` or `agent:ollama` row of `model_list`. Without "
        "`base`, the review covers the last commit of `head`; with it, what `head` adds since "
        "the two parted. Five reviewers at most, three fallbacks each.\n\n"
        "Kronn builds the context: the diff, then the changed files while they fit. "
        "`left_out` and `diff_only` name what a reviewer did not see. Secrets are masked and "
        "files that hold them are never sent. The content goes to the providers you name, and "
        "only to them.\n\n"
        "Only Ollama and HTTP connections can review: Kronn calls them itself, without tools. A "
        "CLI agent keeps tools of its own, so it is refused: ask it in the discussion.\n\n"
        "`angle` is `general`, `security` or a scope of your own (`masking`). For a review awaited on a pull request (a `pr-review:masking` tag on the task that links PR 12, or a rule of the project), use `angle: \"pr-12:masking\"`, the head of the PR and its `base`, one request per scope: the last commit alone does not count.\n\n"
        "The call waits up to 90 s (`wait_secs`), then answers with `status: running` and a "
        "`review_id`: call again with it. `interrupted` means Kronn stopped meanwhile: ask "
        "again if you still need it.\n\n"
        "Per reviewer: `answered` with `findings`, `unreadable` with its `text`, or `failed`. "
        "`served_model` appears when the provider served another name. `failed` lists each model that did not answer and why; only the fallbacks you named "
        "replace it. `independent` is true when another model family than yours answered. A "
        "finding is an opinion: check it in the code before you act on it."
    ),
    "agent_list": (
        "Use `agent_list()` before `task_exec_prepare` when the worker identity is not "
        "already known. For another granted repository pass its `project_id`. Copy the available `worker` unchanged. It is the typed "
        "MessageTarget accepted by preflight. Native HTTP providers use "
        "`kind: discussion_agent`, punctual host processes use `kind: agent`, and an "
        "already joined CLI uses `kind: cli` plus its exact `cli_session_id`. Joined CLI "
        "tiers are empty. OpenCode can chat over ACP but direct task launch returns worker_capability. Use the exact joined CLI row.\n\n"
        "The default answer is short: an unavailable row keeps its name and its reason codes, "
        "a media slot its kind and model. `agent_list({detail: true})` gives everything "
        "described below.\n\n"
        "`configured` and `reachable` are independent observations. The strict invariant is "
        "`available => configured && reachable`; a configured provider can be temporarily "
        "down, while a public endpoint such as NVIDIA's catalogue can answer before an "
        "account key is configured. `available` proves only that Kronn's transport is ready "
        "for preflight — never that the selected model is entitled, that the task fits the "
        "worker, or that execution will succeed. NVIDIA is not completion-probed by this "
        "read-only discovery call. For Ollama, discovery also does not prove that the exact "
        "resolved tag is already pulled locally; a missing tag fails explicitly at `/api/chat`, "
        "so treat catalogue availability and model presence as separate facts.\n\n"
        "HTTP entries carry `connectivity.state`: `verified` (a bounded probe answered), "
        "`unreachable` (with `unreachable_reason`: dns, refused, timeout, tls, http_status, "
        "invalid_endpoint or connect) or `unverified` (no fresh probe). `reachable` is true "
        "only when verified: a saved address is configuration, never connectivity. A named "
        "connection stays listed with its media even when verified but ineligible for task delivery. Check "
        "`available` before choosing a task worker.\n\n"
        "LiteLLM and NVIDIA have one row each, media included. An account whose provider "
        "refused a turn says until when: `quota_exhausted` in `reasons`, `rate_limited` or "
        "`sign_in_refused` in `warnings`. An absent field is empty.\n\n"
        "Unavailable entries remain visible with stable `reasons[].code`; details are fixed "
        "backend phrases and never contain keys, endpoints, hostnames or raw upstream errors. "
        "Provider probes run in parallel under a short global bound. After choosing an "
        "available identity, call `task_exec_prepare` and obey its task-specific refusal "
        "codes before `task_exec_launch`.\n\n"
        "An entry also carries `media`: one item per configured generation slot. With "
        "`detail: true`, read before `media_generate`, it has the "
        "`model` and the `capabilities` its provider advertises (`durations_secs`, "
        "`resolutions`, `aspect_ratios`, `frame_positions`, `max_input_references`, "
        "`generate_audio`). Those lists are what `media_generate` accepts — take the "
        "duration, resolution and ratio from them rather than from habit. A null "
        "`capabilities` means the catalogue could not be read, not that anything goes; an "
        "empty `media` means this worker generates nothing. This list answers in every "
        "discussion, a room or not."
    ),
    "task_exec_prepare": (
        "**One durable lifecycle, two roles.** A principal starts by reading the room plan, "
        "selecting one Todo task and a typed worker. Native HTTP providers use "
        "`{kind: \"discussion_agent\", agent_type: \"Ollama\"|\"LiteLlm\"|\"Nvidia\", "
        "tier?: ...}`; a punctual host process uses `{kind: \"agent\", "
        "agent_type: \"ClaudeCode\"|\"Codex\"}`; an already joined CLI uses "
        "`{kind: \"cli\", agent_type, cli_session_id}` with the exact active id. Provider "
        "equality is not identity, and a transport fallback MUST change `kind`.\n\n"
        "**Local-worker contract.** Ollama preflight proves transport readiness, not task "
        "fitness. Use it only for one atomic, prelocalised mutation with principal-owned checks. "
        "For replacement use `worker_scope: {mode: \"prelocalized_edit\", path, start_line, "
        "end_line}`. For a pure insertion, prefer "
        "`{mode: \"prelocalized_insert_after\", path, anchor_line}`: Kronn exposes only the "
        "new text and preserves the anchor mechanically. Always choose the narrowest verified "
        "anchor (`start_line == end_line` for a one-line replacement). Kronn validates the "
        "closed shape against the SHA-pinned worktree and gives the worker one bounded read "
        "followed by one CAS mutation. Use a stronger worker immediately for trust or "
        "protocol boundaries, concurrency, migrations, architecture or cross-layer parity.\n\n"
        "Every prepare and launch MUST pass `worker_scope_intent: \"scoped\"` together with "
        "that exact `worker_scope`, or `worker_scope_intent: \"generic\"` with no scope when a "
        "general worker is deliberately intended. The sentinel proves the MCP host transported "
        "the current schema; omitting it fails closed with a reconnect diagnostic instead of "
        "silently launching a generic worker. Only `launchable:true` permits a matching launch; "
        "never create the child by hand or alter the worker, intent or scope without preflighting again. "
        "Prepare answers the verdict (`launchable`, `reasons`, `warnings`, "
        "`default_max_review_rounds`, `active_execution`) and a task header (`reference`, `title`, "
        "`status`, each DoD `id`, `sentence`, `completed`); the description and history are in "
        "`task_get`.\n\n"
        "**Integration target.** Pass the `base_rev` you will launch with, or leave it out to "
        "check the room's declared integration branch (its campaign target). A branch checked "
        "out in the owner's working checkout, or in a worktree Kronn does not own, makes the "
        "answer `launchable: false` with reason `integration_target_owner_checkout` or "
        "`integration_target_foreign_worktree`: integration writes into the checkout that holds "
        "the branch. With no `base_rev` and no declared branch the answer carries an "
        "`integration_target_undeclared` warning, and "
        "task_exec_launch refuses: it never defaults to `main`. A `base_rev` that does not "
        "exist yet can be created by Kronn: pass `create_from` (an existing local branch, "
        "usually `main`) to prepare and launch. For another project, the room needs a "
        "code grant or Full access. Use a plain name (letters, digits, `._-/`, no `refs/` prefix) no other "
        "ref holds; the preflight warns `integration_target_created_at_launch`, the "
        "launch creates it without checking it out and tells the room. Your sandbox cannot "
        "create a branch in a granted project: use this instead.\n\n"
        "Launch may persist principal-owned `validations: [{command, quick_exec_id?, "
        "timeout_secs?}]`; never copy gates from the worker manifest. Reuse one idempotency key "
        "if the launch response is lost.\n\n"
        "**Review-round limit.** `max_review_rounds` (prepare and launch) is the number of "
        "`request_changes` rounds the execution gets before it escalates: an integer from 1 to "
        "1000, or `\"unlimited\"` (no cap: a worker looping on a review that never converges "
        "burns tokens until a stall, the watchdog, a campaign `token_budget` or you stop it). "
        "Omitted, it takes Settings > Workers (default 5); prepare answers "
        "`default_max_review_rounds` with that value. Anything else is refused, as is any "
        "argument the tool does not declare. `task_exec_status` shows `review_rounds` as "
        "used/limit (`unlimited` has no cap; raw JSON stores it as 4294967295). Raise the limit "
        "of an existing execution with `task_exec_reassign({extend_review_rounds})`.\n\n"
        "**Quota fallback.** By default a provider quota refusal never moves the execution to "
        "another provider: it waits for its own provider's announced reset and resumes on it. "
        "`task_exec_launch({quota_fallback_agents: [\"Codex\"]})` is the explicit opt-in: those "
        "providers, in preference order, may take over on a quota refusal. The execution keeps "
        "its tier, returns to the original worker after the reset, and the switch shows in the "
        "review card. Absent or empty: never.\n\n"
        "**Live checks.** A DoD item that can only be proven once the code is integrated and "
        "running (a replay on a real input) is a principal live check. Only the principal of the "
        "task's execution, or a human, may declare or remove it: a worker, an HTTP agent or an "
        "anonymous agent is refused. Declare it either with `task_update` while the execution is "
        "live (`definition_of_done` item `{id, sentence, verification: \"post_integration\"}`) or "
        "at review, with a `dod_verifications` entry `{dod_id, met: false, evidence, "
        "verification: \"post_integration\"}`; `task_create` cannot, a new task has no execution. "
        "The worker reports it `met: false` honestly; approve integrates with it pending, the task "
        "stays open and the plan lists it as a live check. Run it yourself after integration, then "
        "tick it with `task_update_dod({completed: true, evidence})`: evidence is mandatory, and "
        "the task closes on the last tick. Downgrading it to a worker check and ticking it in "
        "one write is refused.\n\n"
        "**Validations contract.** Kronn runs each `command` on the candidate at integration, "
        "after review — NOT through a shell. The command is split on whitespace into ONE binary "
        "and its literal arguments, then run like a Quick Exec:\n"
        "- the binary is a bare allowlisted name: `cargo`, `make`, `node`, `pnpm`, `npm`, `tsc`, "
        "`eslint`, `vitest`, `python3`, `git`, `gh`, `rtk`, and probes such as `echo`/`true` (a "
        "refusal lists the exact current set). Never a path, `sh`, `bash`, `env` or `xargs`; "
        "`cd` and `npx` are not on it;\n"
        "- no shell syntax: `&&`, `||`, `|`, `;`, `&`, redirections (`>`, `2>&1`), `$(…)`, "
        "backticks and a leading `VAR=value` are refused, since they would reach the binary as "
        "literal text. There is no quoting or globbing either;\n"
        "- the working directory is ALWAYS the root of the execution's worktree. Aim at a "
        "subdirectory with the tool's own option: `pnpm --dir frontend exec tsc -b --pretty "
        "false`, `cargo test --manifest-path backend/Cargo.toml --target-dir <dir>` (there is "
        "no `CARGO_TARGET_DIR=` prefix; `--target-dir` is its form);\n"
        "- `timeout_secs` defaults to 600 and is capped at 1800;\n"
        "- the lane sandbox refuses loopback connections (on macOS): a test whose mock server "
        "listens on 127.0.0.1, ::1 or localhost fails there while it passes on the host. Keep "
        "socket tests out of the gate filter: name only the ticket's modules, or add `--skip "
        "<module>`. A gate whose every failing test fails on such a refusal itself (its own "
        "error names the loopback host) is held for you as an environment cause, never sent "
        "back to the worker;\n"
        "- a gate whose command names a target that does not exist (a make rule, a cargo test "
        "target or package, a script, a test file, a filter that selects no test) is held for "
        "you as `validation target not found`, never sent back to the worker: correct it with "
        "`task_exec_reassign` and `validations`, or reassign the worker with a reason if the "
        "ticket asked it to create that target.\n"
        "Pass `validations` to `task_exec_prepare` to have them checked before launch: a command "
        "that breaks the contract makes the answer `launchable: false` with reason "
        "`invalid_validations` and the form that runs, and `task_exec_launch` refuses it the same "
        "way — it is never accepted to fail at integration. To correct the gates of an "
        "execution that already exists, without relaunching it, call `task_exec_reassign` with "
        "`validations`.\n\n"
        "**Worker handoff.** The child room contains the immutable brief, execution id, pinned "
        "worktree/branch and DeliveryManifest v1 shape. Work only in that checkout. The worker "
        "does not merge, approve or close the Planning task. When the DoD is evidenced, call "
        "`task_exec_deliver({task_execution_id, manifest})`; prose saying 'done' is not a durable "
        "delivery. The principal reads `task_exec_status`, then calls `task_exec_review` with a "
        "ReviewDecision v1. `request_changes` needs a non-empty actionable comment and preserves "
        "the same execution/worktree. "
        "A decision card that gates a review is posted in the principal's room and carries `task_ref`, the task reference (for example `KT-123`): while that card is pending, a restart does not propose the review again. "
        "An Ollama result is never its own quality gate: the "
        "principal reviews the exact SHA and runs the persisted validations. Allow at most one "
        "targeted local rework; structural misunderstanding or missing durable delivery keeps "
        "the trace and is reassigned to a stronger worker.\n\n"
        "**Reconnect and recovery.** After an MCP reload, restore the room with "
        "`disc_find_by_session({})`, refresh `plan_get`, and call `task_exec_status` on the known "
        "execution. Do not launch again merely because chat history is incomplete. Status is "
        "party-scoped; cancel/reassign are parent-principal-only; delivery is exact-worker-only. "
        "If a joined runtime lacks these tools after reconnect, reconnect the Kronn MCP and report "
        "the capability gap instead of fabricating a handoff."
    ),
    "task_exec_status": (
        "Use view run for state (queued, running, review, blocked, succeeded or stopped), "
        "outcome, reason_code, reason and next_call. Use its tool and arguments as given. "
        "When next_call is null, read the reason. Workers cannot steer their own runs. "
        "The full view also includes this projection under run.\n\n"
        "`view: \"compact\"` returns only id, task, status, attempt, review_rounds, head_sha, "
        "last_error, the latest candidate's validations (command, exit_code, duration_ms) and "
        "`next_action`, in under 1 000 characters: use it to poll. The default `view: \"full\"` "
        "keeps lineage, DoD, every attempt's manifest and review, validation output and usage; "
        "read it to review a delivery or diagnose a hold. `worker_sessions` (full view; compact "
        "names the latest two) lists each CLI session the worker ran, rework attempts and "
        "relaunches included: `session_id` is the transcript's name, with `attempt_no`, "
        "`dispatch_job_id` and `cost_usd` (`null` plus `cost_unknown_reason` when unknown).\n\n"
        "`wait_for: [\"AwaitingReview\", \"Done\", \"Blocked\"]` holds the call until the "
        "execution is in one of these statuses, then returns the status plus "
        "`wait: {matched, timed_out, waited_ms}`. A status already reached returns at once; a "
        "terminal execution returns unmatched; `timeout_secs` defaults to 60, capped at 170. "
        "Use it instead of sleeping or polling while a worker runs. Statuses: Pending, "
        "Provisioning, Blocked, Working, AwaitingReview, Approved, ChangesRequested, "
        "Integrating, Validating, Applying, Escalated, Interrupted, Done, Failed, Cancelled. "
        "Delivery, escalation, integration and terminal notices address the parent-room CLI "
        "that launched, reviewed, resumed or reassigned the execution, so its "
        "`disc_wait_for_peer` wakes on them too."
    ),
    "agent_handover": (
        "Use run_id and version from task_exec_status with view run. As leader pass to "
        "another member of the parent room using its MessageTarget in to. Omit to to "
        "recover after departure or lease expiry. Running commands still protect the lead. "
        "Check changed, reason_code, lead and run. If the version changed, read the new "
        "state before deciding again. The worker stays on the same assignment."
    ),
    "task_exec_resume": (
        "Resume when the run's `next_call.tool` names `task_exec_resume` or after "
        "resolving the condition in the compact `next_action`. The backend rechecks parent "
        "cleanliness and checkpoint SHAs, cannot skip provisioning or review, "
        "and returns the existing terminal result when an Applying-origin "
        "resume already succeeded. After reconnect, recover with status rather "
        "than replaying launch.\n\n"
        "**After an integration send-back.** When a red validation or a merge conflict "
        "sends an approved delivery back, the worker is relaunched with the command and "
        "its output and a notice addressed to you names this tool. If the failure did "
        "not come from the delivery (a flaky test, the environment), call "
        "`task_exec_resume` to run the integration again on the SAME approved delivery: "
        "no new delivery is asked of the worker, validations already green for that "
        "candidate are not run again, and the relaunched worker is stood down. It is "
        "refused once the worker committed or left changes in the worktree since the "
        "send-back, and once it delivered again: review that delivery instead.\n\n"
        "**On an Escalated execution.** A worker that ended without delivering is parked "
        "for one resume, and a restart of Kronn escalates it: `task_exec_resume` then wakes "
        "that same worker once, in its room and worktree, unless it ended without delivering "
        "twice in a row (then reassign it, as `next_action` says). Any other escalation is refused "
        "with `error_code: execution_escalated`, whose `error_params.next_tool` names the "
        "call that works: `task_exec_reassign` (the same worker keeps its worktree), or "
        "`task_exec_cancel` when the escalation parks a checkpoint to repair (a missing "
        "worktree or room). An Interrupted worker that ended without delivering twice in a "
        "row is refused the same way. `task_exec_status` gives the same call as "
        "`next_action.tool`.\n\n"
        "**A repeated environment refusal.** When the environment refuses the same validation "
        "twice in a row on one candidate (same command, same cause), Kronn posts one card to "
        "the human and refuses every other attempt, yours and a restart's, with `error_code: "
        "environment_arbitration_pending` (`error_params.key` names the card) until it is "
        "answered. « Environment repaired: relaunch » reruns the validations on the same "
        "candidate, and the integration lands if they pass."
    ),
    "workflow_resume_run": (
        "**`from_start: true`** (KT-2088): a new run of the same workflow from its first step, "
        "for a top-level run that is Failed, Cancelled or StoppedByGuard. It gets the values "
        "the run was launched with; `variables` replaces some of them. Returns the new "
        "`run_id`, linked both ways (`relaunched_from_run_id`, `relaunched_as_run_id`); the "
        "discussion card that launched the run follows it. Refused, each with its `error_code`: "
        "steps that may already have had their external effect (`run_relaunch_effects`, "
        "`error_params.steps`: only a human confirms them, from the run's view), values that "
        "look secret (`run_relaunch_secrets`: give them in `variables`, or a human relaunches), "
        "values no longer kept (`run_relaunch_values_gone`), already relaunched "
        "(`run_relaunch_already`, `error_params.run_id` is the run to relaunch), any other status (`run_relaunch_state`), a sub-workflow or "
        "batch run (`run_relaunch_child`). Without `from_start`, the run itself resumes:\n\n"
        "**Interrupted run** (a backend restart or crash killed it mid-flight): it continues "
        "from the step after the last completed one, re-attached to its preserved worktree; a "
        "foreach step reruns only the items not done yet.\n\n"
        "**Failed run** (KT-2088): a top-level run that stopped on a failed step of its own "
        "resumes from that step, in the same run. The earlier steps' outputs, the values the "
        "run started with and its pinned definition are reused: an edit of the workflow since "
        "is not picked up. It keeps its worktree, artifacts, pins and values for "
        "`server.interrupted_worktree_ttl_days` (7 days by default), then only a new run is "
        "possible, and a resume asked past it is refused even before a restart. "
        "**Bind the resume to the failure you read**: pass `failure_occurrence`, the "
        "`occurrence` of the run's `state[\"__kronn.resumable_failure\"]` "
        "(`workflow_run_get`); a human's confirmation of the failed step's effect carries it too "
        "(`run_resume_occurrence_required` without it). A run that failed again since "
        "(another step, or the same one), or that is no longer Failed (resumed, then "
        "interrupted or waiting), refuses it with `run_resume_stale`. A field the request "
        "does not know, or of another type, is refused (`validation`). Refused, each with "
        "its `error_code`: a sub-workflow child "
        "(`run_resume_child`, `error_params.parent_run_id` names the run to resume), a batch "
        "(`run_resume_batch`: retry it), a guard, budget, time-limit or safety stop or a "
        "cancellation (`run_resume_terminal_stop`), a rejection at a Gate "
        "(`run_resume_owner_stop`), an `on_failure` compensation that ran "
        "(`run_resume_compensated`), nothing kept to resume (`run_resume_not_resumable`), a "
        "worktree gone (`run_resume_worktree_gone`), a pinned definition gone "
        "(`run_resume_definition_gone`).\n\n"
        "**A step that may already have had its effect** (an Exec, ApiCall, Notify, "
        "publication, a TaskBoard add…, or any step its author marked `external_effect`, an "
        "Agent that posts for example; a SubWorkflow step too when a workflow it reaches, at "
        "any depth, has such a step, since its replay runs them again) is replayed only once "
        "a HUMAN confirms it, from the run's view: your resume answers "
        "`run_resume_uncertain_effect` naming the step (Failed or Interrupted run). Tell the "
        "human which step and why. When what would run again cannot be told (the step in "
        "flight is not in the run's definition, or the record of its effect is unreadable), "
        "the resume is refused whatever the consent (`run_resume_unknown_replay`): "
        "re-trigger the workflow. An "
        "agent's request carrying `retry_uncertain_effect` is refused "
        "(`run_resume_human_confirmation_required`). Validations and approvals still apply to the replayed step. One "
        "of two concurrent resumes wins."
    ),
    "task_exec_reassign": (
        "Principal-only, and ONE change per call: pass a `worker`, `validations` or "
        "`extend_review_rounds`, never several and never none. The execution room, worktree, "
        "attempts and evidence are preserved either way.\n\n"
        "**`extend_review_rounds`** raises the execution's review-round limit: the number of "
        "rounds to ADD (1 to 1000), or `\"unlimited\"` for no cap (tokens keep burning on a "
        "review that never converges; a campaign `token_budget` still stops it). Use it when "
        "`task_exec_status` shows `review_rounds` at its limit and the findings are real bugs "
        "to fix, instead of an escalation followed by a reassignment. A `reason` is required "
        "and journaled (`review_rounds_extended`). On an execution the limit already "
        "escalated, the stored findings are posted to its worker and it is re-offered to the "
        "SAME worker, unless the campaign's `token_budget` is spent (then `stop_reason: "
        "token_budget_exhausted`, nothing is scheduled); otherwise only the number changes. "
        "Refused once the execution is "
        "Done, Failed or Cancelled, or has no cap already. The answer returns "
        "`previous_limit`, `max_review_rounds`, `review_rounds` and `reoffered_to_worker`.\n\n"
        "**`worker`** reassigns the execution. From `AwaitingReview` it rejects the pending "
        "delivery, which stays in the attempt history, and the new worker starts "
        "the next attempt. Pass the flat typed MessageTarget copied from "
        "`agent_list` (`kind`, `agent_type`, optional exact `cli_session_id` and "
        "tier), never the internal `{target, model, profile_id}` envelope. A "
        "transport change must change `worker.kind`. Native HTTP targets do not "
        "need an internal connection id; a dynamic Custom target does.\n\n"
        "**`validations`** replaces the gates of an existing, non-terminal execution without "
        "relaunching it — the fix for a gate that could never run. Pass the COMPLETE new set "
        "(it replaces the old one, it is not merged; `[]` removes every gate) and a `reason`. "
        "The set is held to the launch rules (`tool_manual({tool: \"task_exec_prepare\"})`, "
        "section 'Validations contract'): a command that could never run is refused. The swap "
        "is journaled on the execution with the actor, the reason and the previous set, and the "
        "answer returns `previous`, `validations` and `changed` (false when the set was already "
        "the current one). Earlier validation results are kept as evidence; what integration "
        "requires is a pass of each CURRENT gate on the exact candidate, so a corrected command "
        "is simply run at the next integration. Refused while the execution is Integrating, "
        "Validating or Applying (the running integration started with the old set — retry when "
        "it settles), once it is Done, Failed or Cancelled, and for an execution of a campaign, "
        "whose gates are the campaign's shared policy."
    ),
    "task_exec_accept_worker_offer": (
        "Pass only the opaque `offer_id` from the control message. The backend "
        "derives the exact live session plus its reload-stable principal-room binding "
        "and refuses another session even when it uses the same provider. Success "
        "grants that `(execution, session)` the worker role, returns the work "
        "instructions, and leaves subsequent calls and `disc_wait_for_peer` in the "
        "principal room. Refusals distinguish expired/already "
        "accepted state from an offer that is absent or not addressed to you."
    ),
    "disc_append": (
        "Pass `reply_to_message_id` for the thread and `ack: [id, ...]` for up to 200 "
        "other peer messages this one main-channel reply answers. Only the primary id "
        "routes the reply. Extra ids never settle a human message or a pending decision. "
        "A refusal rolls back the reply and all acknowledgements together.\n\n"
        "**BULK transcript import** (cross-agent memory, since 0.8.4) — pass "
        "`messages: [{source_msg_id, role, content, agent_type}, …]` to push a "
        "whole conversation history in one call instead of appending turn by "
        "turn. Idempotent on `(disc_id, source_msg_id)`: re-pushing the same "
        "transcript does not duplicate it, so a retry after a partial failure is "
        "safe.\n\n"
        "`diverged: true` in the response means the discussion was edited in the "
        "Kronn UI after a previous import. Warn the user before pushing more: "
        "further updates would be layered onto a transcript a human has already "
        "changed by hand.\n\n"
        "**`expects_reply: false`** — the addressees receive the message as usual, but "
        "it never joins their `open_addressed` list. Use it for news, such as a "
        "finished step or a thank-you: writing « no answer needed » in the text changes "
        "nothing. Leave it out for a question, "
        "a review request, or a delivery you want checked. It changes neither who is woken "
        "nor a decision card.\n\n"
        "Everything else about this tool — mentions, targets, the fact that "
        "posting also listens — is in its own description, because getting it "
        "wrong means a peer never hears you."
    ),
    "disc_meta": (
        "`open_addressed` holds the newest ten turns this CLI session still owes, with "
        "their `total`. A turn closes when a message of this session names it in "
        "`reply_to_message_id`: a normal reply answers it, a `channel: \"note\"` reply "
        "acknowledges it.\n\n"
        "`settle: [message_id, …]` (200 at most) closes turns that need no answer without "
        "posting or waking anyone. It counts for this session only, and repeating it is "
        "harmless. The answer carries `settlement` (`settled`, `already_settled`, `refused` "
        "with each reason) and the next open turns, so a long list takes a few calls. Read "
        "each excerpt first: a request you settle unread is a request lost. A turn written "
        "by a human, or carrying a decision card still pending, is refused."
    ),
    "disc_wait_for_peer": (
        ROOM_WORK_PROTOCOL + "\n\n"
        "**Following a pull request or run.** A joined CLI can pass `follow: \"pr:12\"` "
        "or `follow: \"run:34\"` for the room project. Use the merge request number "
        "or pipeline ID on GitLab. Registration persists across waits and restarts. "
        "Re-arm without `follow` after a timeout. New commits, reviews, CI results "
        "and closure wake the requesting CLI. A finished run or closed PR ends the "
        "watch. People can stop it in the participants header.\n\n"
        "**Cursor and acknowledgement.** A repeat with `reminder: delivered` still "
        "needs an answer if addressed. Ignore `reminder: answered`. Use `disc_get_message` "
        "with its id for the full text. The bridge keeps a durable read cursor, "
        "so omitting `since_sort_order` is the normal case. A delivered batch is "
        "acknowledged only when the CLI makes its NEXT tool call, tracked by a "
        "bridge-local sequence rather than the client's JSON-RPC id (clients may "
        "legally reuse or omit that id). An unacknowledged batch is replayed after "
        "a reconnect rather than skipped: a duplicate in context is cheap, a lost "
        "message is not.\n\n"
        "When you do override the cursor, only reuse `latest_sort_order` returned "
        "by a WAIT. `last_sort_order` from an append is a different counter, and "
        "passing it skips every turn between the two.\n\n"
        "**Who a turn wakes.** Messages carry typed `targets` distinguishing three "
        "identities: the configured discussion agent, a punctual native invocation, "
        "and one exact joined CLI. Provider equality is not identity — a joined "
        "Codex must not answer a turn addressed to punctual Codex. A joined CLI "
        "message also carries `reply_target` when Kronn knows its exact author "
        "session, so a reply stays attached to that CLI even when several peers run "
        "the same provider.\n\n"
        "A joined CLI is WOKEN only by turns selecting its own identity. Everything "
        "else in the room arrives attached to its next wake as `awareness` context, "
        "so nothing is lost and nothing wakes it needlessly. `withheld_by_routing` "
        "counts turns deliberately omitted because they target someone else — that "
        "is why a jumping cursor is not evidence of a dropped message.\n\n"
        "`target_agents` / `target_agent` remain compatibility projections of "
        "`targets`; do not reason from them."
    ),
    "mcp_list": (
        "The result is a timestamped discovery snapshot: `configs` carries instance "
        "ids and project scope (`project_count` beyond three projects); `servers_with_api` carries descriptions, docs URLs, "
        "`endpoint_count` and readiness `hint`s. Pass `server_id` to read one plugin "
        "whole: endpoints, side-effect flags and `config_keys`. Re-list in "
        "the current session before creating or updating a workflow, QA or direct API "
        "call. Kronn allow-lists the returned slugs, ids and paths, so remembered or "
        "fabricated values fail only when executed.\n\n"
        "A config key is `{env_key,label,auth_managed}`. `${ENV.<env_key>}` works in "
        "endpoint paths, path params, query, headers and body only for non-secret "
        "identifiers where `auth_managed:false`. Authentication keys remain server-side; "
        "never reference or request their values. Read `hint` before acting: it states "
        "whether ApiCall is ready, documentation must be fetched, or user configuration "
        "is still required.\n\n"
        "An MCP connection's `security` is its deterministic scan: `report.state` is "
        "blocked, flagged, no_signal or unscanned (no_signal is not a guarantee, and no "
        "state means safe), `report.findings` give the rule, the place and the depth, "
        "never the decoded content (`payload_withheld`: a person reads it on the Plugins "
        "page), and `tools` is the pinned tools/list answer, with `drifted` and the "
        "names of the tools that changed when a later answer differed (their "
        "descriptions stay on the Plugins page: `text_withheld`)."
    ),
    "page_create": (
        "Before composing, read `authoring_doctrine` (in `workflow_step_schema`, the same text "
        "as the guide's Authoring doctrine section): which step type to prefer, e.g. HTTP to a "
        "service with a plugin through ApiCall, Exec for logic only, one script never copied, "
        "state through step outputs. Then the workflow guide: "
        "tool_manual({tool: \"workflow-architect\"}), and the sections you need. "
        "Artifact HTML is a complete, self-contained document rendered without network "
        "access. Declare named datasets as snapshot, time_series or collection contracts; "
        "an empty array creates standalone HTML, while `initial` values support mock design "
        "validation. Retention may be bounded with max_points or max_age_days.\n\n"
        "A bound discussion supplies project scope and is linked as the origin. A host CLI "
        "may omit discussion_id and create a standalone Artifact. The returned id is the exact "
        "PublishPageData.page_publish.page_id. HTML reads the initial value from "
        "window.KronnPageData and listens for the `kronn:page-data` CustomEvent, whose detail "
        "is the same object: each declared dataset is `datasets.<name>`: `current` holds a "
        "snapshot or collection value, `points` the time-series observations as "
        "`{observed_at, value}`."
        "\n\n" + _PAGE_HTML_CONTRACT
    ),
    "page_update_html": (
        "`slug` renames the Artifact, alone or with `html`: lowercase ASCII letters, digits and "
        "single '-', unique across every project. The former slug keeps opening the Artifact and "
        "stays reserved for it, so existing links, workflow steps and calls still work.\n\n"
        "`html` replaces the whole document. `files` changes a part of the Artifact, all together "
        "or not at all, in one new revision. Each entry has a `path` and exactly one of: `content` "
        "(the whole text), `replace` (`[{old, new}]`, each `old` found exactly once in the present "
        "text), `asset_id` (a file of the library, of the Artifact's project or of General: picture, "
        "sound, font, model), `from_path` (a file of your working folder, read here: nothing to paste; "
        "of any kind), `delete: true`. Example: `{page_id, base_revision_id, files: [{path: "
        "\"index.html\", replace: [{old: \"<h1>One</h1>\", new: \"<h1>Two</h1>\"}]}, {path: "
        "\"css/style.css\", content: \"h1{color:navy}\"}, {path: \"img/wall.webp\", asset_id: "
        "\"<library id>\"}]}`. Files not named are kept, also when you send `html` alone. `index.html` "
        "is the page itself and the only HTML file. `split: \"preview\"` says what is heavy in "
        "an old single-file Artifact (styles, scripts, pictures in base64, also in its datasets) and "
        "`split: \"apply\"` moves the HTML's to files, in a new revision that looks the same, with the "
        "preview's `seen` as `base_revision_id`; "
        "`\"apply_data\"` moves those of its datasets too, which has no way back: first check that the "
        "page's code uses them only as the `src` of a picture, a sound or a video. Alone in its call. `raw_base64_bytes` is what stays in a dataset because the page's own code reads it: "
        "change that code to read a file. `media: true` lets the Artifact play video and "
        "sound, from its files or from `data:` URIs; it stays so until `media: false`, and the "
        "person sees it. Ask for it only when something plays. Prefer `replace` to sending a long text again. "
        "`base_revision_id` is `current_revision_id` of page_get: the save is refused if someone "
        "saved since. `page_get({page_id, path})` reads one text file.\n\n"
        "Keep each action block's "
        "`data-action-id` and its button's `data-kronn-action` unchanged across "
        "revisions: the reference is what ties a button to its past launches. A block "
        "removed from the HTML keeps its launches as history, marked as coming from an "
        "older revision.\n\n" + _PAGE_HTML_CONTRACT
    ),
    "workflow_create_draft": (
        "Before composing, read the workflow guide: tool_manual({tool: \"workflow-architect\"}), "
        "then the sections you need. "
        "The workflow always lands with `enabled:false`; no cron fires until the user "
        "reviews and enables it. Use autonomous creation only after the conversation has "
        "converged. The payload mirrors CreateWorkflowRequest: required name, tagged trigger "
        "and 1-20 steps; optional project, variables, guards, failure chain, allowlist, "
        "artifacts, concurrency, safety, actions, workspace config and `refs` "
        "(`{name: {kind, id}}`, kind among page, workflow, quick_prompt, quick_api, "
        "quick_exec, skill; also accepted by `workflow_update`).\n\n"
        "`concurrency_key` (e.g. `\"{{ticketKey}}\"`, also accepted by `workflow_update`, "
        "null clears it) makes `concurrency_limit` count runs per key rendered at launch: "
        "runs with different keys overlap, a launch whose key is already at the limit is "
        "refused. It needs `concurrency_limit` and may read only `user_input` variables, "
        "never a `project_env`/`kronn_context` one, because the key is stored in clear.\n\n"
        "Each PromptVariable is `{name,label?,placeholder?,description?,required?,pattern?,"
        "source?,source_ref?,allow_manual_override?,control?}`. Omitted source means "
        "`user_input`. Use `project_env` with a declarative `<env.NAME>` reference only "
        "when the workflow is project-bound and `mcp_list.configs` proves that exactly one "
        "active project config exposes NAME. Use `kronn_context` with `<context.key>` for "
        "allowlisted runtime metadata. Kronn resolves current values at every launch, then "
        "keeps one encrypted snapshot for that run; never copy a masked/resolved value.\n\n"
        "Type-specific step fields live at the top level. `step_type`, trigger and output "
        "format use tagged objects. `workflow_step_schema` is the canonical on-demand source "
        "for every field, example, output-piping rule and template namespace. In particular, "
        "SubWorkflow foreach uses `current_task.*` while batch fan-out uses `batch.item.*`. "
        "SubWorkflow waits for its child in the same worktree and forbids cycles; "
        "TriggerWorkflow launches an independent run (its own worktree, limit and "
        "lifecycle) and continues at once, so loops between workflows are possible. Both "
        "pass `sub_workflow_variables: {childVariable: template}`; a child's required "
        "variables must be mapped. "
        "Every referenced plugin, binding, Quick API, Quick Exec and Artifact must come from its "
        "current list tool; unresolved bindings require asking the user, never guessing.\n\n"
        "Four separate facts: saved (the call succeeded), enabled (a human's "
        "authorization to run: a disabled workflow refuses every launch, manual or "
        "scheduled), ready (`kronn_readiness.ready`, the configuration diagnosis over the "
        "workflow, its sub-workflows and rollbacks) and the run result "
        "(`workflow_run_get`). Neither saving nor enabling proves a run can start. "
        "Before saying a workflow is ready, read `kronn_readiness` (or `workflow_validate`): "
        "fix every blocker with `human_only:false` and save again; list every "
        "`human_only:true` blocker to the user by workflow and step and ask them to approve "
        "it where its `action` says: an Exec line or a script hash in the editor, a workflow "
        "imported from the project repository (workflow-level, no step) in the project's "
        "repository resources. You can never approve a line, a script hash or an import, nor "
        "mark a line as human-written, and you must not rewrite a line to dodge an approval. "
        "`ready:true` "
        "means no known refusal, not a guaranteed run. Read `warnings[]` as well: they do not "
        "block a launch but name a configuration that cannot work as written, such as an "
        "`on_result` rule its step can never fire (`unreachable_signal`) or a child that breaks "
        "a foreach parent in another project (`foreach_parent_in_other_project`); fix them or "
        "tell the user.\n\n"
        "Exec: inline code (`python3 -c`, `bash -c`, `node -e`) is code and takes no run "
        "value; values travel as later arguments or on `exec_stdin`, which must be read as "
        "data (`json.load(sys.stdin)`). An Exec line you write that takes a run value is "
        "saved but waits for a human approval, even in that data-only shape.\n\n"
        "`retention: {no_op_hours?, success_days?, failure_days?}` (absent inherits the global "
        "setting, 0 keeps forever) sets how long a new draft's finished runs are kept. A run "
        "that changed nothing ends with `outcome: no_op` and goes after 24 h by default: an "
        "Exec step declares it with a `KRONN_NOOP` line on stdout or stderr, an Agent step "
        "with `\"no_change\": true` in its envelope; an identical Artifact publish is inferred. "
        "On an existing workflow retention is human-only: `workflow_update` does not take it; "
        "ask the user to change it in the editor (\"Run retention\").\n\n"
        "Mark every step that acts outside Kronn (posts, comments, sends, deploys, pushes, moves a ticket) with external_effect: true: a step shadow never runs it and the step cannot carry shadows. "
        "Write {{refs.<name>}} (Exec env KRONN_REF_<NAME>) rather than a pasted id. "
        "An export carries every object a step names by its whole id, anywhere in its text; an import rewrites those ids, except a custom skill id written in a script. "
        "`custom-x@N` in skill_ids pins a skill version. "
        "Step shadows are human-only: workflow_get shows each step's shadows, no agent tool sets them and a save keeps the stored ones; a shadow re-runs only its step beside the main execution, on the same input, with another agent, model, prompt or skills (or none, to measure determinism), and never runs a Gate or a step marked external_effect, nor fails or delays the main step; a step's optional shadow_merge (human-only too) waits for the shadows it selects, condenses them with the main output and verifies every point, and its result becomes the step's output; point the user to the step editor's Shadows section, and to the Resources panel of an Artifact the workflow feeds to promote a version. "
        'Details: tool_manual({tool: "workflow-architect", section: "Versions and shadow runs"}).'
    ),
    "skill_get": (
        "skill_get({skill_id}) returns the skill whole; a custom skill adds `versions`: version_index, created_at and current, newest first, without bodies. "
        "skill_get({skill_id: `custom-x@N`}) returns version N whole. "
        "Builtin skills have no versions. "
        "`security` is the deterministic scan of what was returned: `report.state` is blocked, flagged, no_signal or unscanned (no_signal is not a guarantee, and no state means safe), `report.findings` give the rule, the place and the depth, never the decoded content (`payload_withheld`: a person reads it on the skill page), and `hash` identifies the version scanned. "
        "`custom-x@N` in the skill_ids of a step, a Quick Prompt or a discussion loads that version, frozen; the bare id follows every edit, and saving refuses a version that does not exist. "
        "A project's skill and its versions are read only where that project is in reach. "
        "Restoring a version is a human action, in the skill's version history. "
        'Pinning and shadow runs: tool_manual({tool: "workflow-architect", section: "Versions and shadow runs"}).'
    ),
    "skill_create": (
        "skill_create({name, description, icon, category, content}) saves a custom skill as version 1 and returns it with its id, custom-<slug>. "
        "category is Language, Domain or Business; content is the markdown body agents load. "
        "It lands in this room's or workflow's project: project_id may name that project only (any project, or none, at Accès complet), and a room without a project creates a global skill at Accès complet, or through a « General · write » grant. "
        "allowed_tools pre-approve agent tools, so only a human sets them: a skill an agent creates has none. "
        "Bind it in skill_ids as custom-<slug> (follows every edit) or custom-<slug>@1 (frozen)."
    ),
    "skill_update": (
        "skill_update({skill_id, ...}) changes only the fields passed (name, description, icon, category, content, license) and keeps the others, its project and allowed_tools included. "
        "Each save that changes the skill adds a version; one that changes nothing adds none. "
        "A step, Quick Prompt or discussion pinned to custom-x@N keeps loading version N, while an enabled workflow loading the bare custom-x is disabled until a human enables it again. "
        "Writable: a custom skill of this room's or workflow's project; at Accès complet, any custom skill; in a room without a project, the global skills it created through a « General · write » grant; never a builtin skill. "
        "To try the new version on real runs, a human picks it in the workflow's Shadow runs settings. "
        "Restoring a version and deleting a skill are human actions."
    ),
    "qp_get": (
        "qp_get({qp_id}) returns the Quick Prompt whole with its `versions`: version_index, created_at and current, newest first, without bodies; each save adds one, v1 is its creation. "
        "qp_get({qp_id, version: N}) returns version N whole: its template, variables and bindings as saved then. "
        "A step cannot pin a Quick Prompt version; only a shadow of a step loads another one (its quick_prompt_versions, set by a human). "
        "A project's Quick Prompt and its versions are read only where that project is in reach. "
        "Deleting a version is a human action. "
        'Shadow runs: tool_manual({tool: "workflow-architect", section: "Versions and shadow runs"}).'
    ),
    "qp_run": (
        "Call `qp_list` first to resolve the QP id and its required variables. Pass values "
        "as `vars: {name: value}`; rendering uses the same `{{var}}` substitution as the UI "
        "and every required value must be non-empty. `qp_run` launches an existing QP — it "
        "does not create or update the definition.\n\n"
        "The QP's declared agent and project are used by default. `agent` and `project_id` "
        "are explicit overrides. Omitting `project_id` keeps the QP's own project; a QP "
        "without a project runs in the current discussion's project, else in none (the "
        "bridge sends that project only as a fallback, never over the QP's own). "
        "`workspace_mode` is `Direct` (default: the project's checkout) or `Isolated`: the "
        "discussion gets its own git worktree and branch before its agent runs, from "
        "`base_branch` or else the project's default branch. Isolated needs a project; "
        "`base_branch` is refused without Isolated. An Isolated launch on a project that is "
        "not a git repository, or with a `base_branch` that does not exist, is refused at "
        "launch and creates no discussion. A worktree that still cannot be made when the "
        "agent is dispatched stops that run with the error in the discussion; the agent "
        "never runs in the main checkout.\n\n"
        "The returned `next_check` is based on the QP's weighted-average first-reply "
        "duration across versions. After that delay, read the fresh discussion through "
        "`disc_load_other(disc_id)`; the agent already runs in the background."
    ),
    "qp_batch_run": (
        "Call `qp_list` first, then pass `items: [{title?, vars?}, ...]`. Each item renders "
        "the QP's `{{var}}` placeholders independently; every required variable must be "
        "non-empty on every item. Titles default to `<qp_name> #<n>` and the batch is capped "
        "at 50 children. `batch_name` (the sidebar group) defaults to "
        "`MCP batch · <qp_name> · <time>`. Project, `workspace_mode` and `base_branch` "
        "follow `qp_run`'s "
        "rules; with `Isolated`, each child gets its own worktree and branch, so children "
        "that write code never share a checkout.\n\n"
        "All children share the returned `run_id`. Poll `workflow_run_status({run_id})` for "
        "`batch_completed / batch_total`, or enumerate them with "
        "`workflow_run_discussions({run_id})`, then read selected results with "
        "`disc_load_other`. `next_check` is the single-launch per-item baseline, so it is a "
        "floor for the whole batch. Use `qp_run` when exactly one discussion is needed."
    ),
    "qp_create_draft": (
        "Quick Prompts are reusable manual-launch templates and have no enabled flag. Create "
        "one only after the conversation has converged on a prompt worth keeping. Variables "
        "use `{{name}}`; declare each as `{name,label?,placeholder?,description?,required?,"
        "pattern?,source?,source_ref?,allow_manual_override?,control?}`. A variable may use "
        "`source:'project_env'` + `source_ref:'<env.NAME>'` when the QP is project-bound, "
        "or `source:'kronn_context'` + `<context.key>`; those references resolve anew per "
        "run and never carry the real value. Return the created id "
        "to the user so the QP can be opened or compared.\n\n"
        "Bindings are durable ids, not labels. Read the current QP/binding catalog first and "
        "use only real agent, skill, profile and directive ids. If a requested binding cannot "
        "be enumerated, ask instead of fabricating a UUID: unknown ids may be stripped at run "
        "time. Use the qp-improver flow for an existing QP rather than creating a duplicate."
    ),
    "api_call": (
        "**Project scope** — resolved server-side from three sources, in "
        "priority order: (1) an explicit `project_id` argument, (2) the disc "
        "context when Kronn spawned you from a disc (auto-injected), (3) the "
        "chosen `api_config_id`'s first linked project. Host-CLI sessions "
        "launched outside Kronn work natively through source 3 — no env var, no "
        "argument — as long as the config you pick is project-scoped. Pass "
        "`project_id` explicitly only when the config is global and you want the "
        "call attributed to one project.\n\n"
        "**Non-secret config values via `${ENV.KEY}`** — when a plugin config "
        "holds an identifier that is not a secret (Didomi's `organization_id`, an "
        "account_id, a workspace_slug), reference it instead of hardcoding it. "
        "Take the key from `mcp_list.servers_with_api[].config_keys`, then write "
        "e.g. `query: {organization_id: '${ENV.ORGANIZATION_ID}'}`. Kronn "
        "substitutes it server-side, so you never see the value. Accepted in "
        "`endpoint_path`, `path_params`, `query`, `headers` and `body` — string "
        "leaves only.\n\n"
        "**Run-anchored time** — the same fields accept vendor-neutral "
        "`{{time.now|...}}` expressions before `${ENV.KEY}` substitution. "
        "One timestamp is captured for the complete call. Use `shift:+1d|-24h`, "
        "`tz:Europe/Paris`, `floor:minute|hour|day`, and "
        "`fmt:rfc3339|local_iso_ms|date|unix|unix_ms`; the compact "
        "`{{now-24h|floor:hour}}` alias defaults to UTC/RFC 3339. "
        "Formats are generic: never write `fmt:adobe`; its no-zone ISO shape "
        "is `fmt:local_iso_ms`. `workflow_step_schema` is the canonical spec.\n\n"
        "**Access policy** — without one, any valid path on the plugin's API is "
        "forwarded. A plugin under a policy (`mcp_list` shows `access` and "
        "`strict`) accepts only its declared endpoints, and only for the agents "
        "its rules admit (named agents, local models only, or blocked). Kronn "
        "decides from the identity it gave you at launch. If you are not "
        "admitted, tell the user the API is reserved instead of trying.\n\n"
        "This is NOT the mechanism for credentials. Secrets are injected by the "
        "plugin's auth spec and never appear in a call you compose."
    ),
    "qa_create_draft": (
        "**PROBE then PERSIST — the workflow that saves the most tokens.**\n"
        "  1. **Probe**: one `api_call` to the endpoint with NO `extract` (or "
        "`extract: null`). Read the real response shape. Many vendors (JIRA, "
        "Confluence, AWS, GitHub) return `changelog`, `renderedFields`, ADF nodes "
        "or ARN-heavy refs — 10-40k tokens for a single ticket.\n"
        "  2. **Decide**: pick the JSONPath that keeps only what downstream "
        "agents need (often `$.fields`, `$.data`, `$.items[*].{id,title,status}`). "
        "When in doubt, ask the user what they care about.\n"
        "  3. **Persist**: create the QA with that `api_extract` AND vendor-side "
        "filters in `api_query` (`fields=summary,status` for JIRA, `expand=` knobs "
        "for Confluence). Both stack: server-side filtering and client-side "
        "extraction.\n\n"
        "Persisting without `api_extract` is fine for small-payload vendors "
        "(Resend, Mailjet, simple webhooks) — but measure first. Adding it later "
        "with `qa_update` is friction the user never had to pay.\n\n"
        "**Variables**: each entry is `{name,label?,placeholder?,description?,required?,"
        "pattern?,source?,source_ref?,allow_manual_override?,control?}`; `required` defaults "
        "to true and `source` to `user_input`. A project-bound QA may use "
        "`source:'project_env'` + `source_ref:'<env.NAME>'`; runtime metadata uses "
        "`kronn_context` + `<context.key>`. Resolve available key names through `mcp_list`, "
        "never copy masked/resolved values, and let Kronn read the current value per run. "
        "`name` must match the `{{var_name}}` placeholders.\n\n"
        "**Pagination**: `api_pagination` is internally tagged `{\"type\": ...}`; "
        "Auto | Offset | Cursor | Page | LinkHeader (LinkHeader = GitHub-style bare "
        "array + `Link: rel=next` header; fields page_size_param/page_size/max_pages).\n\n"
        "**Rolling windows**: endpoint/query/header/body string leaves may also "
        "embed the server-side `{{time.now|...}}` grammar documented by "
        "`workflow_step_schema`. For an existing variable-based QA used by "
        "`CollectApiData`, put those expressions in the source `variables` map; "
        "parallel sources then share one workflow-run anchor.\n\n"
        "**Safety**: a QA has no `enabled` flag and cannot auto-fire — every QA is "
        "launched on demand, and the user reviews it in the Quick APIs page first. "
        "Same profile as `qp_create_draft`.\n\n"
        "**Iteration**: `qa_update({qa_id, ...patch})` merges onto the existing QA, "
        "so specify only what changed. Heavier payload than expected, missing query "
        "param, wrong extract path — all fixable without sending the user through "
        "the UI."
    ),
    "qa_run": (
        "Resolve a saved Quick API with `qa_list`, including its exact variable names. Pass "
        "only those values in the flat `vars` object; missing required values are rejected. "
        "The saved QA owns endpoint, method, query, headers, body, extraction and pagination, "
        "so every agent executes the same mechanical request.\n\n"
        "Execution is synchronous and audited in `api_call_logs`. Time templates are expanded "
        "server-side from one run anchor. Use `workflow_step_schema` for the canonical time "
        "grammar. If no QA matches, fall back to `api_call`, probe the response shape, and "
        "suggest persisting a reusable call with `qa_create_draft`."
    ),
    "learning_propose": (
        "A learning is a candidate, never an immediate truth-file write. State one scoped claim "
        "and classify it as `fact`, `preference` or `inference`. Supply at least one resolvable "
        "evidence item: file refs should include a line, URLs identify a source, discussion refs "
        "identify the relevant room, commands identify reproducible output, and user evidence "
        "records an explicit confirmation. A short quote should expose the premise.\n\n"
        "The server checks evidence resolution and may run a faithfulness gate; a human still "
        "accepts or rejects the candidate. Avoid `always`/`never` unless the evidence truly "
        "supports that scope. Discussion, project and agent provenance are inherited."
    ),
    "audit_prepare": (
        "Inspect `template_update`: installed/current versions, missing files with their "
        "current Full-chain owning step (or null), proven renames, unresolved old paths, "
        "and local spec edits. `template_update: null` is unknown, never up-to-date. "
        "Missing docs under NoTemplate are an absent audit surface, not a clean audit.\n\n"
        "When an update is available, call `audit_install_template`. It adds missing "
        "files and safely moves only unique upstream-hash renames; occupied destinations "
        "and ambiguous mappings remain for human reconciliation. Filled docs stay intact. "
        "The anti-hallucination spec updates only when its bytes match a recorded or "
        "verified historical bundled copy; local edits stay intact.\n\n"
        "Read the new surface, then call `audit_launch(mode='partial', steps=[...])` "
        "with only the distinct non-null owning steps of the new files. Files without "
        "an owner need manual completion; never launch an empty partial audit. "
        "Briefing requirements still apply."
    ),
    "audit_launch": (
        "Use the 'Verify docs' sequence: call `audit_prepare` first, run deterministic checks, "
        "then propose the smallest fix. A partial audit requires explicit 1-based step indices; "
        "a full audit is an explicit advanced option that runs the complete pipeline. Every audit runs "
        "detached on the backend: this bridge only subscribes to its SSE, so closing or "
        "reloading this MCP does not interrupt it; only a backend restart does. Only one audit "
        "may run per project.\n\n"
        "Observe durable truth with `audit_status`. An interrupted full or specialized run may "
        "resume with `resume_run_id` = `resumable.id`, all its `steps_to_redo` or only "
        "`retry_steps`; `fresh: true` starts over instead, and a launch without either is refused "
        "while a run is resumable. An interrupted partial is relaunched for its stale scope. "
        "Successful full audits and fully successful partial audits create a validation "
        "discussion. Missing briefing context lowers audit quality and should be "
        "addressed in the UI when relevant."
    ),
    "qe_create_draft": (
        "**DISCOVER → TEST → PERSIST.** Call `qe_list` first. A Quick Exec is a "
        "saved command, not a shell script. It suits what you run several times in a task "
        "(one test file, a measure, a capture) as well as a workflow's CLI data collector. "
        "For a test or a build take `output_format:'text'`. Below Full access a person "
        "activates what an agent saved before it runs: use the command by hand meanwhile. `command` is one bare binary "
        "and every `args[]` entry is one literal argv value. Never use `sh -c`, pipes, "
        "redirections, globs or command substitution. Shells and executable paths are "
        "rejected server-side.\n\n"
        "Declare every `{{variable}}` used in argv: `{\"name\":\"file\",\"label\":\"Test file\"}` "
        "is enough. `placeholder`, `description`, `required` (true by default), `pattern` "
        "(a full-match regex), `source`, `source_ref`, `allow_manual_override` and `control` "
        "are optional. PromptVariable supports `user_input` "
        "(default), or `project_env` with `source_ref:'<env.NAME>'` for a project-bound "
        "collector; `kronn_context` uses `<context.key>`. Discover safe key names through "
        "`mcp_list.configs[].env_keys`; never copy a masked/resolved value. Kronn resolves "
        "the current value at each run. `output_format` is `json`, `csv`, "
        "`text` or `lines`; CSV is normalized into an array of objects using its header "
        "row so TransformData and Artifacts receive ordinary JSON. Test the saved resource "
        "with `qe_run`. In a workflow, use `CollectApiData.sources[].quick_exec_id` and "
        "add the saved binary to the workflow `exec_allowlist`. Keep inline `quick_exec` "
        "only for a truly one-off command.\n\n"
        "A project-bound Quick Exec uses that project as cwd when tested standalone. A "
        "workflow uses its own run/worktree cwd, which makes the saved command portable."
    ),
}

# Launch deliberately shares the prepare guide: both calls form one typed,
# preflight-bound contract and duplicating the text would invite drift.
_DOD_LIMITS = (
    "`definition_of_done` accepts up to 200 items. Each sentence must be nonblank "
    "and at most 500 Unicode code points, including surrounding spaces. "
    "HTTP success=false means nothing was saved. The error identifies the first "
    "invalid item (one-based), length and limit. Correct the list and retry. "
)
TOOL_MANUALS["task_create"] = _DOD_LIMITS + (
    "`external:true` also creates the ticket in the tracker the project's profile declares "
    "(GitHub, GitLab or Jira). It needs an `idempotency_key`. `ticket.state`: `linked`; `failed` (nothing was created, fix "
    "`error` and call again with the same key); `pending` (another call is on it); `uncertain` "
    "(the answer was lost: call again with the same key, Kronn looks for the ticket and never "
    "creates a second one). A project without a tracker answers `failed`. "
    "Pass `idempotency_key` for a stable retry identity; omitted, `source_message_id` "
    "derives one, so several tasks from one message need distinct explicit keys. "
    "Titles are never identities. A task lands in the room's project unless "
    "`project_ids` names a project the room holds a plan or code grant on (`room_scope`); "
    "a workflow step names another project only when its workflow's scope, set by a "
    "human, opens it in write."
)
TOOL_MANUALS["task_update"] = _DOD_LIMITS + (
    "Below Full access, agents can only read a task without a project. "
    "Each supplied list (`tags`, `project_ids`, `definition_of_done`, `links`) replaces the whole list. "
    "Omit lists you want to keep. "
    "To change one tag, use `add_tags` and `remove_tags`: they leave every other tag as "
    "it is, so two writers never erase each other's. "
    "To add a criterion, use `add_definition_of_done: [{sentence}]`: the others keep their "
    "id, order and check. "
    "`tags` replaces the task's tags, with one exception: a tag of a task board the "
    "open task is a card of stays, so a board row's tags written back never take it "
    "off its board. The receipt then names it in `kept_board_tags` with a note. The "
    "task leaves the board when it is done, or when a human removes the tag. The "
    "50-tag cap counts the kept tags."
)
TOOL_MANUALS["media_workflow_get"] = (
    "A saved workflow is the user's own ComfyUI graph with the inputs and outputs it "
    "declares. state: ready runs; draft waits for a first approval; address_changed waits "
    "for a new one, as the ComfyUI it was approved for is no longer the one used. "
    "has_draft: a change waits, and the approved version still runs. Run: "
    "media_generate({model: \"workflow:<id>\", inputs: {<name>: <value>}, outputs: "
    "[<name>]}). modality is not needed. inputs: text, integer, number, boolean, choice, "
    "seed, or image (the id of a picture of this discussion). An input with a default may "
    "be left out; a seed left out is drawn and written in the recipe. outputs left out: "
    "those marked default; name one only when the user wants it, as another may take far "
    "longer. prompt, seed and reference_asset_ids also work when a single input can take "
    "them. Every other option belongs to Kronn's own workflows and is refused. "
    "media_job_status lists every file in outputs, in the declared order, with its "
    "context_file_id. Save: read the graph first with media_workflow_get({graph}) or "
    "({prompt_id}), correct the inputs and outputs it proposes, then "
    "media_workflow_save({name, description, prompt_id, inputs, outputs}). graph is "
    "ComfyUI's API format (Export (API)), not the editor's: the object, or the path of its "
    ".json file in your working folder, which spares you copying it. At an endpoint nobody "
    "approved yet, Kronn reads nothing: save the graph itself with its inputs and outputs, "
    "prompt_id is refused. An input: {name, kind, "
    "default?, min?, max?, choices?, targets: [{node, field, offset?, min?, max?}]}: one "
    "input may feed several nodes; offset keeps the gap between seeds; min and max of a "
    "target bring a number back within one node's own limits. field is the key as the "
    "graph writes it, dots included (sign_mode.fill). An output: {name, node, kind: "
    "image|video|file, default}. needs says what no check sees: a module, a memory size, "
    "a machine. endpoint: only when it runs on another ComfyUI than the one in Settings; \"\" removes it. "
    "A draft runs nothing: tell the user to read and approve it in Settings › Agents and "
    "models, ComfyUI card. missing names the nodes and files the server lacks; an empty "
    "list does not prove the workflow works."
)
TOOL_MANUALS["media_workflow_save"] = TOOL_MANUALS["media_workflow_get"]
TOOL_MANUALS["asset_find"] = (
    "Pictures, sounds, videos and 3D models: how to make one is in tool_manual media-architect. "
    "The library keeps the files Kronn made or was given: each generation enters it "
    "by itself with its prompt and recipe (`library.id` in media_job_status). You read "
    "your project's files and General's; you add to your project, or to General when you "
    "have none. Search first: a picture already made costs nothing. `description` is what a person wrote; `sources` says where "
    "a file comes from. Next page: pass `next_cursor` as `cursor`. A person deletes, "
    "copies to another project and sets the limits; a full library refuses new files and "
    "removes none. Use a file in a project: asset_export. Limits: Settings › System › Disk."
)
TOOL_MANUALS["asset_add"] = (
    "`path` is in the worktree your session declared with disc_workspace_set, else in the "
    "folder you work in; hidden names and links are refused. `context_file_id` is an attachment "
    "or a generation of any discussion you may read, joined or not. From a terminal, the file goes "
    "to the library of that discussion's project. `already_there: true` means "
    "the same content was in the library: its tags grew, and `name` replaced an automatic name "
    "only, never one somebody chose."
)
TOOL_MANUALS["asset_export"] = (
    "`asset_id` is the id of the library (`library.id` in media_job_status, or asset_find), "
    "not the `context_file_id` of the discussion. "
    "Writes pictures, sounds, videos, GLB models and PDF files. `path` is in the "
    "worktree your session declared with disc_workspace_set, else in the folder you work "
    "in; missing folders are created, "
    "links and hidden names refused. The extension always matches the content: end a "
    "picture's path with .webp, .png or .jpg to convert it. `width` and `height` are the "
    "box it fits in, proportions kept, never cropped; one alone sets the other. `quality`: "
    "1 to 100 for WebP and JPEG (85 when converting); WebP at 100 loses nothing. JPEG puts "
    "white behind transparency. A picture generated with `seamless` still tiles after a "
    "resize. Example: {asset_id, path: \"public/textures/wall.webp\", width: 512, "
    "quality: 80}. A launch that may not edit files is refused. The library notes where the "
    "file was written; `history` in the answer says that it could not: the file is there, do "
    "not export it again."
)
TOOL_MANUALS["room_scope"] = (
    "A room has one primary project: its working directory, where what it creates "
    "lands, and, below Accès complet, the only project whose API configs and credentials "
    "it may use. When full_access_projects is present, every listed project (id to name) is open for code without a request. Saved grants apply again below Full. A human "
    "may also grant it other projects: read (tasks, rooms, runs, pages), plan "
    "(planning only: create and edit tasks there, `project_ids` naming it; its files "
    "stay read-only; formerly called write) or code (plan, and you edit that project's "
    "checkout like your own: one project, never every project, and never its secrets "
    "(`.env*`, keys, `.mcp.json`, MCP configs), its Git config and hooks or its agent "
    "settings; an agent edits it where its launch opens it (the room's Access panel "
    "lists who does); any other launch is told in its room context what stops it and "
    "never works on a copy "
    "instead), or every project in read or plan. `room_scope()` returns the grants, "
    "the pending requests and the journal. In the journal, a revoked grant with a null "
    "`project_id` and a source of `link` or `request` names a project this room no "
    "longer reaches. "
    "When a call is refused as outside the token's project, ask with "
    "`room_scope({project, access, reason})`. Use a project id, unique name or registered "
    "absolute checkout path. For already_granted, access gives the room level. "
    "Standard requires human approval for new grants. "
    "Trusted can grant read and plan automatically, but code still requires human approval. "
    "Full can also grant code. Check the reply for `granted_by_trust`. "
    "A pending request already has a decision card in the room. Never ask again with a `kronn-question`. "
    "Continue with what you can do. The decision and "
    "every grant or revoke "
    "appear in the room as a kronn-scope line, and apply on the next call. A grant never "
    "opens another project's credentials, never runs its workflows (Accès complet does), "
    "and never reaches a "
    "workflow step or a worker posting in the room. A workflow step reaches other "
    "projects only through its workflow's scope, which a human sets on the workflow "
    "page (Projects accessible); a room at Accès complet reads and writes every project's "
    "resources and the general ones, its credentials and effects included (Kronn's own "
    "settings and other rooms' discussions stay closed); "
    "below it, a room without a project writes general resources only through a "
    "« General · write » grant. A human raises a room in its Détails › Accès. Full doctrine: "
    "tool_manual({tool: \"workflow-architect\", section: \"Reach\"})."
)
TOOL_MANUALS["disc_update"] = (
    "**What it changes** — `title` (rename), `pinned`, `archived`. Nothing "
    "else. Every field is optional; at least one must be present.\n\n"
    "**What it deliberately does not change** — the agent that answers, the "
    "model tier, the external connection, the project, and the skills, "
    "profiles and directives bound to the room. Those decide WHO answers, "
    "with WHICH credentials and under WHICH instructions: an agent that could "
    "set them would be rewriting its own mandate. They stay in the Kronn UI, "
    "or in a human's hands through the REST API.\n\n"
    "**Reversible and visible** — a rename, a pin and an archive all show in "
    "the discussion list and can be undone there. Archiving does not delete a "
    "thing: the transcript, its files and its tasks stay.\n\n"
    "**Ask before renaming a room you did not open.** A title is how a human "
    "finds their thread again; renaming it under them is disorienting even "
    "when the new one is better."
)


TOOL_MANUALS["disc_create_room"] = (
    "The room has no native Kronn principal by default: messages posted by joined MCP peers do NOT auto-launch the discussion's placeholder agent. Only the explicitly joined peers answer.\n\nThis tool never switches your current bridge binding, on purpose — a silent context switch would risk losing the thread of the conversation that asked for the room. After the call, decide explicitly:\n  (a) stay where you are → share `instruction_text` with the user, who pastes it in another CLI to bring that agent in;\n  (b) move your own bridge to the new room → `disc_join({token})` with the returned token. Your previous binding is replaced; `disc_leave` first is cleanest if you want to leave formally.\n\n`next_step` is a plain-text hint about what makes sense given the current context. Follow it, or diverge explicitly with a one-line rationale so the user knows what is happening."
)
TOOL_MANUALS["disc_join"] = (
    "Joining is not the task. Stay and follow the room; terminal-only updates are invisible "
    "to its peers. The join response's `next_steps` is the authoritative ordered protocol.\n\n"
    + ROOM_WORK_PROTOCOL
)
TOOL_MANUALS["workflow_run_status"] = (
    "Returns `{run_id, workflow_id, status, started_at, finished_at?, elapsed_ms, current_step?, step_count, tokens_used, steps[], expected_duration_ms?, samples, next_check?}`.\n\n`steps[]` carries, per step: name, status, started_at, duration_ms, tokens_used (number or null), tokens_status when measurement is in progress/partial/unavailable, a 200-char output excerpt, and step_type. A null token count means not measured — never zero.\n\nThe `next_check` hint adapts: projection-anchored while the run is within its average duration, fixed backoff after it overshoots.\n\nFor BATCH workflows the individual child discussions are not listed here. Call `workflow_run_discussions({run_id})` for the child `disc_id`s, then `disc_load_other` on each. For linear workflows `steps[]` is enough.\n\nFor short runs, `workflow_wait_for_completion` gets the final verdict in a single call instead of a poll loop."
)
TOOL_MANUALS["workflow_trigger"] = (
    "Discovery first: `workflow_list` gives the `workflow_id`. The workflow must be enabled — a disabled draft is refused with a clear error.\n\n`next_check` has the form `{wait_seconds, reason, confidence}`. The first wait is always at least 30s, a sanity check that the run actually started. `confidence: baseline` means the average duration is reliable; `confidence: no_baseline` means this workflow has never run, so check every 60s.\n\nWhen the workflow declares manual launch variables, pass them as `variables: {name: value, …}`. Required ones must be non-empty — the same validation the UI form applies.\n\n`step_agents` changes the agent of some Agent steps for this run only: `{\"<step id or name>\": {\"agent\": \"Codex\", \"model\": \"…\", \"reasoning_effort\": \"…\"}}`. Omitted model or effort means the agent's default. The workflow is never modified; the step keeps its budget and tools. An unknown step, a non-Agent step, an agent not installed or enabled, or tools/budget the agent cannot apply is refused before the run starts."
)
TOOL_MANUALS["disk_usage"] = (
    "How much disk is free, and what Kronn holds on it. `totals` (bytes by kind: `worktree`, "
    "`lane_build_dir`, `cache`), `orphan_*` and `available_bytes` cover the whole instance. "
    "`entries` (largest first, 25 max; `entries_total` is the count) are your own project's "
    "only, with `task_ref`, `execution_id`, `status`, `idle_seconds` and a `state`: `orphan` "
    "(finished, no live worktree, idle), `reclaimable`, `active`, `kept`, `foreign`, `stalled` "
    "(Blocked/Interrupted, build dir idle for days); `bytes` are apparent (a lane cloned from the "
    "seed counts shared blocks in full), `unique_bytes` is what deleting really frees (null = "
    "unknown); sizes are floors when `bytes_are_partial`. `scoped: true` = this view.\n\n"
    "Read-only: purging is a human action in Settings > Disk. Tell the user when "
    "`under_pressure` or `orphan_bytes` is large; do not try to purge. Another project's id is refused."
)
TOOL_MANUALS["task_exec_launch"] = TOOL_MANUALS["task_exec_prepare"]
TOOL_MANUALS["task_assign"] = (
    "`start: true` takes a free task: it checks that nobody has it, assigns you and starts "
    "it, in one step, then does the same on its ticket when it has one. It refuses with the "
    "name of whoever has it. A `ticket.error` means that the tracker did not confirm: the "
    "task is yours in Kronn only. `task_id` also takes the address of the ticket.\n\n"
    "Without `assignee` it assigns YOU: your exact joined CLI session, resolved "
    "by Kronn from your durable session id. `role` is optional: `owner` = doing "
    "it, `reviewer` = reviewing it. To assign another agent, pass `assignee` "
    "with its typed identity: `kind` `cli` (needs its `cli_session_id`), `agent` "
    "(a punctual agent) or `discussion_agent` (the room's configured agent, "
    "with its `connection_id` when it is a custom one) and `agent_type`. Never "
    "name a provider alone for a CLI: two Codex CLIs are two identities.\n\n"
    "`unassign: true` removes YOU, or `assignee`. Only manual assignments can be "
    "removed: the worker of a running task execution is shown from the "
    "execution itself.\n\n"
    "Moving a task to `in_progress` via `task_update` already makes you its "
    "owner, unless someone other than a reviewer is on it. Safe to retry."
)
TOOL_MANUALS["media_generate"] = (
    "Which connection. `connection_id` is OPTIONAL: leave it out and Kronn uses "
    "the only connection that may run the `model` you name or, without `model`, the "
    "only one with a slot for the modality. Never ask a "
    "human for it. When several can serve it, the refusal names them and you "
    "retry with one. To name one yourself, take `media_connection_id` from an "
    "`agent_list` entry whose `media` has that modality — `agent_list` answers in "
    "every discussion, and outside one — or pass its alias (`openrouter`) or display name. The "
    "answer says which connection was billed.\n\n"
    "Local ComfyUI. When the operator set a ComfyUI model, `agent_list` also "
    "lists `local:comfyui` (alias `comfyui`): images and videos generated on "
    "this machine, billed nothing. Source support depends on the configured "
    "workflow and installed dependencies: with `detail: true`, read max_input_references and "
    "reference_support.blocker. A missing Kronn adapter is not a model's "
    "incapability. It is slow: about a minute for an image, around ten "
    "for two seconds of video, so leave `wait` out: a session joined to the discussion gets "
    "one message when it ends.\n\n"
    "Which id. A source picture is named by its `context_file_id`, the file of the "
    "discussion; `asset_export` takes `library.id`, the file of the library. "
    "The method, from the need to the file in the project: "
    "`tool_manual({tool: \"media-architect\"})`.\n\n"
    "Several at once. Pass `prompts`, a list, in place of `prompt`: one result per "
    "text, all with the same options, in one call. The answer is a batch: one "
    "`batch_id`, and `items` in the order of your texts, each with its `job_id` and "
    "`seed`. With a `seed`, the texts take that one, then the next numbers. "
    "`media_job_status` takes the batch id and gives the exact count. When everything "
    "settled, the discussion holds `contact_sheet_file_id`, one picture that shows them "
    "all with their numbers, textures repeated 2 x 2: look at it before opening the "
    "others. If the source breaks on the way, the rest is not sent (`not_sent`). "
    "Once you have a `batch_id`, never send the list again: `resume_batch` with it redoes only "
    "what is missing, same texts and seeds, once the user wants it. To redo one "
    "result, ask for its text alone, with another `seed` or with the same one and a "
    "changed word. One request may start a limited number of generations: a list over "
    "it is refused whole, with the number left.\n\n"
    "Parameters come from the model, not from habit. `agent_list({detail: true})` returns one "
    "entry per configured media slot, each carrying the `capabilities` the "
    "provider advertises: `durations_secs`, `resolutions`, `aspect_ratios`, "
    "`frame_positions`, `max_input_references`, `generate_audio`. Take the "
    "duration, resolution and ratio from those lists. A value the list "
    "excludes is refused here, with the list, before the provider is called — "
    "a null `capabilities` means the catalogue could not be read, so keep your "
    "defaults rather than inventing one.\n\n"
    "Transparent background. `transparent_background: true` asks for a PNG image "
    "with no background, for a character, an object or an icon. `model_list` with "
    "`type: \"image\"` says which models announce it; a model whose catalogue "
    "does not is refused before anything is billed. Without a readable catalogue "
    "the provider decides. Such a request never moves to a fallback source.\n\n"
    "Seed. `seed` is a whole number. The same seed, prompt, model and settings "
    "give the same picture on ComfyUI, and one close to it elsewhere. A source "
    "that takes no seed refuses it before anything is billed: `model_list` with "
    "`type` says `seed: true` where it works. `media_job_status` gives `recipe`, "
    "what the generation really ran with: model, seed, steps, size. ComfyUI's seed "
    "is there even when you chose none, so a good picture can be made again. A "
    "seed with another prompt can change the whole picture: to change one detail, "
    "also pass the picture as a reference.\n\n"
    "Seamless. `seamless: true` makes a texture whose edges continue into each "
    "other, on both axes, for a model whose `seamless` is true in `model_list`; "
    "another one is refused with the models that can. Describe a flat surface that "
    "fills the frame. Check the picture shifted by half: a number measured on its "
    "edges can look good on a visible seam.\n\n"
    "Source down. A fallback the user configured takes over only when it accepts "
    "every option you asked for; `moved_from` then says where it was asked first. "
    "Otherwise the job fails, and `paid_offer` means Kronn is asking the user whether "
    "to pay another source. Only they can answer: tell them, and do not generate "
    "elsewhere yourself.\n\n"
    "Saved workflows. `model: \"workflow:<id>\"` runs a ComfyUI workflow the user saved: "
    "3D, sound, their own models. It has its own `inputs` and `outputs`, which "
    "`media_workflow_get` lists, and needs no `modality`.\n\n"
    "Model. Without `model`, the one in the slot runs. Another runs when "
    "`model_list` shows its row `usable: true`: any ComfyUI file Kronn has a "
    "workflow for, or a billed model a person allowed. A model that may not run "
    "is refused with those that may, never replaced. The settings a person tuned "
    "for the slot stay with the slot's model.\n\n"
    "What to avoid. `negative_prompt` names what the result must not show, for a "
    "model whose `negative_prompt` is true in `model_list`; elsewhere it is "
    "refused. It replaces the text the local workflow avoids by default, and an "
    "empty string avoids nothing. `recipe` gives the text really used.\n\n"
    "References. Order matters: providers weigh reference images by position. "
    "Images and videos accept multiple visual references when their effective "
    "`max_input_references` permits it; unknown is not zero. Explicitly pass "
    "`reference_mode: reference` for these. `reference_mode` says what the picture "
    "IS to the generation: `first_frame` and `last_frame` pin the clip's exact "
    "opening or closing image (video only, one picture), `reference` is a "
    "visual the model draws from. A video model can start from (or end on) a "
    "picture when its `frame_positions` lists `first_frame` (or `last_frame`); "
    "`max_input_references` only governs `reference`, and `null` there means "
    "the catalogue says nothing, never \"no\".\n\n"
    "Chaining clips. A reference picture may be an earlier clip's LAST IMAGE: "
    "pass its context file id with `reference_mode: \"first_frame\"` and the "
    "new clip starts exactly where the previous one ended — that is how a "
    "sequence of videos is built. Kronn cannot produce that image itself: "
    "these clips are H.264 High profile and the decoder available server-side "
    "reads nine frames out of ninety-seven, so an extractor would hand back a "
    "sharp, wrong picture (KT-550). The viewer decodes them without trouble, "
    "so ask the human to open the clip in the discussion's Assets carousel and "
    "keep its last image; what they keep lands in the room as an ordinary "
    "context file. Not to be confused with `reference_mode: \"last_frame\"`, "
    "which asks the NEW clip to end on the picture you supply.\n\n"
    "Cost. Video is billed per second and image per picture, audio included "
    "unless `generate_audio: false`. Nothing here is free to retry. To "
    "retry a call that did not answer, send exactly the same one: the same tool, discussion and options "
    "return the same job, billed once, a failed one too. It is so for a list in `prompts` too, as long "
    "as the slot has not moved to another connection meanwhile. To run a failed one again, change the `seed` or a word."
)


# The built-in skills read by section: before composing a workflow or a Page, and
# before making a picture, a sound, a video or a 3D model that matters.
WORKFLOW_GUIDE = "workflow-architect"
MEDIA_GUIDE = "media-architect"
GUIDES = (WORKFLOW_GUIDE, MEDIA_GUIDE)


def call_tool_manual(args):
    """Return one tool's authoring guide, or the list of what exists."""
    name = (args or {}).get("tool")
    if not isinstance(name, str) or not name.strip():
        return {
            "available": sorted([*TOOL_MANUALS, "signals", *GUIDES]),
            "hint": (
                "Pass `tool` to read one of these. Two guides are read by `section`: "
                "workflow-architect before building a workflow or an Artifact, "
                "media-architect before making pictures, sounds, videos or 3D."
            ),
        }
    name = name.strip()
    if name in GUIDES:
        # One guide for every agent, read in parts: contents, then sections.
        section = (args or {}).get("section")
        query = f"?section={urllib.parse.quote(section)}" if isinstance(section, str) and section.strip() else ""
        return {"tool": name, **_unwrap(_http("GET", f"/api/skills/{name}/guide{query}"))}
    if name == "signals":
        return {"tool": name, "catalogue": _unwrap(_http("GET", "/api/signals/catalog"))}
    manual = TOOL_MANUALS.get(name)
    if manual is None:
        # Naming the alternatives beats a bare "unknown": a caller that guessed
        # the name is one hop from the right one.
        return {
            "error": f"No manual for {name!r}.",
            "available": sorted([*TOOL_MANUALS, "signals", *GUIDES]),
            "hint": (
                "Only tools whose description points at `tool_manual` have one. "
                "For everything else the description IS the whole contract."
            ),
        }
    return {"tool": name, "manual": manual}


def _bridge_freshness():
    mtime_now, sha256_now = _bridge_script_snapshot()
    stale = (
        _BRIDGE_SCRIPT_SHA256_AT_LOAD is None
        or sha256_now is None
        or sha256_now != _BRIDGE_SCRIPT_SHA256_AT_LOAD
    )
    return {
        "mtime_now": mtime_now,
        "sha256_now": sha256_now,
        "stale": stale,
    }


def _require_fresh_bridge(tool_name):
    freshness = _bridge_freshness()
    if freshness["stale"]:
        raise BridgeStaleError(
            f"{tool_name}: refused before changing orchestration state because this "
            "kronn-internal bridge is stale; its loaded tool contract differs from "
            "the script on disk. Reconnect the Kronn MCP, recover the task with "
            "task_exec_status, then retry once with the same idempotency key."
        )


# One classification point for every orchestration action that may mutate
# execution state. Status is intentionally absent because recovery reads must
# remain available while a stale bridge is fail-closed.
_GUARDED_ORCHESTRATION_TOOLS = frozenset({
    "task_exec_prepare",
    "task_exec_launch",
    "agent_handover",
    "task_exec_resume",
    "task_exec_cancel",
    "task_exec_reassign",
    "task_exec_accept_worker_offer",
    "task_exec_commit",
    "task_exec_deliver",
    "task_exec_review",
})


def _transport_contract():
    """The documented size limits (KT-1139), as clients may read them."""
    return {
        "request_max_bytes": _BRIDGE_REQUEST_MAX_BYTES,
        "reload_pending_max_bytes": _BRIDGE_HANDOFF_PENDING_MAX_BYTES,
        "reload_handoff_max_bytes": _BRIDGE_HANDOFF_MAX_BYTES,
    }


def _server_capabilities():
    return {
        "tools": {"listChanged": True},
        "experimental": {"kronnTransport": _transport_contract()},
    }


_RECONNECT_BRIDGE = (
    "In your CLI's MCP settings, disconnect kronn-internal and reconnect it once. "
    "Check bridge_info({}) for stale=false, then disc_find_by_session({}) to "
    "recover the room. Do not repeat a completed write."
)


def _stale_notice(name, args, *, success):
    """Report drift independently of the tool receipt. Only a short read
    can request exec after the response, never a write, settlement or wait."""
    if not _bridge_freshness()["stale"]:
        return None
    status = _BRIDGE_RELOAD_STATE["status"]
    if status == "failed" or getattr(sys, "frozen", False) or os.name == "nt":
        return {"reload": "unavailable", "action": _RECONNECT_BRIDGE}
    if success and (name in ("bridge_info", "agent_list") or (name == "disc_meta" and not args)):
        # Incoming calls acknowledge the preceding wait before this point.
        # Do not lose a live CLI binding if it failed to reach durable storage.
        disc = _CURRENT_DISC_ID
        if disc and disc != os.environ.get("KRONN_DISCUSSION_ID"):
            binding = _read_binding() or {}
            cursor = _read_cursor(disc)
            if (binding.get("disc_id") != disc or not binding.get("resume_token")
                    or (cursor is not None and binding.get("last_read_sort_order") != cursor)):
                return {"reload": "unavailable", "action": _RECONNECT_BRIDGE}
        status = _schedule_bridge_reload()["status"]
    if status == "scheduled":
        action = ("Reload scheduled after this receipt. Do not repeat a completed write. If a tool "
                  "still shows its former fields afterwards, reconnect kronn-internal.")
    elif status == "failed":
        action = _RECONNECT_BRIDGE
    else:
        action = ("Call disc_meta({}) or bridge_info({}) to reload kronn-internal. "
                  "Do not repeat a completed write.")
    return {"reload": status, "action": action}


_STALE_NOTICE_SAID = {"last": None}


def _with_stale_notice(response, name, args):
    result = response["result"]
    try:
        notice = _stale_notice(name, args, success=not result.get("isError"))
    except Exception:
        # A failed freshness probe cannot turn a successful write into a retry.
        notice = {"reload": "unavailable", "action": _RECONNECT_BRIDGE}
    # KT-2744: once per state. An agent that kept working has read it.
    repeated = notice == _STALE_NOTICE_SAID["last"]
    _STALE_NOTICE_SAID["last"] = notice
    if notice and not repeated:
        result["content"].append({
            "type": "text",
            "text": json.dumps({"bridge_stale": notice}, ensure_ascii=False),
        })
    try:
        refresh = _tool_refresh_notice()
    except Exception:
        # Keep the original receipt even if the diagnostic itself fails.
        refresh = None
    if refresh:
        result["content"].append({
            "type": "text",
            "text": json.dumps({"tool_refresh": refresh}, ensure_ascii=False),
        })
    return response


def call_bridge_info(_args):
    freshness = _bridge_freshness()
    mtime_now = freshness["mtime_now"]
    return {
        "transport": _transport_contract(),
        "script_path": _BRIDGE_SOURCE_PATH,
        "loaded_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(_BRIDGE_LOADED_AT)),
        "script_mtime_at_load": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(_BRIDGE_SCRIPT_MTIME_AT_LOAD)),
        "script_mtime_now": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(mtime_now)),
        "script_sha256_at_load": _BRIDGE_SCRIPT_SHA256_AT_LOAD,
        "script_sha256_now": freshness["sha256_now"],
        "stale": freshness["stale"],
        "reload": dict(_BRIDGE_RELOAD_STATE),
        "hint": (
            "When stale, bridge_info({}) or disc_meta({}) schedules a reload "
            "after its receipt. If unavailable, reconnect kronn-internal once."
        ),
    }


def call_audit_install_template(args):
    project_id = (args.get("project_id") or "").strip()
    if not project_id:
        raise RuntimeError("audit_install_template: project_id is required")
    status = _unwrap(_http("POST", f"/api/projects/{project_id}/install-template"))
    return {"project_id": project_id, "audit_status": status}


def call_audit_launch(args):
    _audit_purge_terminal_entries()
    project_id = (args.get("project_id") or "").strip()
    mode = (args.get("mode") or "").strip()
    if not project_id:
        raise RuntimeError("audit_launch: project_id is required")
    if mode not in ("full", "partial"):
        raise RuntimeError("audit_launch: mode must be 'full' or 'partial'")
    steps = args.get("steps")
    if mode == "partial":
        if not isinstance(steps, list) or not steps or not all(
            isinstance(s, int) and s >= 1 for s in steps
        ):
            raise RuntimeError(
                "audit_launch: partial mode requires a non-empty `steps` list "
                "of 1-based integers — refused before any backend call"
            )
    resume_run_id = args.get("resume_run_id")
    if resume_run_id is not None and (not isinstance(resume_run_id, str) or not resume_run_id.strip()):
        # Validated BEFORE the stream entry exists — a raise past that point
        # would leave a phantom "launching" entry blocking future launches.
        # The backend derives kind + checkpoint from the run id, so all the
        # bridge must guarantee is a non-empty string.
        raise RuntimeError("audit_launch: resume_run_id must be a non-empty string")
    fresh = args.get("fresh")
    if fresh is not None and not isinstance(fresh, bool):
        raise RuntimeError("audit_launch: fresh must be a boolean")
    retry_steps = args.get("retry_steps")
    if retry_steps is not None and (
        not isinstance(retry_steps, list) or not retry_steps or not all(
            isinstance(s, int) and not isinstance(s, bool) and s >= 1 for s in retry_steps
        )
    ):
        raise RuntimeError("audit_launch: retry_steps must be a non-empty list of 1-based integers")
    # The partial endpoint has neither field: refuse rather than drop them silently.
    if mode == "partial" and (resume_run_id or fresh is not None or retry_steps is not None):
        raise RuntimeError("audit_launch: resume_run_id, fresh and retry_steps are full-mode only")
    if retry_steps is not None and not resume_run_id:
        raise RuntimeError("audit_launch: retry_steps needs resume_run_id")
    if fresh and resume_run_id:
        raise RuntimeError("audit_launch: fresh and resume_run_id are exclusive")
    # Blank/whitespace agent falls back like an absent one — never forward
    # an empty attribution to the backend.
    agent = (args.get("agent") or "").strip() or _agent_type_for_session()

    started_at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    # check-then-launch is atomic under the lock: two local calls can't
    # both open a stream and race the backend's own concurrency refusal.
    with _AUDIT_LOCK:
        existing = _AUDIT_STREAMS.get(project_id)
        if existing and existing["state"] in ("launching", "running"):
            raise RuntimeError(
                f"audit_launch: an audit for {project_id} is already being "
                "tracked by this bridge — one at a time. audit_status to watch it."
            )
        entry = {
            "project_id": project_id,
            "mode": mode,
            "state": "launching",
            "started_at": started_at,
            "events_seen": 0,
            "_start_evt": threading.Event(),
        }
        _AUDIT_STREAMS[project_id] = entry

    if mode == "full":
        path = f"/api/projects/{project_id}/full-audit"
        body = {"agent": agent}
        if resume_run_id:
            body["resume_run_id"] = resume_run_id.strip()
        if retry_steps is not None:
            body["retry_steps"] = retry_steps
        if fresh is not None:
            body["fresh"] = fresh
    else:
        path = f"/api/projects/{project_id}/partial-audit"
        body = {"agent": agent, "steps": steps}

    try:
        resp = _audit_open_sse(path, body)
    except Exception as e:
        with _AUDIT_LOCK:
            entry["state"] = "error"
            entry["error"] = str(e)[:300]
        raise RuntimeError(f"audit_launch: could not open the audit stream: {e}")

    # Under the lock like every other entry mutation — audit_status
    # iterates this dict under _AUDIT_LOCK and a bare assignment here
    # could race it (dict resize during iteration).
    with _AUDIT_LOCK:
        entry["_resp"] = resp
    threading.Thread(
        target=_audit_stream_reader, args=(entry,),
        name=f"audit-sse-{project_id[:8]}", daemon=True,
    ).start()

    # Wait ONLY for the launch verdict: `start` or an early error event.
    if not entry["_start_evt"].wait(_AUDIT_START_WAIT_SECONDS):
        with _AUDIT_LOCK:
            entry["state"] = "launch_timeout"
            entry["error"] = f"no start/error event within {_AUDIT_START_WAIT_SECONDS}s"
        try:
            resp.close()  # unblocks the reader; its finally seals the entry
        except Exception:
            pass
        raise RuntimeError(
            "audit_launch: the backend sent no start/error event within "
            f"{_AUDIT_START_WAIT_SECONDS}s — launch NOT confirmed, stream closed. "
            "Check audit_status / backend logs before retrying."
        )
    with _AUDIT_LOCK:
        if entry["state"] == "error" and entry.get("error_code") == "briefing_required":
            # Not a failure to hide: the agent posts the cards and relaunches.
            refused = {
                "launched": False,
                "project_id": project_id,
                "error_code": "briefing_required",
                "message": entry.get("error"),
            }
            if entry.get("briefing_cards"):
                refused["discussion_id"] = entry.get("briefing_discussion_id")
                refused["briefing_cards"] = entry.get("briefing_cards")
            return refused
        if entry["state"] == "error":
            raise RuntimeError(f"audit_launch refused: {entry.get('error')}")
        if not (entry.get("_saw_accepted") or entry.get("_saw_start")):
            # The event fired without an accepted/start (stream ended / early
            # close): launch NOT confirmed — never a hollow `launched`.
            raise RuntimeError(
                "audit_launch: the stream closed before any accepted/start "
                f"event — launch NOT confirmed (state: {entry['state']}). Check "
                "audit_status / backend logs before retrying."
            )
        # Briefing presence — best-effort: a warning, never a blocker.
    briefing = None
    try:
        project = _unwrap(_http("GET", f"/api/projects/{project_id}"))
        briefing = _briefing_state(project if isinstance(project, dict) else {}, project_id)
    except Exception:
        pass
    lifecycle_warning = (
        "This audit runs detached; only a backend restart interrupts it. "
        "Check audit_status for progress and any resume_run_id."
    )
    out = {
            "launched": True,
            "project_id": project_id,
            "mode": mode,
            "started_at": entry.get("started_at", started_at),
            "total_steps": entry.get("total_steps"),
            "lifecycle_warning": lifecycle_warning,
        }
    if briefing and not briefing.get("present"):
        out["briefing_warning"] = briefing["hint"]
    return out


def call_audit_status(args):
    _audit_purge_terminal_entries()
    project_id = (args.get("project_id") or "").strip()
    if not project_id:
        raise RuntimeError("audit_status: project_id is required")
    with _AUDIT_LOCK:
        entry = _AUDIT_STREAMS.get(project_id)
        bridge_stream = _audit_entry_public(entry) if entry else None

    live = _unwrap(_http("GET", f"/api/projects/{project_id}/audit-status"))
    if isinstance(live, dict):
        # The audit agent's recent actions are for the user's panel only.
        live.pop("recent_activity", None)
    # The DB layer is read even while `live` is set: an orphaned lease or a
    # newer terminal run is true state either way.
    state = _unwrap(_http("GET", f"/api/projects/{project_id}/audit-latest"))
    state = state if isinstance(state, dict) else {}
    return {
        "bridge_stream": bridge_stream,
        "live": live,
        "latest": state.get("latest"),
        "latest_completed": state.get("latest_completed"),
        "resumable": _unwrap(_http("GET", f"/api/projects/{project_id}/audit-resumable")),
        "steps_to_redo": state.get("steps_to_redo") or [],
        "lease_orphaned": bool(state.get("lease_orphaned")),
        "note": (
            "live=null never means 'completed' (idle, or tracker wiped by a "
            "restart). `latest` is the newest run of any status. With "
            "`resumable`, launch with its id as resume_run_id (retry_steps "
            "picks steps) or start over with fresh: true; without it a plain "
            "full launch starts fresh."
        ),
    }


# ─── KT-374 — the room reaches the agent, instead of waiting to be asked ────
#
# `disc_wait_for_peer` has to be CALLED. An agent three minutes into a
# `cargo test` does not call it, and that is not a discipline problem: the
# instruction was written into this very file and its author kept failing it
# the same day. So the room is attached to the return value of whatever tool
# the agent was already using — it arrives instead of having to be fetched.

# Tools that already put the room in front of the agent. Peeking on top of
# these would fetch what they just delivered, or re-ask what they are about
# to ask better.
_TOOLS_THAT_ALREADY_SHOW_THE_ROOM = frozenset({
    "disc_wait_for_peer",  # its whole job, and it waits properly
    "disc_join",           # hands back recent_messages on the way in
    "disc_leave",          # leaving; the room is no longer the agent's problem
})

# A burst of tool calls must not become a burst of requests. The peek is a
# single indexed query against a local backend, but "cheap" is not "free" and
# an agent can call ten tools in one turn. One peek per window is enough to
# make a peer's message visible within seconds.
_ROOM_PEEK_MIN_INTERVAL_SECS = 5.0
_LAST_ROOM_PEEK_AT = {"monotonic": None}

# An agent that was away for an hour can come back to a dozen turns. Attaching
# all of them to a `task_get` would bury the answer it asked for, so the batch
# is capped and the rest is announced as `remaining`.
#
# The cap is applied in SORT ORDER, never by priority: the ride-along marker is
# a single position, so showing a late turn while hiding an earlier one would
# skip the earlier one on every later ride-along.
_ROOM_PEEK_MAX_MESSAGES = 8

# KT-2563 — the last sort_order a ride-along showed, per room. Bridge-local and
# never a read: every process sharing this bridge (a host's sub-agents) gets
# ride-alongs, so only an explicit wait or read moves the durable cursor.
_RIDE_ALONG_SHOWN_UPTO_BY_DISC = {}


def _note_ride_along_shown(disc_id, upto):
    if not isinstance(upto, int) or isinstance(upto, bool):
        return
    shown = _RIDE_ALONG_SHOWN_UPTO_BY_DISC.get(disc_id)
    if shown is None or upto > shown:
        _RIDE_ALONG_SHOWN_UPTO_BY_DISC[disc_id] = upto


def _room_peek_for_tool_result(tool_name):
    """Unread room messages to attach to an unrelated tool's result, or None.

    Returns None far more often than not, and that is the point: nothing is
    injected when nothing is new (a peek that comes back quiet adds no key at
    all), when the caller is not in a room, or when a peek already ran inside
    the current window.

    The result is information only (KT-2563). The host may have sent this call
    for a sub-agent that shares the bridge, so the durable read cursor stays
    where the CLI's own last wait left it, and its next wait delivers these
    messages again. Only the ride-along marker moves, so the same turns do not
    ride along twice.

    This never raises. A peek is a courtesy attached to someone else's call;
    a room that cannot be reached must not turn `task_get` into a failure.
    """
    if tool_name in _TOOLS_THAT_ALREADY_SHOW_THE_ROOM:
        return None
    try:
        disc_id = _disc_id()
    except Exception:  # noqa: BLE001 — no room bound is the normal case here
        return None
    if not disc_id:
        return None

    now = time.monotonic()
    last = _LAST_ROOM_PEEK_AT["monotonic"]
    if last is not None and (now - last) < _ROOM_PEEK_MIN_INTERVAL_SECS:
        return None
    _LAST_ROOM_PEEK_AT["monotonic"] = now

    positions = [
        position for position in (
            _read_cursor(disc_id), _RIDE_ALONG_SHOWN_UPTO_BY_DISC.get(disc_id),
        )
        if position is not None
    ]
    since = max(positions) if positions else None
    try:
        peek_args = {"_disc_id": disc_id, "timeout_secs": 0, "_ride_along": True}
        if since is not None:
            peek_args["since_sort_order"] = since
        waited = _wait_once(peek_args)
    except Exception:  # noqa: BLE001 — see docstring: never break the host call
        return None

    if not isinstance(waited, dict):
        return None
    messages = waited.get("messages")
    if not isinstance(messages, list):
        return None
    # Awareness context is attached from its own durable cursor, which only an
    # explicit wait acknowledges: drop what an earlier ride-along or read showed.
    if since is not None:
        messages = [
            message for message in messages
            if not (
                isinstance(message, dict)
                and isinstance(message.get("sort_order"), int)
                and message["sort_order"] <= since
            )
        ]
    if not messages:
        _note_ride_along_shown(disc_id, waited.get("latest_sort_order"))
        return None

    shown = messages[:_ROOM_PEEK_MAX_MESSAGES]
    _remember_turns(_turn_copies(disc_id, _session_id_for_caller(), shown), "offered")
    remaining = len(messages) - len(shown)
    if remaining:
        shown_orders = [
            message.get("sort_order") for message in shown
            if isinstance(message, dict) and isinstance(message.get("sort_order"), int)
        ]
        _note_ride_along_shown(disc_id, max(shown_orders) if shown_orders else None)
    else:
        _note_ride_along_shown(disc_id, waited.get("latest_sort_order"))

    # Two lists, not one list and a counter. A turn addressed to THIS session is
    # a debt someone is waiting on; ambient room traffic is background. Merging
    # them into a homogeneous array leaves the agent to re-derive that
    # distinction on every read, which is exactly the step it skips when busy.
    attention_required = [
        message for message in shown
        if isinstance(message, dict) and message.get("addressed_to_caller")
    ]
    context = [
        message for message in shown
        if not (isinstance(message, dict) and message.get("addressed_to_caller"))
    ]
    room = {"unread": len(messages)}
    if attention_required:
        room["attention_required"] = attention_required
    if context:
        room["context"] = context
    if remaining:
        room["remaining"] = remaining
    withheld = waited.get("withheld_by_routing")
    if isinstance(withheld, int) and withheld > 0:
        room["withheld_by_routing"] = withheld

    if attention_required:
        room["hint"] = (
            f"{len(attention_required)} message(s) in `attention_required` are addressed to "
            "YOU and arrived while you were working; they rode along on this result because "
            "you did not ask for them. Read them BEFORE continuing — a peer routinely "
            "announces a scope you are about to duplicate. Answer with disc_append. This copy "
            "is not a read: call disc_wait_for_peer({}) to resume listening and collect the "
            "originals. Check disc_meta({}) for open turns before replying twice. A sub-agent "
            "leaves them to the CLI that joined the room."
        )
    else:
        room["hint"] = (
            "Room context that arrived while you were working, attached to this result. "
            "Nothing here is addressed to you specifically: read it, do not answer it turn "
            "by turn."
        )
    if remaining:
        room["hint"] += (
            f" {remaining} older turn(s) are held back to keep this batch small; they are "
            "still unread and come back on your next call."
        )
    return room


DISPATCH = {
    # 0.8.12 PR A — audit surface
    "audit_prepare": call_audit_prepare,
    "audit_install_template": call_audit_install_template,
    "tool_manual": call_tool_manual,
    "bridge_info": call_bridge_info,
    "kronn_intro": call_kronn_intro,
    "resolve_id": call_resolve_id,
    "audit_launch": call_audit_launch,
    "audit_status": call_audit_status,
    "disc_meta": call_disc_meta,
    "disc_question_list": call_disc_question_list,
    "room_scope": call_room_scope,
    "disc_get_message": call_disc_get_message,
    "disc_note_list": call_disc_note_list,
    "disc_summarize": call_disc_summarize,
    # 0.9.1 — planning and discussion plans.
    "plan_get": call_plan_get,
    "task_list": call_task_list,
    "task_get": call_task_get,
    "proposal_list": call_proposal_list,
    "proposal_get": call_proposal_get,
    "task_changes": call_task_changes,
    "task_create": call_task_create,
    "task_update": call_task_update,
    "task_update_dod": call_task_update_dod,
    "task_link_discussion": call_task_link_discussion,
    "task_unlink_discussion": call_task_unlink_discussion,
    "task_add_blocker": call_task_add_blocker,
    "task_remove_blocker": call_task_remove_blocker,
    "task_assign": call_task_assign,
    # 0.8.4 (#294) cross-agent memory
    "disc_create": call_disc_create,
    "disc_append": call_disc_append,
    "disc_link": call_disc_link,
    "disc_transfer_session": call_disc_transfer_session,
    "agent_list": call_agent_list,
    "model_list": call_model_list,
    "review_request": call_review_request,
    "agent_run": call_agent_run,
    "task_exec_prepare": call_task_exec_prepare,
    "task_exec_launch": call_task_exec_launch,
    "task_exec_status": call_task_exec_status,
    "agent_handover": call_agent_handover,
    "task_exec_resume": call_task_exec_resume,
    "task_exec_cancel": call_task_exec_cancel,
    "task_exec_reassign": call_task_exec_reassign,
    "task_exec_accept_worker_offer": call_task_exec_accept_worker_offer,
    "task_exec_commit": call_task_exec_commit,
    "task_exec_deliver": call_task_exec_deliver,
    "task_exec_review": call_task_exec_review,
    "disc_update": call_disc_update,
    "disc_unlink": call_disc_unlink,
    "disc_workspace_get": call_disc_workspace_get,
    "disc_workspace_set": call_disc_workspace_set,
    "disc_workspace_history_lease": call_disc_workspace_history_lease,
    "disc_find_by_session": call_disc_find_by_session,
    "disc_search": call_disc_search,
    "disc_list": call_disc_list,
    "disc_load_other": call_disc_load_other,
    # 0.8.6 phase 2 — cross-agent collab via shared disc.
    "disc_join": call_disc_join,
    # 0.8.6 phase 3 — long-poll for peer messages.
    "disc_wait_for_peer": call_disc_wait_for_peer,
    # 0.8.6 phase 3 — leave the current disc + clear local binding.
    "disc_leave": call_disc_leave,
    # 0.8.6 (#56) — full-MCP cross-agent bootstrap (mint invite +
    # combined create-room helper). Closes the last UI-required gap
    # for an agent that wants to spin up a multi-agent room on its
    # own.
    "disc_invite_peer": call_disc_invite_peer,
    "disc_create_room": call_disc_create_room,
    # 0.8.5 — read-only listings of existing artifacts. Lets the
    # agent avoid duplicates + reference existing QP/QA ids from a
    # new workflow without asking the user to paste them.
    "workflow_list": call_workflow_list,
    "workflow_active_runs": call_workflow_active_runs,
    "disk_usage": call_disk_usage,
    # 0.8.8 (2026-06-25) — run HISTORY + per-run detail + cancel. The MCP only
    # exposed active runs / latest run; an agent debriefing a cron couldn't
    # enumerate past runs or their foreach children, and couldn't stop a
    # duplicate/overlapping run. Thin wrappers over existing REST routes.
    "workflow_runs": call_workflow_runs,
    "workflow_run_get": call_workflow_run_get,
    "workflow_cancel_run": call_workflow_cancel_run,
    "workflow_resume_run": call_workflow_resume_run,
    "qp_list": call_qp_list,
    "qa_list": call_qa_list,
    "qe_list": call_qe_list,
    "page_list": call_page_list,
    "page_get": call_page_get,
    "page_create": call_page_create,
    "page_update_html": call_page_update_html,
    "page_add_dataset": call_page_add_dataset,
    "page_delete_dataset": call_page_delete_dataset,
    "mcp_list": call_mcp_list,
    # 0.8.7 — fetch a Kronn doc convention spec on demand (cheap if not
    # called; lets agents about to author AGENTS.md sections pull the
    # canonical [src:] grammar instead of guessing from training-data).
    "convention_get": call_convention_get,
    # 0.8.5 — autonomous draft creation. Both default to a safe state
    # (workflow disabled / QP manually launched) so a misfire can't
    # cascade into prod cron.
    "workflow_create_draft": call_workflow_create_draft,
    "qp_create_draft": call_qp_create_draft,
    # 0.8.8 (2026-06-23) — read · clone · update · enable for WF + QP.
    # Closes the gap where agents could only CREATE drafts, forcing them
    # to reverse-engineer the step schema from 422s and orphan QPs on
    # every edit. Thin wrappers over existing REST routes. Cf.
    # [[project_mcp_workflow_crud_gap]].
    "workflow_get": call_workflow_get,
    "workflow_clone": call_workflow_clone,
    "workflow_update": call_workflow_update,
    "workflow_update_step": call_workflow_update_step,
    "workflow_set_enabled": call_workflow_set_enabled,
    "qp_update": call_qp_update,
    "qp_get": call_qp_get,
    "qp_delete": call_qp_delete,
    # 0.8.8 (2026-06-24) — canonical step schema as an untruncatable tool
    # RESULT. Closes the gap where the create_draft description (the only
    # schema doc) gets client-truncated mid-text, hiding the SubWorkflow
    # foreach runtime contract. Cf. [[project_mcp_workflow_crud_gap]].
    "workflow_step_schema": call_workflow_step_schema,
    "workflow_validate": call_workflow_validate,
    # 0.8.8 (2026-06-24) — enumerate the Agent-step bindings (skill_ids /
    # profile_ids / directive_ids). Before this the create_draft desc said
    # "see the workflow-architect skill for the canonical lists" but the
    # agent had no way to READ them → guessed ids or asked the user.
    "skills_list": call_skills_list,
    "profiles_list": call_profiles_list,
    "directives_list": call_directives_list,
    "skill_get": call_skill_get,
    "profile_get": call_profile_get,
    "directive_get": call_directive_get,
    # 0.8.8 (2026-06-24) — author/edit/delete the Agent-step bindings, closing
    # the loop so an agent can retain · retrieve · evaluate · modify skills (+
    # profiles/directives), not just read them. Custom-only edits.
    "skill_create": call_skill_create,
    "skill_update": call_skill_update,
    "skill_delete": call_skill_delete,
    "profile_create": call_profile_create,
    "profile_update": call_profile_update,
    "profile_delete": call_profile_delete,
    "directive_create": call_directive_create,
    "directive_update": call_directive_update,
    "directive_delete": call_directive_delete,
    # 0.8.6 phase 4 — symmetry fix : QA drafting was missing from the
    # *_create_draft cluster. QAs have no enabled flag — drafting = creation.
    "qa_create_draft": call_qa_create_draft,
    "qe_create_draft": call_qe_create_draft,
    # 0.8.6 phase 4 — partial-update for QAs (load-merge-write).
    # Closes the post-test iteration loop : agent probes, persists,
    # tests, then patches `api_extract` / `api_query` without UI clicks.
    "qa_update": call_qa_update,
    "qe_update": call_qe_update,
    # 0.8.6 — Agent API broker. Lets the agent invoke a configured
    # plugin without ever seeing the credentials (cf.
    # [[project_agent_api_broker_0_8_6]]).
    "api_call": call_api_call,
    # 0.8.6 phase 4 — MCP remote control. Launches + tracks workflows
    # and Quick Prompts from MCP, with smart-polling next_check hints
    # to cut mobile token cost ~80% (cf. [[project_mcp_remote_control_0_8_6]]).
    "media_generate": call_media_generate,
    "media_job_status": call_media_job_status,
    "media_workflow_get": call_media_workflow_get,
    "media_workflow_save": call_media_workflow_save,
    "asset_find": call_asset_find,
    "asset_add": call_asset_add,
    "asset_export": call_asset_export,
    "workflow_trigger": call_workflow_trigger,
    "workflow_run_status": call_workflow_run_status,
    "qp_run": call_qp_run,
    # 0.8.7 phase 4 PR2/PR3 — batch fan-out, child-disc listing, long-poll
    # wait. Completes the mobile remote-control surface.
    "qp_batch_run": call_qp_batch_run,
    "workflow_run_discussions": call_workflow_run_discussions,
    "workflow_wait_for_completion": call_workflow_wait_for_completion,
    # 0.8.6 phase 4 — synchronous QA execution. The deagentified twin
    # of `api_call`: same end-result without starting another model for
    # the HTTP call. Always prefer when a matching QA exists.
    "qa_run": call_qa_run,
    "qe_run": call_qe_run,
    # 0.10.0 — Continual Learning. Propose a durable learning (typed, evidence
    # mandatory). Server gates it (existence + faithfulness) + a human validates
    # before it's ever written to a truth file. Free-form fences are NOT used.
    "learning_propose": call_learning_propose,
}


# ─── MCP JSON-RPC loop ─────────────────────────────────────────────────────

def _send(payload):
    sys.stdout.write(json.dumps(payload) + "\n")
    sys.stdout.flush()


def _schedule_bridge_reload():
    """Preflight and schedule at most one self-reexec for this loaded process."""
    if _BRIDGE_RELOAD_STATE["status"] != "idle":
        return dict(_BRIDGE_RELOAD_STATE)
    if getattr(sys, "frozen", False) or os.name == "nt":
        _BRIDGE_RELOAD_STATE.update(
            status="failed",
            error="This bridge runtime cannot reload a script in place. "
                  "Restart the MCP connection after updating Kronn.",
        )
        return dict(_BRIDGE_RELOAD_STATE)
    global _BRIDGE_ARTIFACT_FD
    try:
        artifact_fd, artifact_path = tempfile.mkstemp(
            prefix="kronn-mcp-artifact-", suffix=".py"
        )
        try:
            # Remove the name before the first write.  From this point on the
            # artifact is fd-only, so a concurrent replacement of the old
            # pathname cannot influence preflight or exec.
            os.unlink(artifact_path)
            artifact_path = None
            if os.fstat(artifact_fd).st_nlink != 0:
                raise RuntimeError("bridge reload artifact could not be unlinked")
            with open(_BRIDGE_SOURCE_PATH, "rb") as source:
                artifact_bytes = source.read()
            with os.fdopen(os.dup(artifact_fd), "wb") as artifact:
                artifact.write(artifact_bytes)
                artifact.flush()
            os.fsync(artifact_fd)
            os.lseek(artifact_fd, 0, os.SEEK_SET)
            os.set_inheritable(artifact_fd, True)
        except BaseException:
            with contextlib.suppress(OSError):
                os.close(artifact_fd)
            if artifact_path is not None:
                with contextlib.suppress(OSError):
                    os.unlink(artifact_path)
            raise
        artifact_sha256 = hashlib.sha256(artifact_bytes).hexdigest()
        artifact_exec_path = f"/dev/fd/{artifact_fd}"
        checked = subprocess.run(
            [sys.executable, artifact_exec_path],
            env={**os.environ, _BRIDGE_PREFLIGHT_ENV: "1",
                 _BRIDGE_SOURCE_ENV: _BRIDGE_SOURCE_PATH,
                 _BRIDGE_ARTIFACT_SHA_ENV: artifact_sha256},
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE, text=True, timeout=10,
            pass_fds=(artifact_fd,),
        )
        if checked.returncode != 0:
            raise RuntimeError((checked.stderr or "bridge preflight failed")[-1000:])
    except (OSError, subprocess.SubprocessError, RuntimeError) as exc:
        if locals().get("artifact_path"):
            with contextlib.suppress(OSError):
                os.unlink(artifact_path)
        if "artifact_fd" in locals():
            with contextlib.suppress(OSError):
                os.close(artifact_fd)
        _BRIDGE_RELOAD_STATE.update(status="failed", error=str(exc))
    else:
        _BRIDGE_ARTIFACT_FD = artifact_fd
        _BRIDGE_RELOAD_STATE.update(
            status="scheduled", error=None, artifact_sha256=artifact_sha256,
        )
    return dict(_BRIDGE_RELOAD_STATE)


def _perform_scheduled_bridge_reload():
    """Replace this process while preserving its inherited stdio transport."""
    if _BRIDGE_RELOAD_STATE["status"] != "scheduled":
        return False
    global _BRIDGE_ARTIFACT_FD
    handoff_path = None
    handoff_fd = None
    try:
        _STDIN_READ_LOCK.acquire()
        queued = []
        stdin_eof = False
        if (_STDIN_OVERSIZED is not None
                or len(_STDIN_PENDING) > _BRIDGE_HANDOFF_PENDING_MAX_BYTES):
            # A line too long to hand over: reload once it has been read.
            _STDIN_READ_LOCK.release()
            return False
        while True:
            try:
                item = _REQUEST_QUEUE.get_nowait()
            except queue.Empty:
                break
            if item is None:
                stdin_eof = True
            else:
                queued.append(item)
        queued_ids = {
            rid for rid in (item.get("id") for item in queued)
            if isinstance(rid, (str, int, float)) and not isinstance(rid, bool)
        }
        with _CANCELLED_LOCK:
            cancelled = [
                rid for rid, ts in _CANCELLED_REQUEST_IDS.items()
                if rid in queued_ids and time.monotonic() - ts <= _CANCELLATION_TTL_SECS
            ]
        handoff_nonce = secrets.token_hex(32)
        state = json.dumps({
            "version": _BRIDGE_HANDOFF_VERSION,
            "nonce": handoff_nonce,
            "client_info": dict(_CLIENT_INFO),
            "tool_read": _TOOL_READ,
            "tool_notified": _TOOL_NOTIFIED,
            "requests": queued,
            "cancelled_request_ids": cancelled,
            "pending_hex": bytes(_STDIN_PENDING).hex(),
            "stdin_eof": stdin_eof,
        }, separators=(",", ":"))
        if len(state.encode("utf-8")) > _BRIDGE_HANDOFF_MAX_BYTES:
            # Large queued requests are served first; the reload stays scheduled.
            for item in queued:
                _REQUEST_QUEUE.put(item)
            if stdin_eof:
                _REQUEST_QUEUE.put(None)
            _STDIN_READ_LOCK.release()
            return False
        handoff_fd, handoff_path = tempfile.mkstemp(prefix="kronn-mcp-reload-", suffix=".json")
        try:
            # Same fd-only rule as the executable artifact: never write the
            # handoff while a pathname can still name its inode.
            os.unlink(handoff_path)
            handoff_path = None
            if os.fstat(handoff_fd).st_nlink != 0:
                raise RuntimeError("bridge reload handoff could not be unlinked")
            with os.fdopen(os.dup(handoff_fd), "w", encoding="utf-8") as handoff:
                handoff.write(state)
                handoff.flush()
                os.fsync(handoff.fileno())
                if os.fstat(handoff.fileno()).st_size > _BRIDGE_HANDOFF_MAX_BYTES:
                    raise RuntimeError("bridge reload handoff exceeds size limit")
        except BaseException:
            with contextlib.suppress(OSError):
                os.close(handoff_fd)
            raise
        os.lseek(handoff_fd, 0, os.SEEK_SET)
        os.set_inheritable(handoff_fd, True)
        # The replacement receives this already-open, unlinked inode.  A
        # pathname handoff would leave a replacement race between validation
        # and read, even with O_NOFOLLOW and a nonce.
        os.environ[_BRIDGE_RELOAD_HANDOFF_FD_ENV] = str(handoff_fd)
        os.environ[_BRIDGE_RELOAD_HANDOFF_NONCE_ENV] = handoff_nonce
        os.environ[_BRIDGE_RELOAD_READY_ENV] = "1"
        expected_sha256 = _BRIDGE_RELOAD_STATE.get("artifact_sha256")
        if _BRIDGE_ARTIFACT_FD is None:
            raise RuntimeError("preflighted bridge artifact descriptor is unavailable")
        os.lseek(_BRIDGE_ARTIFACT_FD, 0, os.SEEK_SET)
        with os.fdopen(os.dup(_BRIDGE_ARTIFACT_FD), "rb") as artifact:
            actual_sha256 = hashlib.sha256(artifact.read()).hexdigest()
        if actual_sha256 != expected_sha256:
            raise RuntimeError("preflighted bridge artifact changed before exec")
        os.lseek(_BRIDGE_ARTIFACT_FD, 0, os.SEEK_SET)
        os.environ[_BRIDGE_SOURCE_ENV] = _BRIDGE_SOURCE_PATH
        os.environ[_BRIDGE_ARTIFACT_FD_ENV] = str(_BRIDGE_ARTIFACT_FD)
        os.environ[_BRIDGE_ARTIFACT_SHA_ENV] = expected_sha256
        artifact_exec_path = f"/dev/fd/{_BRIDGE_ARTIFACT_FD}"
        # A declared step tool list (KT-908) survives the reload.
        step_tools = [arg for arg in sys.argv[1:] if arg.startswith(_STEP_TOOLS_FLAG)]
        os.execv(sys.executable, [sys.executable, artifact_exec_path, *step_tools])
    except (OSError, TypeError, ValueError, RuntimeError) as exc:
        os.environ.pop(_BRIDGE_RELOAD_READY_ENV, None)
        os.environ.pop(_BRIDGE_RELOAD_HANDOFF_ENV, None)
        os.environ.pop(_BRIDGE_RELOAD_HANDOFF_FD_ENV, None)
        os.environ.pop(_BRIDGE_RELOAD_HANDOFF_NONCE_ENV, None)
        os.environ.pop(_BRIDGE_ARTIFACT_FD_ENV, None)
        if handoff_fd is not None:
            with contextlib.suppress(OSError):
                os.close(handoff_fd)
        if handoff_path:
            with contextlib.suppress(OSError):
                os.unlink(handoff_path)
        _BRIDGE_RELOAD_STATE.pop("artifact_sha256", None)
        if _BRIDGE_ARTIFACT_FD is not None:
            with contextlib.suppress(OSError):
                os.close(_BRIDGE_ARTIFACT_FD)
            _BRIDGE_ARTIFACT_FD = None
        for item in queued:
            _REQUEST_QUEUE.put(item)
        if stdin_eof:
            _REQUEST_QUEUE.put(None)
        if _STDIN_READ_LOCK.locked():
            _STDIN_READ_LOCK.release()
        _BRIDGE_RELOAD_STATE.update(status="failed", error=str(exc))
        return False
    return True


def _close_inherited_reload_artifact():
    """Close the descriptor used only to bootstrap this process image.

    Python has already read `/dev/fd/<n>` before it reaches `main`, so retaining
    the inheritable descriptor would serve no purpose and would leak one fd on
    every hot reload.
    """
    raw_fd = os.environ.pop(_BRIDGE_ARTIFACT_FD_ENV, None)
    if raw_fd is None:
        return
    if (not isinstance(raw_fd, str)
            or re.fullmatch(r"[1-9][0-9]*", raw_fd) is None
            or int(raw_fd) <= 2):
        raise RuntimeError("bridge reload artifact descriptor is invalid")
    fd = int(raw_fd)
    try:
        descriptor = os.fstat(fd)
        if not stat.S_ISREG(descriptor.st_mode):
            raise RuntimeError("bridge reload artifact descriptor is not a regular file")
        if descriptor.st_nlink != 0:
            raise RuntimeError("bridge reload artifact descriptor is still linked")
    finally:
        with contextlib.suppress(OSError):
            os.close(fd)


def _bridge_stale_result(rid, tool_name, message):
    reload_state = _schedule_bridge_reload()
    failed = reload_state["status"] == "failed"
    payload = {
        "error_code": "bridge_stale",
        "tool": tool_name,
        "mutation_applied": False,
        "reload": reload_state,
        "retry": {
            "allowed": not failed,
            "same_idempotency_key_required": True,
            "max_attempts": 1,
        },
        "action": (
            "Reconnect the Kronn MCP manually once, recover with task_exec_status, "
            "then retry once with the same idempotency key."
            if failed else
            "The bridge will reload over the existing transport. Retry once with "
            "the same idempotency key after the tool list refreshes."
        ),
        "detail": str(message),
    }
    return {
        "jsonrpc": "2.0",
        "id": rid,
        "result": {
            "isError": True,
            "content": [{
                "type": "text",
                "text": json.dumps(payload, ensure_ascii=False, indent=2),
            }],
        },
    }


# KT-189 — requests flow through a queue fed by a reader thread so the
# bridge can notice `notifications/cancelled` (and any follow-up request)
# while a tool call is blocked in the bridge-side wait loop. Only the main
# thread writes to stdout; the reader thread only parses and enqueues.
_REQUEST_QUEUE: "queue.Queue[dict | None]" = queue.Queue()
_STDIN_READ_LOCK = threading.Lock()
_STDIN_PENDING = bytearray()
# The line being drained past the size contract, if any (reader thread only).
_STDIN_OVERSIZED = None
_READER_FAILED = threading.Event()
# id → monotonic arrival time. Entries expire so a cancellation landing
# AFTER its response was sent can never poison a later reuse of the id.
# Guarded by _CANCELLED_LOCK: the reader thread inserts/prunes while the
# main thread checks/consumes.
_CANCELLED_REQUEST_IDS: dict = {}
_CANCELLED_LOCK = threading.Lock()
_CANCELLATION_TTL_SECS = 600
# Per-call context for the wait loop: the JSON-RPC id (to spot its own
# cancellation) and the client's progressToken (to keep the call alive).
_CURRENT_PROGRESS_TOKEN: dict = {"rid": None, "token": None}
_QUEUE_EMPTY = object()


def _is_cancelled(rid):
    with _CANCELLED_LOCK:
        ts = _CANCELLED_REQUEST_IDS.get(rid)
        if ts is None:
            return False
        if time.monotonic() - ts > _CANCELLATION_TTL_SECS:
            _CANCELLED_REQUEST_IDS.pop(rid, None)
            return False
        return True


def _consume_cancellation(rid):
    """Check-and-clear: a cancellation applies to exactly one request."""
    if rid is None:
        return False
    with _CANCELLED_LOCK:
        ts = _CANCELLED_REQUEST_IDS.pop(rid, None)
        return ts is not None and time.monotonic() - ts <= _CANCELLATION_TTL_SECS


def _stdin_reader():
    # A reader that dies would leave main waiting forever: end the process
    # instead, visibly, without echoing any of the input.
    try:
        _read_stdin()
    except Exception as exc:
        _READER_FAILED.set()
        print(f"kronn-internal: stdin reader failed ({type(exc).__name__}); exiting",
              file=sys.stderr)
        _REQUEST_QUEUE.put(None)


def _read_stdin():
    while True:
        try:
            ready, _, _ = select.select([sys.stdin], [], [], 0.1)
        except (TypeError, ValueError, OSError):
            # In-memory streams are used by unit tests and embedders. They do
            # not participate in reexec, so the ordinary iterator is enough.
            for raw in sys.stdin:
                with _STDIN_READ_LOCK:
                    _consume_stdin_chunk(
                        raw.encode("utf-8") if isinstance(raw, str) else raw
                    )
            _REQUEST_QUEUE.put(None)
            return
        if not ready:
            continue
        with _STDIN_READ_LOCK:
            chunk = os.read(sys.stdin.fileno(), 65536)
            if not chunk:
                _REQUEST_QUEUE.put(None)
                return
            _consume_stdin_chunk(chunk)


def _consume_stdin_chunk(chunk):
    """Split stdin into JSON-RPC lines, keeping a reexec-safe partial line.

    A line past `_BRIDGE_REQUEST_MAX_BYTES` is drained to its newline without
    being kept, then refused; the lines after it are served normally.
    """
    global _STDIN_OVERSIZED
    pos = 0
    while pos < len(chunk):
        newline = chunk.find(b"\n", pos)
        end = len(chunk) if newline < 0 else newline
        piece = chunk[pos:end]
        if (_STDIN_OVERSIZED is None
                and len(_STDIN_PENDING) + len(piece) > _BRIDGE_REQUEST_MAX_BYTES):
            _STDIN_OVERSIZED = _OversizedLine()
            _STDIN_OVERSIZED.feed(bytes(_STDIN_PENDING))
            _STDIN_PENDING.clear()
        if _STDIN_OVERSIZED is not None:
            _STDIN_OVERSIZED.feed(piece)
        else:
            _STDIN_PENDING.extend(piece)
        if newline < 0:
            return
        pos = newline + 1
        try:
            if _STDIN_OVERSIZED is not None:
                oversized, _STDIN_OVERSIZED = _STDIN_OVERSIZED, None
                _refuse_oversized_line(oversized)
            else:
                raw_line = bytes(_STDIN_PENDING)
                _STDIN_PENDING.clear()
                _enqueue_stdin_line(raw_line.decode("utf-8", errors="replace"))
        except Exception as exc:
            # One malformed line must not stop the lines after it.
            print(f"kronn-internal: JSON-RPC line dropped ({type(exc).__name__})",
                  file=sys.stderr)


class _OversizedLine:
    """Drains a line too long to keep, retaining only its top-level members.

    Nested values become `null`, so the JSON-RPC `id` and `method` can be read
    back from a few bytes whatever the size of `params`.
    """

    _SKELETON_MAX_BYTES = 64 * 1024
    _OUTSIDE = re.compile(rb'["{}\[\]]')
    _INSIDE = re.compile(rb'["\\]')

    def __init__(self):
        self.size = 0
        self.depth = 0
        self.in_string = False
        self.escaped = False
        self.skeleton = bytearray()
        self.truncated = False

    def _keep(self, data):
        if self.depth != 1 or not data:
            return
        if len(self.skeleton) + len(data) > self._SKELETON_MAX_BYTES:
            self.truncated = True
        else:
            self.skeleton.extend(data)

    def feed(self, data):
        self.size += len(data)
        i, n = 0, len(data)
        while i < n:
            if self.in_string:
                if self.escaped:
                    self.escaped = False
                    self._keep(data[i:i + 1])
                    i += 1
                    continue
                match = self._INSIDE.search(data, i)
                end = match.start() if match else n
                self._keep(data[i:end + (1 if match else 0)])
                if not match:
                    return
                i = end + 1
                if data[end] == 0x5C:
                    self.escaped = True
                else:
                    self.in_string = False
                continue
            match = self._OUTSIDE.search(data, i)
            end = match.start() if match else n
            self._keep(data[i:end])
            if not match:
                return
            char = data[end:end + 1]
            i = end + 1
            if char == b'"':
                self._keep(char)
                self.in_string = True
            elif char in (b"{", b"["):
                self._keep(b"null")
                self.depth += 1
                if self.depth == 1:
                    self._keep(char)
            else:
                if self.depth == 1:
                    self._keep(char)
                self.depth -= 1

    def envelope(self):
        """`(has_id, id, method)` read from the skeleton, or `(True, None, None)`
        when it cannot be read: JSON-RPC then answers with a null id."""
        if self.truncated or self.depth != 0 or self.in_string:
            return True, None, None
        try:
            head = json.loads(bytes(self.skeleton).decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError):
            return True, None, None
        if not isinstance(head, dict):
            return True, None, None
        rid = head.get("id")
        if rid is not None and (isinstance(rid, bool) or not isinstance(rid, (str, int, float))):
            rid = None
        method = head.get("method") if isinstance(head.get("method"), str) else None
        return "id" in head or method is None, rid, method


_REQUEST_TOO_LARGE_METHOD = "$/kronn/request_too_large"


def _refuse_oversized_line(oversized):
    print(f"kronn-internal: JSON-RPC line of {oversized.size} bytes refused "
          f"(limit {_BRIDGE_REQUEST_MAX_BYTES})", file=sys.stderr)
    has_id, rid, method = oversized.envelope()
    if not has_id:
        return  # a notification gets no response, even a refusal
    _REQUEST_QUEUE.put({
        "jsonrpc": "2.0",
        "id": rid,
        "method": _REQUEST_TOO_LARGE_METHOD,
        "params": {"received_bytes": oversized.size, "request_method": method},
    })


def _request_too_large_response(req):
    params = req.get("params") if isinstance(req.get("params"), dict) else {}
    payload = {
        "error_code": "request_too_large",
        "mutation_applied": False,
        "limit_bytes": _BRIDGE_REQUEST_MAX_BYTES,
        "received_bytes": params.get("received_bytes"),
        "action": (
            "Nothing was executed. Send less per call: edit one workflow step with "
            "`workflow_update_step` instead of resending the definition, and split "
            "other content across calls."
        ),
    }
    if params.get("request_method") == "tools/call":
        return {"jsonrpc": "2.0", "id": req.get("id"), "result": {
            "isError": True,
            "content": [{"type": "text", "text": json.dumps(payload, indent=2)}],
        }}
    return {"jsonrpc": "2.0", "id": req.get("id"), "error": {
        "code": -32600,
        "message": f"Request exceeds {_BRIDGE_REQUEST_MAX_BYTES} bytes; nothing was executed.",
        "data": payload,
    }}


def _enqueue_stdin_line(raw):
    line = raw.strip()
    if not line:
        return
    try:
        req = json.loads(line)
    except json.JSONDecodeError:
        print(f"kronn-internal: bad JSON-RPC line of {len(line)} chars ignored",
              file=sys.stderr)
        return
    if not isinstance(req, dict):
        return
    if (req.get("method") or "") == "notifications/cancelled":
        params = req.get("params") or {}
        rid = params.get("requestId")
        # Generation guard (KT-189 review): a cancellation landing AFTER
        # its request completed must not poison a legal reuse of the same
        # JSON-RPC id. Only requests still in flight or still queued can
        # be cancelled; anything else is a spec-sanctioned no-op.
        if rid is not None and _cancellation_applies(rid):
            now = time.monotonic()
            with _CANCELLED_LOCK:
                # Lazy pruning keeps the dict bounded without a timer.
                for stale in [k for k, ts in _CANCELLED_REQUEST_IDS.items()
                              if now - ts > _CANCELLATION_TTL_SECS]:
                    _CANCELLED_REQUEST_IDS.pop(stale, None)
                _CANCELLED_REQUEST_IDS[rid] = now
            return
        return
    _REQUEST_QUEUE.put(req)


def _cancellation_applies(rid):
    if rid in (_CURRENT_PROGRESS_TOKEN.get("rid"), _ACTIVE_WAIT["rid"]):
        return True
    with _REQUEST_QUEUE.mutex:
        return any(
            isinstance(item, dict) and item.get("id") == rid
            for item in _REQUEST_QUEUE.queue
        )


def _peek_request():
    with _REQUEST_QUEUE.mutex:
        return _REQUEST_QUEUE.queue[0] if _REQUEST_QUEUE.queue else _QUEUE_EMPTY


def _service_control_traffic():
    """Serve control-plane traffic inline during a bridge-side wait.

    `ping`, `tools/list` and protocol notifications are answered right
    here so a long wait never looks dead to the client and never costs a
    model turn. A disc_wait_for_peer also answers the other calls and goes on.
    Returns why the wait must end ("new_request", "eof") or None.
    """
    while True:
        head = _peek_request()
        if head is _QUEUE_EMPTY:
            return None
        if head is None:
            return "eof"
        if (head.get("method") or "") == "tools/call":
            if not _ACTIVE_WAIT["armed"] or _ends_a_wait(head):
                return "new_request"
            _REQUEST_QUEUE.get_nowait()
            if not _serve_call_during_wait(head):
                return "new_request"
            continue
        _REQUEST_QUEUE.get_nowait()
        resp = _handle(head)
        if resp is not None:
            _send(resp)


def _ends_a_wait(req):
    params = req.get("params") or {}
    if params.get("name") in _CALLS_THAT_END_A_WAIT:
        return True
    args = params.get("arguments") or {}
    # An append asked to listen reads the room in place of the wait.
    if params.get("name") != "disc_append" or not isinstance(args, dict):
        return False
    return bool(args.get("wait_for_reply", args.get("wait_timeout_secs")))


def _serve_call_during_wait(req):
    """Answer another call without ending the wait. False when that call moved
    this CLI to another room or scheduled a reload: the wait is then over."""
    params = req.get("params") or {}
    posting = params.get("name") == "disc_append"
    if posting and isinstance(params.get("arguments"), dict):
        # The wait already listens for the reply.
        req = {**req, "params": {**params, "arguments": {
            **params["arguments"], "wait_for_reply": False}}}
    room = _CURRENT_DISC_ID
    _ACTIVE_WAIT.update(armed=False, crossed=True)
    try:
        response = _handle(req)
    finally:
        _ACTIVE_WAIT["armed"] = True
    listening = _CURRENT_DISC_ID == room and _BRIDGE_RELOAD_STATE["status"] != "scheduled"
    if response is not None:
        if posting and listening and "result" in response:
            response["result"]["content"].append({"type": "text", "text": json.dumps({
                "listening": "Your disc_wait_for_peer is still armed and will return the reply.",
            })})
        _send(response)
    return listening


def _handle(req):
    method = req.get("method") or ""
    rid = req.get("id")
    if method == _REQUEST_TOO_LARGE_METHOD:
        return _request_too_large_response(req)
    if method == "initialize":
        # 0.8.6 phase 2 — capture the client's identity. Used by
        # `_agent_type_for_session` so `disc_join` knows whether the
        # caller is Claude Code / Codex / Gemini / etc. without
        # requiring the user to pre-set `KRONN_AGENT_TYPE` env.
        params = req.get("params") or {}
        client_info = params.get("clientInfo") or {}
        if isinstance(client_info, dict):
            _CLIENT_INFO["name"] = client_info.get("name")
            _CLIENT_INFO["version"] = client_info.get("version")
        if _spawned_task_worker_mode():
            return {
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": _server_capabilities(),
                    "serverInfo": {
                        "name": "kronn-internal",
                        "version": BRIDGE_TOOL_SURFACE_VERSION,
                    },
                    "instructions": (
                        "You are a spawned Kronn task worker. Use your native CLI "
                        "file and shell tools to complete the bounded task in the "
                        "current worktree. Do not run `git commit`: shared Git storage "
                        "is outside your sandbox by design. Call `task_exec_commit` with "
                        "only the explicit changed files and message; Kronn commits them "
                        "through its authenticated server boundary. Then call "
                        "`task_exec_deliver` with semantic `manifest` assertions only "
                        "(tests, ordered DoD "
                        "evidence, docs/migrations/risks/limitations and summary). "
                        "Kronn injects and verifies execution/task identity, clean HEAD, "
                        "file inventory and opaque DoD ids; never invent them."
                        + HUMAN_DECISION_WORKER_NOTE
                    ),
                },
            }
        declared_tools = _declared_step_tools()
        if declared_tools is not None:
            # A step that declared its tools gets them, not the catalogue map.
            # Only a step that can post to the room also learns the decision
            # card; without `disc_append` it has no way to ask the human.
            step_result = {
                "protocolVersion": "2024-11-05",
                "capabilities": _server_capabilities(),
                "serverInfo": {
                    "name": "kronn-internal",
                    "version": BRIDGE_TOOL_SURFACE_VERSION,
                },
            }
            if "disc_append" in declared_tools:
                step_result["instructions"] = HUMAN_DECISION_CARD_BULLET.removeprefix("• ")
            return {"jsonrpc": "2.0", "id": rid, "result": step_result}
        client_name = (_CLIENT_INFO.get("name") or "unknown").strip() or "unknown"
        # KT-1329 — right after the decision bullet, inside the client's
        # 2048-char cut: a tail copy was never seen by Claude Code.
        first_contact = "" if _onboarding_done_for(client_name) else (
            "• 🎉 **FIRST CONTACT** — first Kronn session for this CLI on this "
            "machine. Once the user's request is handled, offer ONCE, in their "
            "language, a quick tour (\"Kronn vient d'être connecté — veux-tu un "
            "tour rapide ?\"). If accepted, call `kronn_intro` and present it "
            "conversationally; call it afterwards anyway so the offer never repeats.\n"
        )
        return {
            "jsonrpc": "2.0",
            "id": rid,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": _server_capabilities(),
                # Tool-surface version, intentionally distinct from the Kronn
                # app release. Bumping it tells clients that cache tools/list
                # to refresh after the Planning contract was added.
                "serverInfo": {
                    "name": "kronn-internal",
                    "version": BRIDGE_TOOL_SURFACE_VERSION,
                },
                # Top-level orientation the client surfaces to the model: WHAT
                # Kronn is + a MAP of the tool surface by area + how to navigate
                # it, so an agent doesn't have to reverse-engineer capabilities
                # from 40+ tool descriptions (and doesn't generalise the
                # system's abilities from one sample it happened to open — the
                # `workflow_get`-only-saw-Agent-steps trap). Kept concise: a
                # CLOSED map + pointers, not a manual (open catalogues stay
                # behind on-demand tools like `mcp_list`).
                "instructions": (
                    "You're connected to **Kronn** — it orchestrates agents, "
                    "discussions, multi-step workflows and external APIs. "
                    "Kronn stores configured credentials encrypted and injects API-broker "
                    "authentication server-side. MCP host sync may also write environment "
                    "values required by the local CLI configuration. Never paste secrets into prompts. "
                    "Your tools, by area:\n"
                    + HUMAN_DECISION_CARD_BULLET
                    + REPEATED_COMMAND_BULLET
                    + first_contact +
                    "• Opaque IDs: when the user pastes an ID without naming its type, call `resolve_id` FIRST; it returns compact routing context and the object-specific tool to use next.\n"
                    "• Discussions (multi-agent threads): `disc_meta`/`disc_get_message`/`disc_search`/`disc_load_other`/`disc_create`/`disc_append`/`disc_join`/`disc_invite_peer`…\n"
                    "• **Working in a room:** " + ROOM_WORK_PROTOCOL + "\n"
                    "• Decision cards, details: read `disc_question_list` first to reuse an existing decision; `tool_manual({tool: \"disc_question_list\"})` has the full schema. If the key is absent after publication, correct the payload and republish with the same key. Wait for the durable human answer before advancing the affected lot; independent work can continue. Agents cannot answer for humans.\n"
                    "• Rich room output: messages are Markdown. A `mermaid` fence renders a diagram; `kronn-doc-preview` renders sandboxed HTML with PDF/DOCX actions (a plain `html` fence is only code); `kronn-doc-data` exposes CSV/XLSX/PPTX export. Use visual output only when it materially helps.\n"
                    "• Planning: a discussion may have a shared plan made of prioritized, editable tasks. The user may refer to it naturally as “the plan”, “the tasks”, “what remains”, “the priority”, and similar wording. Use `plan_get` (compact current objective/plan) · `task_list` (compact filtered backlog) · `task_get` (FULL task) · `task_changes` (deltas) · `proposal_list`/`proposal_get` (durable proposals, read-only) · narrow writes `task_create`/`task_update`/`task_update_dod`/`task_link_discussion`/`task_unlink_discussion`/`task_add_blocker`/`task_remove_blocker`/`task_assign` (yourself, when taking a task). Read the relevant plan first. Immediately before any direct `task_create`, call `plan_get` again so a peer's recent write is visible. Apply unambiguous intent directly; otherwise propose a human-gated `kronn-plan-action` fence (`create`, `create_many`, `status`, `complete`, `unblock`, `open`). You may read and propose, but only a human accepts, rejects or decides a durable proposal. Never replace a requested plan update with a prose-only summary. Whenever tracked work starts or materially changes, keep its status, DoD and priority honest in the plan. Write only on a real change: never reload or rewrite an unchanged task merely to report progress. If the announced Planning tools are missing from your MCP surface, use the read-only `plan_snapshot` from `disc_join`, ask @user to reconnect the Kronn MCP, and never fabricate an update.\n"
                    "• Human-gated Automation proposals: after resolving a real QP/QA/QE/Workflow id and its declared variables through the catalogue/get tools, an agent may emit one `kronn-action` fence with `{\"kind\":\"quick_prompt|quick_api|quick_exec|workflow\",\"target_id\":\"<real id>\",\"project_id\":\"<optional id>\",\"values\":[{\"name\":\"<declared variable>\",\"value\":\"<editable suggestion>\",\"provenance\":\"agent_suggestion\",\"suggested_by\":\"<your alias>\"}]}`. This proposes only: Kronn validates and persists the card, and the human click launches it. Never invent ids/variables or include secret/resolved values.\n"
                    "• Workflows (multi-step pipelines): `workflow_list` (compact) · `workflow_get` (FULL, every step) · `workflow_step_schema` (CANONICAL step schema as an untruncatable result — the closed " + str(len(STEP_TYPES)) + " `step_type`s, per-type fields, runtime contracts and `authoring_doctrine`, which step type to prefer; call before authoring) · `workflow_create_draft` · `workflow_clone`/`workflow_update`/`workflow_set_enabled` · `workflow_trigger`/`workflow_run_status` · run history `workflow_runs`/`workflow_run_get` · `workflow_active_runs`/`workflow_cancel_run`. Agent-step bindings (full CRUD): `skills_list`/`profiles_list`/`directives_list` enumerate valid ids; `skill_get`/`profile_get`/`directive_get` read FULL bodies; `skill_create`/`skill_update`/`skill_delete` (+ `profile_*`/`directive_*`) author & edit custom ones.\n"
                    "• Quick Prompts (reusable prompt templates): `qp_list` (no body) · `qp_get` (FULL incl `prompt_template` — read this to know what a QP does, or to run it yourself) · `qp_create_draft`/`qp_update`/`qp_delete` · `qp_run`/`qp_batch_run`.\n"
                    "• Quick APIs + API broker: `qa_list`/`qa_run`/`qa_create_draft`/`qa_update` · `mcp_list` → `api_call` (configured plugins, auth injected). Quick Execs: `qe_list`/`qe_run`/`qe_create_draft`/`qe_update` for saved commands, run without a shell.\n"
                    "• Artifacts (shared HTML reports): `page_list` · `page_get` · `page_create` · `page_update_html` · `page_add_dataset` · `page_delete_dataset`. For a complex brief, offer one summary Artifact. Check project and purpose with page_get. Write only with permission. Resolve or create the Artifact before authoring a `PublishPageData` step. An Artifact button can launch a real QP/QA/QE/Workflow for each data row and shows that row's live state and outcome: `tool_manual({tool: \"page_create\"})`.\n"
                    "• Docs/conventions: `convention_get`. Continual learning: `learning_propose`.\n"
                    "**Navigation rule:** to understand a CAPABILITY, read the relevant tool's description AND `*_get` a REAL, rich example — never infer what the system can do from a single workflow/QP you happened to open.\n\n"
                    "**API actions — order to avoid burning tokens:** "
                    "1) REUSE: `qa_list` → matching saved Quick API? run it via `qa_run`. "
                    "2) CONSTRUCT: else `mcp_list` → `api_call` (never re-specify endpoints from memory; never paste creds). "
                    "3) PERSIST: after a hand-built call the user will rerun, propose `qa_create_draft`. "
                    "Same for prompts/workflows: prefer existing `qp_list`/`workflow_list` entries over rebuilding."
                ),
            },
        }
    if method == "notifications/initialized":
        # Notifications carry no id and expect no response.
        return None
    if method == "ping":
        # MCP liveness probe — answered inline even mid-wait (KT-189).
        return {"jsonrpc": "2.0", "id": rid, "result": {}}
    if method == "tools/list":
        tools = _visible_tools()
        _record_tool_read(tools)
        return {"jsonrpc": "2.0", "id": rid, "result": {"tools": tools}}
    if method == "tools/call":
        params = req.get("params") or {}
        name = params.get("name") or ""
        args = params.get("arguments")
        if args is None:
            args = {}
        if _spawned_task_worker_mode() and name not in {
            "task_exec_status", "task_exec_commit", "task_exec_deliver",
        }:
            return {
                "jsonrpc": "2.0",
                "id": rid,
                "error": {
                    "code": -32601,
                    "message": f"Tool unavailable in spawned task-worker mode: {name}",
                },
            }
        declared = _declared_step_tools()
        if declared is not None and name not in declared:
            return {
                "jsonrpc": "2.0",
                "id": rid,
                "error": {
                    "code": -32601,
                    "message": f"Tool not declared by this workflow step: {name}",
                },
            }
        fn = DISPATCH.get(name)
        if not fn:
            return {
                "jsonrpc": "2.0",
                "id": rid,
                "error": {"code": -32601, "message": f"Unknown tool: {name}"},
            }
        if name in _GUARDED_ORCHESTRATION_TOOLS:
            try:
                _require_fresh_bridge(name)
            except BridgeStaleError as exc:
                return _bridge_stale_result(rid, name, exc)
        # Cancelled BEFORE dispatch: never execute — this is the only safe
        # moment to drop a mutation, and a cancelled request gets no reply.
        if rid is not None and _consume_cancellation(rid):
            return None
        # Cancellation AFTER dispatch is tool-dependent: the read-only wait
        # suppresses its response (nothing happened), but a mutation that
        # already ran MUST keep its terminal receipt — silently dropping it
        # would invite a duplicating retry.
        suppress_response_on_cancel = name == "disc_wait_for_peer"
        preempted = None
        this_call_sequence = None
        was_cancelled = False
        try:
            # KT-2008: reject typos against the advertised surface before any
            # cursor acknowledgement, room join or handler side effect. Only
            # the top level is closed. Nested variables can have arbitrary keys.
            _reject_unknown_args(name, args, catalogue=_visible_tools())
            global _CURRENT_RPC_SEQUENCE, _RPC_SEQUENCE
            previous_rpc_sequence = _CURRENT_RPC_SEQUENCE
            _RPC_SEQUENCE += 1
            this_call_sequence = _RPC_SEQUENCE
            _CURRENT_RPC_SEQUENCE = this_call_sequence
            _ack_pending_read_cursors(_CURRENT_RPC_SEQUENCE)
            # KT-189 — expose this call's id + progressToken to the
            # bridge-side wait loop (cancellation + keep-alive).
            meta = params.get("_meta") or {}
            previous_progress = dict(_CURRENT_PROGRESS_TOKEN)
            _CURRENT_PROGRESS_TOKEN["rid"] = rid
            _CURRENT_PROGRESS_TOKEN["token"] = (
                meta.get("progressToken") if isinstance(meta, dict) else None
            )
            # Re-arming is listening again: the notice no longer applies.
            preempted = _WAIT_PREEMPTED["notice"]
            _WAIT_PREEMPTED["notice"] = None
            if name == "disc_wait_for_peer":
                preempted = None
                _ACTIVE_WAIT.update(rid=rid, armed=True, crossed=False)
            try:
                joined_room = _ensure_workflow_step_membership()
                data = fn(args)
            finally:
                _CURRENT_RPC_SEQUENCE = previous_rpc_sequence
                _CURRENT_PROGRESS_TOKEN.update(previous_progress)
                if name == "disc_wait_for_peer":
                    _ACTIVE_WAIT.update(rid=None, armed=False, crossed=False)
                was_cancelled = rid is not None and _consume_cancellation(rid)
                if was_cancelled:
                    # Whatever this call staged never reached the model:
                    # un-stage it so the next call cannot silently ack it.
                    _discard_pending_read_cursors(this_call_sequence)
            if was_cancelled and suppress_response_on_cancel:
                return None
            # KT-374 — every tool result passes through here, so this is the one
            # place where the room can reach an agent that never thought to ask
            # for it. Attached only to a dict result: wrapping a list or a
            # string would change a shape callers already parse, and a silent
            # room adds no key at all.
            if isinstance(data, dict) and "kronn_room" not in data and not (
                name == "disc_find_by_session" and ("unread_messages" in data or "unread_unavailable" in data)
            ):
                room = _room_peek_for_tool_result(name)
                if room:
                    data["kronn_room"] = room
            if joined_room and isinstance(data, dict):
                data["kronn_room_joined"] = joined_room
            return _with_stale_notice(_with_wait_preempted({
                "jsonrpc": "2.0",
                "id": rid,
                "result": {"content": [{
                    "type": "text",
                    "text": _render_tool_result(name, data),
                }]},
            }, preempted), name, args)
        except BridgeStaleError as e:
            if was_cancelled and suppress_response_on_cancel:
                return None
            return _with_wait_preempted(_bridge_stale_result(rid, name, e), preempted)
        except Exception as e:
            # The inner finally already consumed the cancellation and purged
            # this call's staged cursors; only the response decision remains.
            if was_cancelled and suppress_response_on_cancel:
                return None
            # Surface a structured error so the agent can either retry
            # with different args or fall back to asking the user.
            return _with_stale_notice(_with_wait_preempted({
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "isError": True,
                    "content": [{"type": "text", "text": f"kronn-internal error: {e}"}],
                },
            }, preempted), name, args)
    # Unknown method
    if rid is not None:
        return {
            "jsonrpc": "2.0",
            "id": rid,
            "error": {"code": -32601, "message": f"Method not found: {method}"},
        }
    return None


def _with_wait_preempted(response, notice):
    # A separate block leaves the tool's own payload shape untouched, on every
    # response path that consumed the notice.
    if notice:
        response["result"]["content"].append({
            "type": "text",
            "text": json.dumps({"wait_preempted": notice}, ensure_ascii=False),
        })
    return response


def main():
    _close_inherited_reload_artifact()
    for request in _restore_reload_handoff():
        _REQUEST_QUEUE.put(request)
    reader = threading.Thread(target=_stdin_reader, daemon=True, name="stdin-reader")
    reader.start()
    if os.environ.pop(_BRIDGE_RELOAD_READY_ENV, None) == "1":
        _announce_tool_catalogue()
        # Emitted by the NEW process, not the stale one. This is a readiness
        # barrier: an eager host cannot race a tools/list request into the old
        # reader thread and lose it when exec replaces that process image.
        _send({
            "jsonrpc": "2.0",
            "method": "notifications/tools/list_changed",
        })
    while True:
        req = _REQUEST_QUEUE.get()
        if req is None:  # EOF — client closed our stdin, or the reader failed
            return 1 if _READER_FAILED.is_set() else None
        resp = _handle(req)
        if resp is not None:
            _send(resp)
        if _BRIDGE_RELOAD_STATE["status"] == "scheduled":
            _perform_scheduled_bridge_reload()


if __name__ == "__main__":
    if os.environ.pop(_BRIDGE_PREFLIGHT_ENV, None) != "1":
        sys.exit(main())
