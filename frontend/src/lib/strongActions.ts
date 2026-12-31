// KT-2332 — what the strong-confirmation dialog names: the action in plain
// words, whose it is when the screen knows the name, and why the code is asked.
// Never the route or an id. The routes are `ALWAYS`, `CONDITIONAL` and
// `SENSITIVE_DELETES` of backend/src/core/strong_confirm.rs, and the answer to
// Kronn's Docker elevation card, which asks in its handler.
import type { McpConfigDisplay, McpLaunchReview } from '../types/generated';
import { AGENT_LABELS } from './constants';

type T = (key: string, ...args: (string | number)[]) => string;

/** Why an action asks for the code: one sentence per kind. */
export type StrongReason = 'secret' | 'delete' | 'reach' | 'instance' | 'approval' | 'credential' | 'contact' | 'other';

export type StrongSubjectKind = 'project' | 'plugin' | 'connection' | 'agent';

/** A refused call, as the dialog names it. */
export interface StrongAction {
  /** The i18n key of the action; `{0}` is the subject when it has one. Null
   *  for a route this table does not name: the dialog then gives the reason alone. */
  key: string | null;
  reason: StrongReason;
  subject?: { kind: StrongSubjectKind; id: string };
  /** KT-2355 — the launch an approval names, as the screen showed it. */
  launch?: McpLaunchReview;
  /** KT-2355 — the credentials a save changes, by name only. */
  credentialKeys?: string[];
}

interface Rule {
  method: string;
  /** `/api/…` with `{name}` segments. */
  pattern: string;
  key: string | ((body: unknown, id?: string) => string);
  reason: StrongReason | ((body: unknown) => StrongReason);
  /** The `{…}` segment, or the request body (an agent), that names the subject. */
  subject?: StrongSubjectKind;
  /** The body names a launch the screen showed, by its digest. */
  launch?: true;
}

const field = (body: unknown, name: string): unknown =>
  typeof body === 'object' && body !== null ? (body as Record<string, unknown>)[name] : undefined;

/** One field per request in the UI; anything else gets the general sentence. */
function validationsKey(body: unknown): string {
  const access = field(body, 'access');
  const trustDocker = field(body, 'trust_docker');
  if (access === undefined && trustDocker === true) return 'strongConfirm.do.validationsTrustDocker';
  if (trustDocker === undefined && access === 'docker') return 'strongConfirm.do.validationsDocker';
  if (trustDocker === undefined && access === 'full') return 'strongConfirm.do.validationsFull';
  return 'strongConfirm.do.validationsAccess';
}

const isRecord = (body: unknown): body is Record<string, unknown> =>
  typeof body === 'object' && body !== null && !Array.isArray(body);

/** KT-2342 — where a plugin save opens it. A field set off or to `None` opens nothing. */
function openedScopes(body: unknown): string[] {
  const sync = field(body, 'host_sync');
  return [
    // A project link can widen reach independently of the other flags.
    Array.isArray(field(body, 'project_ids')) && 'strongConfirm.do.pluginScope',
    field(body, 'include_general') === true && 'strongConfirm.do.pluginGeneral',
    field(body, 'is_global') === true && 'strongConfirm.do.pluginGlobal',
    (sync === 'GlobalOnly' || sync === 'MirrorAll') && 'strongConfirm.do.pluginHostSync',
  ].filter((key): key is string => typeof key === 'string');
}

/** KT-2355 — a save that writes the launch: its arguments, or its env, whose
 *  keys and undeclared values are part of what it runs. */
const namesLaunch = (body: unknown) =>
  Array.isArray(field(body, 'args_override')) || isRecord(field(body, 'env'));

// KT-2355 — what the screen loaded of each plugin config: whether its CLI files
// get it, and which of its env keys are declared credentials (names only).
const pluginConfigs = new Map<string, { synced: boolean; envKeys: string[]; credentialKeys: string[] }>();

export function rememberPluginConfigs(configs: readonly McpConfigDisplay[] | null | undefined) {
  for (const config of configs ?? []) {
    // An older server may leave a field out: read as a config no CLI file gets.
    pluginConfigs.set(config.id, {
      synced: (config.host_sync ?? 'None') !== 'None',
      envKeys: config.env_keys ?? [],
      credentialKeys: config.credential_keys ?? [],
    });
  }
}

/** The declared credentials an env-only save of a plugin in the CLI files sends,
 *  when it keeps the same keys and sends nothing else; null otherwise. */
function credentialSave(body: unknown, id?: string): string[] | null {
  const env = field(body, 'env');
  const config = id ? pluginConfigs.get(id) : undefined;
  if (!isRecord(body) || !isRecord(env) || !config?.synced || Object.keys(body).length !== 1) return null;
  const keys = Object.keys(env).sort();
  const same = keys.length > 0 && keys.join('\n') === [...config.envKeys].sort().join('\n');
  return same && keys.every(key => config.credentialKeys.includes(key)) ? keys : null;
}

/** A plugin save names the launch, the one place it opens, or both. The access
 *  journal passes the route's id, not the body: it names both, never one. */
function pluginSaveKey(body: unknown, id?: string): string {
  if (!isRecord(body)) return 'strongConfirm.do.pluginSave';
  const opened = openedScopes(body);
  if (namesLaunch(body)) {
    if (opened.length > 0) return 'strongConfirm.do.pluginSave';
    if (Array.isArray(field(body, 'args_override'))) return 'strongConfirm.do.pluginLaunch';
    return credentialSave(body, id) ? 'strongConfirm.do.pluginCredential' : 'strongConfirm.do.pluginLaunchEnv';
  }
  return opened.length === 1 ? opened[0] : 'strongConfirm.do.pluginScope';
}

const pluginSaveReason = (body: unknown): StrongReason =>
  !isRecord(body) || namesLaunch(body) ? 'credential' : 'reach';

// KT-2355 — the launches the screen showed for approval, by digest, so the code
// dialog shows the very launch the approval names.
const launchReviews = new Map<string, McpLaunchReview>();

export function rememberLaunchReviews(reviews: readonly (McpLaunchReview | null | undefined)[] | null | undefined) {
  for (const review of reviews ?? []) {
    if (review?.digest) launchReviews.set(review.digest, review);
  }
}

// The access policies the screen loaded, by plugin server (KT-2342).
const storedPolicies = new Map<string, unknown>();

export function rememberAccessPolicies(entries: readonly { server_id: string; policy: unknown }[] | null | undefined) {
  storedPolicies.clear();
  for (const entry of entries ?? []) storedPolicies.set(entry.server_id, entry.policy);
}

const ruleKind = (policy: unknown) => field(field(policy, 'access'), 'kind');

/** KT-2342 — an agent access policy removed, opened to all agents, or widened
 *  otherwise. « Every agent » only when the plugin's rule alone changes to it. */
function accessPolicyKey(body: unknown, serverId?: string): string {
  const policy = field(body, 'policy');
  if (policy === null) return 'strongConfirm.do.pluginAccessRemoved';
  const stored = serverId === undefined ? undefined : storedPolicies.get(serverId);
  const onlyTheRule = stored !== undefined
    && ruleKind(stored) !== 'all'
    && JSON.stringify(field(stored, 'endpoints') ?? []) === JSON.stringify(field(policy, 'endpoints') ?? []);
  return ruleKind(policy) === 'all' && onlyTheRule
    ? 'strongConfirm.do.pluginAccessAll'
    : 'strongConfirm.do.pluginAccess';
}

/** The scope a human answer grants to Docker or a project MCP tool. */
function elevationKey(body: unknown): string {
  const chosen = field(body, 'selected_option_ids');
  if (Array.isArray(chosen) && chosen.includes('allow-mcp-discussion')) return 'strongConfirm.do.mcpDiscussionTool';
  return Array.isArray(chosen) && chosen.includes('project')
    ? 'strongConfirm.do.dockerElevationProject'
    : 'strongConfirm.do.dockerElevationDiscussion';
}

/** KT-2152 — the review's shown lines, and whether the same code enables their workflows. */
function workflowLinesKey(body: unknown): string {
  const ids = field(body, 'ids');
  return Array.isArray(ids) && ids.length > 0
    ? 'strongConfirm.do.workflowApproveLinesEnable'
    : 'strongConfirm.do.workflowApproveLines';
}

const RULES: readonly Rule[] = [
  { method: 'POST', pattern: '/api/config/recovery/set', key: 'strongConfirm.do.recoverySet', reason: 'secret' },
  { method: 'GET', pattern: '/api/config/export', key: 'strongConfirm.do.configExport', reason: 'secret' },
  { method: 'POST', pattern: '/api/mcps/configs/{id}/reveal', key: 'strongConfirm.do.secretReveal', reason: 'secret', subject: 'plugin' },
  { method: 'POST', pattern: '/api/external-api/connections/{id}/reveal', key: 'strongConfirm.do.secretReveal', reason: 'secret', subject: 'connection' },
  { method: 'POST', pattern: '/api/execution-context/{kind}/{id}/reveal', key: 'strongConfirm.do.runReveal', reason: 'secret' },
  { method: 'POST', pattern: '/api/config/auth-token/regenerate', key: 'strongConfirm.do.authToken', reason: 'secret' },
  { method: 'POST', pattern: '/api/config/sync-agent-tokens', key: 'strongConfirm.do.syncAgentTokens', reason: 'secret' },
  { method: 'POST', pattern: '/api/mcps/bundles/export', key: 'strongConfirm.do.bundleExport', reason: 'secret' },
  { method: 'POST', pattern: '/api/exports/{approval}/kept', key: 'strongConfirm.do.exportKept', reason: 'secret' },
  { method: 'POST', pattern: '/api/mcps/bundles/import', key: 'strongConfirm.do.pluginLaunchImport', reason: 'credential' },
  { method: 'POST', pattern: '/api/mcps/configs', key: 'strongConfirm.do.pluginCreateLaunch', reason: 'approval' },
  { method: 'POST', pattern: '/api/mcps/host-discovery/adopt', key: 'strongConfirm.do.pluginAdoptLaunch', reason: 'approval' },
  { method: 'POST', pattern: '/api/mcps/configs/{id}/approve-launch', key: 'strongConfirm.do.pluginApproveLaunch', reason: 'approval', subject: 'plugin', launch: true },
  { method: 'PUT', pattern: '/api/mcps/custom/{id}', key: 'strongConfirm.do.customPluginAddress', reason: 'secret' },
  { method: 'PUT', pattern: '/api/external-api/connections/{id}', key: 'strongConfirm.do.connectionAddress', reason: 'secret', subject: 'connection' },
  { method: 'POST', pattern: '/api/config/network-exposure', key: 'strongConfirm.do.networkExposure', reason: 'reach' },
  { method: 'POST', pattern: '/api/config/server', key: 'strongConfirm.do.serverSettings', reason: 'reach' },
  { method: 'PUT', pattern: '/api/projects/{id}/github', key: 'strongConfirm.do.projectGithub', reason: 'reach', subject: 'project' },
  { method: 'PUT', pattern: '/api/projects/{id}/validations-access', key: validationsKey, reason: 'reach', subject: 'project' },
  { method: 'PUT', pattern: '/api/projects/{id}/lane-seeds', key: 'strongConfirm.do.laneSeeds', reason: 'reach', subject: 'project' },
  { method: 'PATCH', pattern: '/api/mcps/configs/{id}', key: pluginSaveKey, reason: pluginSaveReason, subject: 'plugin' },
  { method: 'PATCH', pattern: '/api/mcps/configs/{id}/projects', key: 'strongConfirm.do.pluginProjects', reason: 'reach', subject: 'plugin' },
  { method: 'PUT', pattern: '/api/mcps/servers/{id}/access-policy', key: accessPolicyKey, reason: 'reach', subject: 'plugin' },
  { method: 'POST', pattern: '/api/projects/bootstrap', key: 'strongConfirm.do.bootstrapPlugins', reason: 'reach' },
  { method: 'POST', pattern: '/api/discussions/{id}/questions/{question_id}/answer', key: elevationKey, reason: 'reach' },
  { method: 'POST', pattern: '/api/mcps/playwright/install-browser', key: 'disc.browserInstall.action', reason: 'instance' },
  { method: 'POST', pattern: '/api/agents/install', key: 'strongConfirm.do.agentInstall', reason: 'instance', subject: 'agent' },
  { method: 'POST', pattern: '/api/agents/uninstall', key: 'strongConfirm.do.agentUninstall', reason: 'instance', subject: 'agent' },
  { method: 'POST', pattern: '/api/setup/reset', key: 'strongConfirm.do.setupReset', reason: 'instance' },
  { method: 'POST', pattern: '/api/config/import', key: 'strongConfirm.do.configImport', reason: 'instance' },
  { method: 'POST', pattern: '/api/config/recovery/reencrypt', key: 'strongConfirm.do.recoveryReencrypt', reason: 'instance' },
  { method: 'POST', pattern: '/api/pages/import', key: 'strongConfirm.do.pageImport', reason: 'instance' },
  { method: 'POST', pattern: '/api/quick-execs/{id}/activate', key: 'strongConfirm.do.quickExecActivate', reason: 'approval' },
  { method: 'POST', pattern: '/api/quick-execs/activate-batch', key: 'strongConfirm.do.quickExecActivateBatch', reason: 'approval' },
  { method: 'POST', pattern: '/api/quick-execs', key: 'strongConfirm.do.quickExecApprove', reason: 'approval' },
  { method: 'PUT', pattern: '/api/quick-execs/{id}', key: 'strongConfirm.do.quickExecApprove', reason: 'approval' },
  { method: 'POST', pattern: '/api/projects/{id}/repository-resources/approve', key: 'strongConfirm.do.repositoryApprove', reason: 'approval', subject: 'project' },
  // KT-2353 — « Publier N PR »: named; none of the reasons above is its own.
  { method: 'POST', pattern: '/api/media/workflows/{id}/approve', key: 'strongConfirm.do.mediaWorkflowApprove', reason: 'approval' },
  { method: 'POST', pattern: '/api/discussions/{id}/publication/publish', key: 'strongConfirm.do.publishRequests', reason: 'other' },
  { method: 'POST', pattern: '/api/workflows', key: 'strongConfirm.do.workflowApprove', reason: 'approval' },
  { method: 'POST', pattern: '/api/workflows/bundle/human', key: 'strongConfirm.do.workflowApprove', reason: 'approval' },
  { method: 'PUT', pattern: '/api/workflows/{id}', key: 'strongConfirm.do.workflowApprove', reason: 'approval' },
  { method: 'PATCH', pattern: '/api/workflows/{id}/step', key: 'strongConfirm.do.workflowApprove', reason: 'approval' },
  { method: 'POST', pattern: '/api/workflows/approve-lines', key: workflowLinesKey, reason: 'approval' },
  { method: 'POST', pattern: '/api/human-credentials/enrol', key: 'strongConfirm.do.credentialEnrol', reason: 'credential' },
  { method: 'POST', pattern: '/api/human-credentials/revoke', key: 'strongConfirm.do.credentialRevoke', reason: 'credential' },
  { method: 'POST', pattern: '/api/human-credentials/rotate', key: 'strongConfirm.do.credentialRotate', reason: 'credential' },
  { method: 'POST', pattern: '/api/human-credentials/admin/rotate', key: 'strongConfirm.do.adminRotate', reason: 'credential' },
  // KT-2369 — each grant of access to a contact: a pairing code, a contact, a
  // share, a deleted contact's discussions given back.
  { method: 'POST', pattern: '/api/contacts/pairing-offer', key: 'strongConfirm.do.pairingOffer', reason: 'contact' },
  { method: 'POST', pattern: '/api/contacts/{id}/give-back', key: 'strongConfirm.do.contactGiveBack', reason: 'contact' },
  { method: 'POST', pattern: '/api/contacts/{id}/chat', key: 'strongConfirm.do.contactChat', reason: 'contact' },
  { method: 'POST', pattern: '/api/contacts', key: 'strongConfirm.do.contactAdd', reason: 'contact' },
  { method: 'POST', pattern: '/api/discussions/{id}/share', key: 'strongConfirm.do.discussionShare', reason: 'contact' },
  { method: 'DELETE', pattern: '/api/projects/{id}', key: 'strongConfirm.do.projectDelete', reason: 'delete', subject: 'project' },
  { method: 'DELETE', pattern: '/api/mcps/configs/{id}', key: 'strongConfirm.do.deleteWithSecrets', reason: 'delete', subject: 'plugin' },
  { method: 'DELETE', pattern: '/api/external-api/connections/{id}', key: 'strongConfirm.do.deleteWithSecrets', reason: 'delete', subject: 'connection' },
  { method: 'DELETE', pattern: '/api/config/api-keys/{id}', key: 'strongConfirm.do.apiKeyDelete', reason: 'delete' },
  { method: 'DELETE', pattern: '/api/config/recovery/set-aside-files/{name}', key: 'strongConfirm.do.setAsideDelete', reason: 'delete' },
];

const GENERIC: StrongAction = { key: null, reason: 'other' };

const decode = (segment: string) => {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
};

/** The values of the pattern's `{…}` segments, or null when `path` is not it. */
function matchPath(pattern: string, path: string): string[] | null {
  const want = pattern.split('/');
  const got = path.split('?')[0].split('/');
  if (want.length !== got.length) return null;
  const values: string[] = [];
  for (let i = 0; i < want.length; i += 1) {
    if (want[i].startsWith('{')) {
      if (got[i] === '') return null;
      values.push(decode(got[i]));
    } else if (want[i] !== got[i]) {
      return null;
    }
  }
  return values;
}

/** Name the refused call `method path`, whose body was `body`. */
export function describeStrongAction(method: string, path: string, body?: unknown): StrongAction {
  const verb = method.toUpperCase();
  for (const rule of RULES) {
    if (rule.method !== verb) continue;
    const values = matchPath(rule.pattern, path);
    if (!values) continue;
    const key = typeof rule.key === 'function' ? rule.key(body, values[0]) : rule.key;
    let subject: StrongAction['subject'];
    if (rule.subject === 'agent') {
      if (typeof body === 'string') subject = { kind: 'agent', id: body };
    } else if (rule.subject && values[0]) {
      subject = { kind: rule.subject, id: values[0] };
    }
    const reason = typeof rule.reason === 'function' ? rule.reason(body) : rule.reason;
    const digest = rule.launch ? field(body, 'digest') : undefined;
    const launch = typeof digest === 'string' ? launchReviews.get(digest) : undefined;
    const credentialKeys = key === 'strongConfirm.do.pluginCredential' ? credentialSave(body, values[0]) : null;
    const action: StrongAction = { key, reason };
    if (subject) action.subject = subject;
    if (credentialKeys) action.credentialKeys = credentialKeys;
    else if (launch) action.launch = launch;
    return action;
  }
  return GENERIC;
}

// The names the screen already loaded (projects, plugins, connections), so a
// dialog opened deep in a request names its object without another call.
const known: Record<Exclude<StrongSubjectKind, 'agent'>, Map<string, string>> = {
  project: new Map(),
  plugin: new Map(),
  connection: new Map(),
};

export function rememberSubjectNames(
  kind: Exclude<StrongSubjectKind, 'agent'>,
  items: readonly { id: string; name: string }[] | null | undefined,
) {
  for (const item of items ?? []) {
    if (item.id && item.name) known[kind].set(item.id, item.name);
  }
}

/** The name of an object the screen already loaded. */
export function subjectName(kind: Exclude<StrongSubjectKind, 'agent'>, id: string): string | undefined {
  return known[kind].get(id);
}

const SUBJECT_KEYS: Record<StrongSubjectKind, { named: string; unnamed: string }> = {
  project: { named: 'strongConfirm.subject.projectNamed', unnamed: 'strongConfirm.subject.project' },
  plugin: { named: 'strongConfirm.subject.pluginNamed', unnamed: 'strongConfirm.subject.plugin' },
  connection: { named: 'strongConfirm.subject.connectionNamed', unnamed: 'strongConfirm.subject.connection' },
  agent: { named: 'strongConfirm.subject.agentNamed', unnamed: 'strongConfirm.subject.agent' },
};

const REASON_KEYS: Record<StrongReason, string> = {
  secret: 'strongConfirm.why.secret',
  delete: 'strongConfirm.why.delete',
  reach: 'strongConfirm.why.reach',
  instance: 'strongConfirm.why.instance',
  approval: 'strongConfirm.why.approval',
  credential: 'strongConfirm.why.credential',
  contact: 'strongConfirm.why.contact',
  other: 'strongConfirm.why.other',
};

function subjectText(t: T, subject: NonNullable<StrongAction['subject']>): string {
  const name = subject.kind === 'agent' ? AGENT_LABELS[subject.id] : known[subject.kind].get(subject.id);
  const keys = SUBJECT_KEYS[subject.kind];
  return name ? t(keys.named, name) : t(keys.unnamed);
}

/** The action line and the reason sentence, in the interface's language. */
export function strongActionText(t: T, action: StrongAction): { action: string | null; why: string } {
  return {
    action: action.key ? t(action.key, action.subject ? subjectText(t, action.subject) : '') : null,
    why: t(REASON_KEYS[action.reason]),
  };
}

// KT-2335 — the trust routes the access journal names besides the ones above:
// backend/src/api/trust.rs binds a code to `METHOD /pattern` and an object
// (`instance`, `room:<id>`, each with `/<agent>` for one agent, or the agent).
interface JournalRule {
  method: string;
  pattern: string;
  key: string;
  /** The object ends with the agent the action is about. */
  agent?: boolean;
}

const TRUST_RULES: readonly JournalRule[] = [
  { method: 'PUT', pattern: '/api/trust/instance', key: 'trust.audit.action.instanceLevel' },
  { method: 'PUT', pattern: '/api/trust/workflows/{id}', key: 'trust.audit.action.workflowLevel' },
  { method: 'DELETE', pattern: '/api/trust/workflows/{id}', key: 'trust.audit.action.workflowLevelCleared' },
  { method: 'PUT', pattern: '/api/trust/rooms/{id}', key: 'trust.audit.action.roomLevel' },
  { method: 'DELETE', pattern: '/api/trust/rooms/{id}', key: 'trust.audit.action.roomLevelCleared' },
  { method: 'PUT', pattern: '/api/trust/instance/agents/{agent}', key: 'trust.audit.action.agentLevel', agent: true },
  { method: 'DELETE', pattern: '/api/trust/instance/agents/{agent}', key: 'trust.audit.action.agentLevelCleared', agent: true },
  { method: 'PUT', pattern: '/api/trust/workflows/{id}/agents/{agent}', key: 'trust.audit.action.agentLevel', agent: true },
  { method: 'DELETE', pattern: '/api/trust/workflows/{id}/agents/{agent}', key: 'trust.audit.action.agentLevelCleared', agent: true },
  { method: 'PUT', pattern: '/api/trust/rooms/{id}/agents/{agent}', key: 'trust.audit.action.agentLevel', agent: true },
  { method: 'DELETE', pattern: '/api/trust/rooms/{id}/agents/{agent}', key: 'trust.audit.action.agentLevelCleared', agent: true },
  { method: 'POST', pattern: '/api/config/agent-access', key: 'trust.audit.action.agentLevel', agent: true },
  { method: 'POST', pattern: '/api/trust/proof/enroll', key: 'trust.audit.action.proofEnroll' },
  { method: 'POST', pattern: '/api/trust/proof/confirm', key: 'trust.audit.action.proofEnroll' },
  { method: 'POST', pattern: '/api/trust/proof/recovery-codes', key: 'trust.audit.action.proofRecoveryCodes' },
  { method: 'POST', pattern: '/api/trust/proof/disable', key: 'trust.audit.action.proofDisable' },
  { method: 'POST', pattern: '/api/trust/quick-exec-blocks/lift', key: 'trust.audit.action.liftBlock' },
];

/** The call a journal line names (`METHOD /pattern`, and its object), in plain
 *  words; null for a call no table names, which the line then leaves out. */
export function journalActionText(t: T, route: string | null | undefined, object: string | null | undefined): string | null {
  const space = route?.indexOf(' ') ?? -1;
  if (!route || space < 0) return null;
  const method = route.slice(0, space).toUpperCase();
  const pattern = route.slice(space + 1);
  const rule = TRUST_RULES.find(candidate => candidate.method === method && candidate.pattern === pattern);
  if (rule) {
    if (!rule.agent) return t(rule.key);
    const agent = object?.split('/').pop() ?? '';
    return t(rule.key, AGENT_LABELS[agent] ?? t(SUBJECT_KEYS.agent.unnamed));
  }
  // A strong-confirmation route: its object is the values of its `{…}` segments.
  const values = object && object !== '-' ? object.split('/') : [];
  let next = 0;
  const path = pattern
    .split('/')
    .map(segment => (segment.startsWith('{') ? encodeURIComponent(values[next++] ?? '') : segment))
    .join('/');
  return strongActionText(t, describeStrongAction(method, path, values.join('/'))).action;
}
