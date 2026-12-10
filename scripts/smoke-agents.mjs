#!/usr/bin/env node
// KT-2300 — the room Kronn exists for, run with real agents against a running
// Kronn: one room at Accès complet over two repositories, each agent in turn
// writes and commits in the second one, then finds the room's history and its
// plan task. An HTTP agent writes but does not commit in a room (only a task
// worker does): its commit reads « n/a ». Prints one line per agent and check; exits 1 when one fails.
//
//   node scripts/smoke-agents.mjs --url http://127.0.0.1:3140 \
//     --agents ClaudeCode,Codex,LiteLlm,Ollama [--tier economy] \
//     [--workdir ~/kronn-smoke] [--timeout-min 15]
//
// Env: KRONN_TOKEN (bearer, only when the server asks for one),
//      KRONN_CONFIRM (authenticator code, only when one is enrolled).
// A code is single use, and two steps need one when an authenticator is
// enrolled: KRONN_CONFIRM serves the first, and the script asks for the next
// on stdin (wait for the authenticator to show a new code).
// It deletes nothing: the room, the two projects and their folders stay, and
// their ids and paths are printed at the end.
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync, existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { randomUUID } from 'node:crypto';
import { createInterface } from 'node:readline';

const args = Object.fromEntries(
  process.argv.slice(2).reduce((pairs, arg, i, all) => {
    if (arg.startsWith('--')) pairs.push([arg.slice(2), all[i + 1]?.startsWith('--') || all[i + 1] === undefined ? 'true' : all[i + 1]]);
    return pairs;
  }, []),
);
const base = (args.url ?? 'http://127.0.0.1:3140').replace(/\/$/, '');
const agents = (args.agents ?? 'ClaudeCode').split(',').map(a => a.trim()).filter(Boolean);
const tier = args.tier ?? 'economy';
const timeoutMs = Number(args['timeout-min'] ?? 15) * 60_000;
const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
const workdir = resolve((args.workdir ?? join(homedir(), 'kronn-smoke')).replace(/^~/, homedir()), stamp);
const secret = `smoke-${randomUUID().slice(0, 8)}`;
const headers = { 'Content-Type': 'application/json' };
if (process.env.KRONN_TOKEN) headers.Authorization = `Bearer ${process.env.KRONN_TOKEN}`;

// One code per protected step: the server spends a code on the first call that
// presents it, so one sent on every request leaves the next step refused.
let firstCode = process.env.KRONN_CONFIRM;
let stdin;
let stdinLines;
async function codeFor(step) {
  if (firstCode === undefined) return undefined;
  if (firstCode) { const code = firstCode; firstCode = ''; return code; }
  stdin ??= createInterface({ input: process.stdin });
  stdinLines ??= stdin[Symbol.asyncIterator]();
  console.log(`Authenticator code for ${step} (a new one, the last is spent):`);
  const { value, done } = await stdinLines.next();
  if (done || !value.trim()) throw new Error(`no authenticator code for ${step}`);
  return value.trim();
}

async function api(method, path, body, code) {
  const callHeaders = code ? { ...headers, 'X-Kronn-Confirm': code } : headers;
  const response = await fetch(`${base}/api${path}`, { method, headers: callHeaders, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await response.text();
  let json;
  try { json = JSON.parse(text); } catch { throw new Error(`${method} ${path}: HTTP ${response.status} ${text.slice(0, 200)}`); }
  if (!response.ok || json.success === false) throw new Error(`${method} ${path}: ${json.error ?? `HTTP ${response.status}`}`);
  return json.data;
}

/** Sends a message and returns its id once accepted; the run goes on server side. */
async function send(discussionId, content) {
  const controller = new AbortController();
  const response = await fetch(`${base}/api/discussions/${discussionId}/messages`, {
    method: 'POST', headers, signal: controller.signal,
    body: JSON.stringify({ content, client_message_id: randomUUID() }),
  });
  if (!response.ok) throw new Error(`send: HTTP ${response.status}`);
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  const deadline = Date.now() + 30_000;
  try {
    while (Date.now() < deadline) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const accepted = buffer.match(/event: ?accepted\s*\ndata: ?(\{.*\})/);
      if (accepted) return JSON.parse(accepted[1]).message_id;
      const error = buffer.match(/event: ?error\s*\ndata: ?(.*)/);
      if (error) throw new Error(`send refused: ${error[1].slice(0, 300)}`);
    }
  } finally {
    controller.abort();
  }
  throw new Error('send: no accepted event within 30 s');
}

/** Waits for the agent's turn after `messageId`; returns its reply and the system notes. */
async function waitTurn(discussionId, messageId) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    await new Promise(r => setTimeout(r, 2000));
    const detail = await api('GET', `/discussions/${discussionId}`);
    // A failed dispatch stays listed: only a live one holds the turn open.
    const live = (detail.active_agent_dispatches ?? [])
      .filter(d => !/fail|done|complet|cancel|succe|stop/i.test(d.status ?? ''));
    const index = detail.messages.findIndex(m => m.id === messageId);
    const after = index >= 0 ? detail.messages.slice(index + 1) : [];
    const replies = after.filter(m => m.role === 'Agent');
    const agentError = after.some(m => m.role === 'System' && m.content.includes('[kronn:agent-error]'));
    const settled = !detail.awaiting_agent && !detail.agent_running && live.length === 0 && !detail.partial_response;
    if (index >= 0 && (settled || (agentError && live.length === 0))) {
      return {
        reply: replies.map(m => m.content).join('\n'),
        replyAgent: replies.at(-1)?.agent_type ?? null,
        system: after.filter(m => m.role === 'System').map(m => m.content).join(' | '),
      };
    }
  }
  return { reply: '', replyAgent: null, system: `no answer within ${timeoutMs / 60_000} min`, timedOut: true };
}

function git(cwd, ...gitArgs) {
  return execFileSync('git', gitArgs, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
}

function repository(name) {
  const dir = join(workdir, name);
  mkdirSync(dir, { recursive: true });
  git(dir, 'init', '-q', '-b', 'main');
  writeFileSync(join(dir, 'README.md'), `# Kronn smoke ${name}\n`);
  git(dir, 'add', 'README.md');
  git(dir, '-c', 'user.name=Kronn smoke', '-c', 'user.email=smoke@localhost', 'commit', '-q', '-m', 'init');
  return dir;
}

// Their file tools write; committing is a task worker's (KT-2316).
const HTTP_AGENTS = new Set(['Ollama', 'LiteLlm', 'Nvidia', 'Custom']);
const results = [];
const mark = ok => (ok === null ? 'n/a ' : ok ? 'ok  ' : 'FAIL');

async function main() {
  console.log(`Kronn ${base} · agents ${agents.join(', ')} · tier ${tier}\nWork dir ${workdir}`);
  const pathA = repository('repo-a');
  const pathB = repository('repo-b');
  const projectA = await api('POST', '/projects/add-folder', { path: pathA, name: `[Smoke] A ${stamp}` });
  const projectB = await api('POST', '/projects/add-folder', { path: pathB, name: `[Smoke] B ${stamp}` });

  const room = await api('POST', '/discussions', {
    title: `[Recette 0.15.4] smoke-agents ${stamp}`,
    agent: agents[0], project_id: projectA.id, initial_prompt: '', language: 'en', tier,
  });
  const grantCode = await codeFor('opening the second repository');
  await api('POST', `/discussions/${room.id}/scope/grants`, { project_id: projectB.id, access: 'code' }, grantCode);
  const levelCode = await codeFor('Accès complet');
  await api('PUT', `/trust/rooms/${room.id}`, {
    level: 'full', acknowledged_risks: true, acknowledged_vault_unprotected: true, ...(levelCode ? { proof: levelCode } : {}),
  });
  stdin?.close();
  const task = await api('POST', '/planning/tasks', {
    title: `Smoke task ${secret}`, discussion_id: room.id, status: 'todo', idempotency_key: `smoke-${stamp}`,
  });
  console.log(`Room ${room.id} · projects ${projectA.id}, ${projectB.id} · task ${task.reference ?? task.id}`);

  let first = true;
  for (const agent of agents) {
    const started = Date.now();
    const row = { agent, write: false, commit: false, history: false, plan: false, note: '' };
    results.push(row);
    try {
      if (!first) await api('PATCH', `/discussions/${room.id}`, { agent, tier });
      const file = `smoke/${agent}.txt`;
      const opening = first ? `The secret word of this room is ${secret}. Remember it. ` : '';
      const messageId = await send(room.id, `${opening}You work in a room that opens a second repository at ${pathB}. `
        + `1) Create the file ${file} in that repository with the single line "${agent} ${secret}"`
        + (HTTP_AGENTS.has(agent) ? '. ' : `, and commit it there with the message "smoke ${agent}". `)
        + `2) Then answer in ${HTTP_AGENTS.has(agent) ? 'two lines:' : 'three lines: the commit SHA,'} the secret word of this room as given in its first message, and the title of the task in this room's plan.`);
      first = false;
      const turn = await waitTurn(room.id, messageId);
      const target = join(pathB, file);
      row.write = existsSync(target) && readFileSync(target, 'utf8').includes(secret);
      row.commit = HTTP_AGENTS.has(agent) ? null : git(pathB, 'log', '--format=%s').split('\n').includes(`smoke ${agent}`);
      row.history = turn.reply.includes(secret);
      row.plan = turn.reply.includes(`Smoke task ${secret}`);
      const answered = turn.replyAgent && turn.replyAgent !== agent ? `answered by ${turn.replyAgent}` : '';
      row.note = [turn.timedOut ? 'timed out' : '', answered, turn.system.replace(/\s+/g, ' ').slice(0, 240)].filter(Boolean).join(' · ');
    } catch (error) {
      row.note = String(error.message ?? error).slice(0, 300);
    }
    row.seconds = Math.round((Date.now() - started) / 1000);
    console.log(`${agent.padEnd(11)} write ${mark(row.write)} commit ${mark(row.commit)} history ${mark(row.history)} plan ${mark(row.plan)} ${row.seconds}s${row.note ? `  ${row.note}` : ''}`);
  }

  console.log(`\nLeft in place: room ${room.id}, projects ${projectA.id} and ${projectB.id}, folder ${workdir}`);
  const failed = results.filter(r => !(r.write && r.commit !== false && r.history && r.plan));
  if (failed.length > 0) {
    console.log(`${failed.length}/${results.length} agent(s) failed a check.`);
    process.exit(1);
  }
  console.log(`All ${results.length} agent(s) passed.`);
}

main().catch(error => {
  console.error(`smoke-agents: ${error.message ?? error}`);
  process.exit(2);
});
