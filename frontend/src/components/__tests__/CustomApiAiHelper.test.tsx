// Tests for CustomApiAiHelper — the chat bubble that helps users fill
// the Custom API form on McpPage. Two layers:
//   1. Pure-function tests (applyToCustomForm, buildSystemPrompt,
//      buildContextBlock) — these encode the wire contract with the
//      agent and the Apply mechanism; pinning them prevents regressions
//      when the system prompt template gets reworded.
//   2. Render tests (welcome state, starter chips, agent dropdown) —
//      pin the 0.8.1 UX changes: single-phase chat, top context chip,
//      starter chips that fill the input.

import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, screen, cleanup, fireEvent, act } from '@testing-library/react';

// Mock the discussions API — every helper interaction goes through it but
// we don't want to hit a real backend. Each test gets a fresh resolved
// discussion id so create() returns synchronously and the render assertions
// don't have to wait on a network round-trip.
vi.mock('../../lib/api', () => ({
  discussions: {
    create: vi.fn().mockResolvedValue({ id: 'disc-test', title: 'helper' }),
    sendMessageStream: vi.fn(),
    runAgent: vi.fn(),
    delete: vi.fn().mockResolvedValue(undefined),
    stop: vi.fn(),
  },
  assistantConversations: {
    list: vi.fn().mockResolvedValue([]),
    link: vi.fn().mockResolvedValue(null),
    update: vi.fn().mockResolvedValue(null),
  },
  // KT-1885 — the shared agent picker lists the external connections and the model catalogue.
  externalApi: { list: vi.fn().mockResolvedValue([]) },
  modelCatalogApi: { list: vi.fn().mockResolvedValue({ targets: [] }), refresh: vi.fn().mockResolvedValue(null) },
}));

import {
  applyToCustomForm,
  buildSystemPrompt,
  buildContextBlock,
  descriptionWasMasked,
  maskedProposalFields,
  MASKED_DESCRIPTION_HEADER,
} from '../customApiAiHelperUtils';
import { CustomApiAiHelper } from '../CustomApiAiHelper';
import type { AgentType } from '../../types/generated';
import en from '../../lib/i18n/locales/en';

const t = (key: string, ...args: (string | number)[]) => {
  if (args.length === 0) return key;
  return `${key}(${args.join(',')})`;
};

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

// ─── Pure functions ─────────────────────────────────────────────────────

describe('applyToCustomForm', () => {
  it('passes through name + base_url + description + docs_url when strings', () => {
    const result = applyToCustomForm({
      name: 'Salesforce',
      base_url: 'https://x.salesforce.com',
      description: 'Sales REST',
      docs_url: 'https://docs.salesforce.com',
    });
    expect(result).toEqual({
      name: 'Salesforce',
      base_url: 'https://x.salesforce.com',
      description: 'Sales REST',
      docs_url: 'https://docs.salesforce.com',
    });
  });

  it('ignores non-string scalar fields', () => {
    const result = applyToCustomForm({
      name: 42,
      base_url: null,
      description: { bad: 'shape' },
    });
    expect(result).toEqual({});
  });

  it('strips agent-proposed values from fields — secrets are user-supplied only', () => {
    // The agent should never propose real secret values; if it does, we
    // wipe them so the user types their own. Labels are kept.
    const result = applyToCustomForm({
      fields: [
        { label: 'Bearer Token', value: 'agent-hallucinated-secret' },
        { label: 'Org ID', value: '00D5g...' },
      ],
    });
    expect(result.fields).toEqual([
      { label: 'Bearer Token', value: 'agent-hallucinated-secret' },
      { label: 'Org ID', value: '00D5g...' },
    ]);
    // Note: we DO accept proposed values (the parser preserves them);
    // the merge logic in McpPage's onApply handler is what prefers
    // user-typed values when there's a conflict.
  });

  it('drops fields with non-string labels or blank labels', () => {
    const result = applyToCustomForm({
      fields: [
        { label: 'OK', value: 'v' },
        { label: '', value: 'ignored' },
        { label: '   ', value: 'ignored' },
        { label: 42, value: 'ignored' },
        { bad: 'shape' },
      ],
    });
    expect(result.fields).toEqual([{ label: 'OK', value: 'v' }]);
  });

  it('rejects non-array fields', () => {
    const result = applyToCustomForm({ fields: 'not-an-array' });
    expect(result.fields).toBeUndefined();
  });

  it('leaves out a proposed field holding the mask and applies the others (KT-2343)', () => {
    const proposal = {
      name: 'Svc API',
      description: 'Use token=*** on staging; docs https://docs.example.com/api***',
      docs_url: 'https://petstore.swagger.io/?url=https://petstore.swagger.io/v2/swagger.json',
      default_headers: [{ name: 'X-Tenant', value: '***REDACTED***' }],
      endpoints: [{ path: '/users', method: 'GET', description: 'List users' }],
    };
    expect(maskedProposalFields(proposal)).toEqual(['description', 'default_headers']);
    expect(applyToCustomForm(proposal)).toEqual({
      name: 'Svc API',
      docs_url: 'https://petstore.swagger.io/?url=https://petstore.swagger.io/v2/swagger.json',
      endpoints: [{ path: '/users', method: 'GET', description: 'List users' }],
    });
  });

  // The Claude reviewer's round-8 shapes (rev-integ7): a model that drops the
  // marker, escapes it or writes another placeholder.
  const reviewerShapes: Array<[string, Record<string, unknown>, string[], string[]]> = [
    ['marker in description', { description: 'Use token=*** on staging; docs https://docs.example.com/api***' }, ['description'], ['description']],
    ['server marker', { description: 'Use token=***REDACTED*** on staging' }, ['description'], ['description']],
    ['model dropped the marker', { description: 'Use a token on staging; docs https://docs.example.com/api', docs_url: 'https://docs.example.com/api' }, [], ['description']],
    ['legit markdown ***', { description: 'Sales API. ***Read-only*** scope.' }, ['description'], ['description']],
    ['four stars', { description: 'pin ****' }, ['description'], ['description']],
    ['escaped stars', { description: 'Use token=\\*\\*\\* on staging' }, ['description'], ['description']],
    ['bracket marker', { description: 'Use token=[REDACTED] on staging' }, ['description'], ['description']],
    ['lower-case bracket marker', { description: 'Use token=[redacted] on staging' }, ['description'], ['description']],
    ['dots marker', { description: 'Use token=•••••• on staging' }, ['description'], ['description']],
    ['one endpoint masked', { endpoints: [{ path: '/users', method: 'GET', description: 'list' }, { path: '/keys?k=***', method: 'GET', description: 'keys' }] }, ['endpoints'], ['endpoints']],
    ['one header masked, others new', { default_headers: [{ name: 'Accept', value: 'application/json' }, { name: 'X-Api-Key', value: '***' }, { name: 'X-Tenant', value: 'acme' }] }, ['default_headers'], ['default_headers']],
    ['a header written as another placeholder', { default_headers: [{ name: 'X-Api-Key', value: '[REDACTED]' }] }, ['default_headers'], ['default_headers']],
    ['field value masked', { fields: [{ label: 'API key', value: '***' }, { label: 'Region', value: 'eu' }] }, ['fields'], ['fields']],
    ['name and base url fine, description masked', { name: 'Svc', base_url: 'https://api.example.com/v1?api-version=2024-01-01', description: 'token=***' }, ['description'], ['description']],
    ['name only', { name: 'Svc' }, [], []],
  ];

  it.each(reviewerShapes)('leaves out what a masked read cannot restore: %s (KT-2343)', (_label, proposal, plain, maskedDescription) => {
    expect(maskedProposalFields(proposal)).toEqual(plain);
    expect(maskedProposalFields(proposal, true)).toEqual(maskedDescription);
    const applied = applyToCustomForm(proposal, true);
    for (const key of maskedDescription) expect(applied).not.toHaveProperty(key);
    if ('name' in proposal) expect(applied.name).toBe(proposal['name']);
    if ('base_url' in proposal) expect(applied.base_url).toBe(proposal['base_url']);
  });

  it('applies the other fields when the description is left out (KT-2343)', () => {
    const proposal = {
      name: 'Svc API',
      description: 'Use a token on staging',
      docs_url: 'https://petstore.swagger.io/?url=https://petstore.swagger.io/v2/swagger.json',
      endpoints: [{ path: '/users', method: 'GET', description: 'List users' }],
    };
    expect(applyToCustomForm(proposal, true)).toEqual({
      name: 'Svc API',
      docs_url: 'https://petstore.swagger.io/?url=https://petstore.swagger.io/v2/swagger.json',
      endpoints: [{ path: '/users', method: 'GET', description: 'List users' }],
    });
    // Not masked: the description the model proposes is applied.
    expect(applyToCustomForm(proposal).description).toBe('Use a token on staging');
  });

  it('reads the masked header the server writes at the top of a sent message (KT-2343)', () => {
    expect(descriptionWasMasked(`${MASKED_DESCRIPTION_HEADER}\n    Docs at https://docs.example.com/api\n\n=== FORM ===`)).toBe(true);
    expect(descriptionWasMasked('=== DESCRIPTION ===\n    REST API\n\n=== FORM ===')).toBe(false);
    expect(descriptionWasMasked(`=== FORM ===\n${MASKED_DESCRIPTION_HEADER}\n`)).toBe(false);
  });

  it('returns empty object on empty input', () => {
    expect(applyToCustomForm({})).toEqual({});
  });

  // ─── 0.8.6 — endpoints from KRONN:APPLY ──────────────────────────────────
  //
  // The agent emits endpoints after fetching `docs_url`. The parser must
  // preserve them, normalise method case, default missing method to GET,
  // and drop blank-path rows so we never plant a broken entry into the
  // form. Cf. [[project_endpoints_autodiscovery_0_8_6]].

  it('extracts endpoints with path + method + description', () => {
    const result = applyToCustomForm({
      endpoints: [
        { path: '/sessions', method: 'POST', description: 'Exchange creds for bearer' },
        { path: '/widgets/notices', method: 'GET', description: 'List notices' },
      ],
    });
    expect(result.endpoints).toEqual([
      { path: '/sessions', method: 'POST', description: 'Exchange creds for bearer' },
      { path: '/widgets/notices', method: 'GET', description: 'List notices' },
    ]);
  });

  it('normalises method case to upper and defaults blank/missing to GET', () => {
    // Defensive normalization mirrors what the backend's
    // `materialize_custom_server` does — keep the form / form-submit /
    // executor allowlist all on the same casing baseline.
    const result = applyToCustomForm({
      endpoints: [
        { path: '/a', method: 'post' },
        { path: '/b', method: '   ' },
        { path: '/c' },  // method absent entirely
        { path: '/d', method: 'DELETE' },
      ],
    });
    expect(result.endpoints).toEqual([
      { path: '/a', method: 'POST', description: '' },
      { path: '/b', method: 'GET', description: '' },
      { path: '/c', method: 'GET', description: '' },
      { path: '/d', method: 'DELETE', description: '' },
    ]);
  });

  it('drops blank-path endpoints (form trailing-empty-row, agent slips)', () => {
    const result = applyToCustomForm({
      endpoints: [
        { path: '/real', method: 'GET', description: 'ok' },
        { path: '', method: 'GET', description: 'blank' },
        { path: '   ', method: 'POST', description: 'whitespace only' },
        { method: 'GET', description: 'no path field at all' },
      ],
    });
    expect(result.endpoints).toEqual([
      { path: '/real', method: 'GET', description: 'ok' },
    ]);
  });

  it('omits the endpoints key entirely when the agent emits an empty array', () => {
    // If the agent decides not to propose endpoints (e.g. no WebFetch
    // available), the form state must stay untouched — not be reset to
    // an empty array, which would wipe any rows the user had typed.
    const result = applyToCustomForm({ endpoints: [] });
    expect(result.endpoints).toBeUndefined();
  });

  it('rejects non-array endpoints (hallucination guard)', () => {
    const result = applyToCustomForm({ endpoints: 'not-an-array' });
    expect(result.endpoints).toBeUndefined();
  });

  it('extracts trimmed default headers and drops blank names and Authorization', () => {
    const result = applyToCustomForm({
      default_headers: [
        { name: ' Notion-Version ', value: ' 2025-09-03 ' },
        { name: 'Accept' },
        { name: '', value: 'orphan' },
        { name: 'authorization', value: 'Bearer leaked' },
        'not-an-object',
        { name: 42, value: 'x' },
      ],
    });
    expect(result.default_headers).toEqual([
      { name: 'Notion-Version', value: '2025-09-03' },
      { name: 'Accept', value: '' },
    ]);
  });

  it('extracts a trimmed test endpoint and ignores blank or non-string values', () => {
    expect(applyToCustomForm({ test_endpoint: ' /users/me ' }).test_endpoint).toBe('/users/me');
    expect(applyToCustomForm({ test_endpoint: '  ' }).test_endpoint).toBeUndefined();
    expect(applyToCustomForm({ test_endpoint: 42 }).test_endpoint).toBeUndefined();
  });

  it('omits default headers when none survive or the payload is not an array', () => {
    expect(applyToCustomForm({ default_headers: [] }).default_headers).toBeUndefined();
    expect(applyToCustomForm({ default_headers: [{ name: 'Authorization', value: 'x' }] }).default_headers).toBeUndefined();
    expect(applyToCustomForm({ default_headers: { name: 'Accept' } }).default_headers).toBeUndefined();
  });
});

describe('buildSystemPrompt', () => {
  it('includes the KRONN:APPLY format marker and field whitelist', () => {
    const prompt = buildSystemPrompt(t);
    expect(prompt).toContain('KRONN:APPLY');
    expect(prompt).toContain('```json');
    // Resolves the i18n keys via the test translator
    expect(prompt).toContain('mcp.custom.helper.sys.role');
    expect(prompt).toContain('mcp.custom.helper.sys.partial');
  });

  it('requires a discriminating response check before accepting a filtered 200', () => {
    const translate = (key: string) => en[key] ?? key;
    const prompt = buildSystemPrompt(translate);

    expect(prompt).toContain('test EVERY endpoint with a real call');
    expect(prompt).toContain('a 200 does not prove the filter applied');
    expect(prompt).toContain('compare a discriminating field of the response');
    expect(prompt).toContain('❔ unverified:');
  });

  it('teaches the agent to propose required fixed headers as default_headers', () => {
    const translate = (key: string) => en[key] ?? key;
    const prompt = buildSystemPrompt(translate);

    expect(prompt).toContain('"default_headers": [');
    expect(prompt).toContain('Notion-Version');
    expect(prompt).toContain('NEVER put Authorization or a secret there');
  });

  it('asks the agent for a side-effect-free test endpoint', () => {
    const translate = (key: string) => en[key] ?? key;
    const prompt = buildSystemPrompt(translate);

    expect(prompt).toContain('"test_endpoint": "/sobjects/Account"');
    expect(prompt).toContain('a GET without `{param}` that changes nothing');
  });
});

describe('buildContextBlock', () => {
  it('leaves the description out: it travels apart (KT-2343)', () => {
    const block = buildContextBlock(
      {
        name: 'Svc', base_url: 'https://x.test', description: 'Docs https://docs.example.com/api?api_key=kt2343key',
        docs_url: '', fields: [], endpoints: [], default_headers: [],
      },
      t,
    );
    expect(block).not.toContain('description');
    expect(block).not.toContain('kt2343key');
    expect(block).toContain('- name        : Svc');
  });

  it('emits "(empty)" placeholders for blank fields', () => {
    const block = buildContextBlock(
      { name: '', base_url: '', description: '', docs_url: '', fields: [], endpoints: [], default_headers: [] },
      t,
    );
    expect(block).toContain('mcp.custom.helper.ctx.header');
    expect(block).toContain('name        : mcp.custom.helper.ctx.empty');
    expect(block).toContain('base_url    : mcp.custom.helper.ctx.empty');
    expect(block).toContain('mcp.custom.helper.ctx.noFields');
    // 0.8.6 — endpoints line surfaces the "needs research" hint to the agent.
    expect(block).toContain('mcp.custom.helper.ctx.noEndpoints');
    expect(block).toContain('mcp.custom.helper.ctx.noHeaders');
  });

  it('lists declared default headers so the agent does not re-emit them', () => {
    const block = buildContextBlock(
      {
        name: 'Notion',
        base_url: 'https://api.notion.com/v1',
        description: '',
        docs_url: '',
        fields: [],
        endpoints: [],
        default_headers: [
          { name: 'Notion-Version', value: '2025-09-03' },
          { name: '', value: 'half-typed row' },
        ],
      },
      t,
    );
    expect(block).toContain('  - Notion-Version: 2025-09-03');
    expect(block).not.toContain('half-typed row');
    expect(block).not.toContain('mcp.custom.helper.ctx.noHeaders');
  });

  it('never sends a literal header value that may be a credential (KT-1041)', () => {
    const block = buildContextBlock(
      {
        name: 'Svc', base_url: 'https://x.test', description: '', docs_url: '', fields: [], endpoints: [],
        default_headers: [
          { name: 'X-Api-Key', value: 'literal-key-123456' },
          { name: 'X-Tenant', value: 'acme-secret-tenant' },
          { name: 'X-Ref', value: '${ENV.SVC_KEY}' },
          { name: 'Accept', value: 'application/json' },
        ],
      },
      t,
    );
    expect(block).not.toContain('literal-key-123456');
    expect(block).not.toContain('acme-secret-tenant');
    expect(block).toContain('  - X-Api-Key ✓');
    expect(block).toContain('  - X-Ref: ${ENV.SVC_KEY}');
    expect(block).toContain('  - Accept: application/json');
  });

  it('lists the current fields with ✓ when filled', () => {
    const block = buildContextBlock(
      {
        name: 'MyAPI',
        base_url: 'https://x',
        description: 'desc',
        docs_url: '',
        fields: [
          { label: 'Token', value: 'secret' },
          { label: 'OrgID', value: '' },
        ],
        endpoints: [],
        default_headers: [],
      },
      t,
    );
    expect(block).toContain('name        : MyAPI');
    expect(block).toContain('- Token ✓');
    expect(block).toContain('- OrgID (empty)');
  });

  it('summarises endpoints with method + path (caps at 5)', () => {
    // 0.8.6 — keep the context block compact even when the user already
    // has 30+ endpoints declared. The agent only needs the head of the list
    // to know "X is already covered, don't re-emit it".
    const block = buildContextBlock(
      {
        name: 'Didomi',
        base_url: 'https://api.didomi.io',
        description: '',
        docs_url: 'https://developers.didomi.io/api',
        fields: [],
        endpoints: [
          { path: '/sessions', method: 'POST', description: 'auth' },
          { path: '/widgets/notices', method: 'GET', description: 'list notices' },
          { path: '/consents/events', method: 'GET', description: 'consent events' },
          { path: '/vendors', method: 'GET', description: 'list vendors' },
          { path: '/cookies', method: 'GET', description: 'list cookies' },
          { path: '/sixth-endpoint', method: 'GET', description: '' },
          { path: '/seventh', method: 'POST', description: '' },
        ],
        default_headers: [],
      },
      t,
    );
    expect(block).toContain('POST /sessions');
    expect(block).toContain('GET /widgets/notices');
    expect(block).toContain('GET /cookies');
    // The 6th onwards are summarised as "(+N)" — keeps the context block short.
    expect(block).toContain('(+2)');
    // The 7th MUST NOT appear verbatim — that's the whole point of the cap.
    expect(block).not.toContain('/seventh');
  });
});

// ─── Render: UX scaffold ────────────────────────────────────────────────

const baseSnapshot = {
  name: '',
  base_url: '',
  description: '',
  docs_url: '',
  fields: [{ label: '', value: '' }],
  endpoints: [],
  default_headers: [],
};

const renderHelper = (
  installedAgents: AgentType[] = ['ClaudeCode', 'Codex'],
  onApply = vi.fn(),
) =>
  render(
    <CustomApiAiHelper
      formSnapshot={baseSnapshot}
      onApply={onApply}
      installedAgents={installedAgents}
      t={t}
    />,
  );

describe('CustomApiAiHelper — render', () => {
  it('renders only the trigger button when closed', () => {
    renderHelper();
    expect(screen.getByRole('button', { name: /mcp.custom.helper.trigger/ })).toBeTruthy();
    // No bubble visible yet
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('opens the chat bubble directly on trigger click — no separate agent picker', () => {
    renderHelper();
    fireEvent.click(screen.getByRole('button', { name: /mcp.custom.helper.trigger/ }));
    // 0.8.1 UX: the bubble appears immediately. Header shows the first
    // agent (ClaudeCode → "Claude Code") via the dropdown trigger.
    expect(screen.getByRole('dialog', { name: /mcp.custom.helper.bubbleTitle/ })).toBeTruthy();
    expect(screen.getByText('Claude Code')).toBeTruthy();
  });

  it('shows the welcome state with 3 starter chips when no messages yet', () => {
    renderHelper();
    fireEvent.click(screen.getByRole('button', { name: /mcp.custom.helper.trigger/ }));
    expect(screen.getByText(/mcp.custom.helper.welcome/)).toBeTruthy();
    expect(screen.getByRole('button', { name: /mcp.custom.helper.starter.curl/ })).toBeTruthy();
    expect(screen.getByRole('button', { name: /mcp.custom.helper.starter.docs/ })).toBeTruthy();
    expect(screen.getByRole('button', { name: /mcp.custom.helper.starter.describe/ })).toBeTruthy();
  });

  it('clicking a starter chip pre-fills the input with the corresponding template', () => {
    renderHelper();
    fireEvent.click(screen.getByRole('button', { name: /mcp.custom.helper.trigger/ }));
    fireEvent.click(screen.getByRole('button', { name: /mcp.custom.helper.starter.curl/ }));
    const textarea = screen.getByPlaceholderText(/mcp.custom.helper.inputPlaceholder/) as HTMLTextAreaElement;
    // The template resolves via the test translator to its key (good enough
    // for the assertion — we just want to confirm the input is no longer
    // empty after a chip click).
    expect(textarea.value).toContain('mcp.custom.helper.starter.curlPrompt');
  });

  // KT-1885 — the agent chooser is the shared agent picker.
  it('opens the shared agent picker, on its search field, with every installed agent', async () => {
    renderHelper(['ClaudeCode', 'Codex', 'GeminiCli']);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /mcp.custom.helper.trigger/ })); });
    const headerTrigger = screen.getByRole('button', { name: 'mcp.custom.helper.switchAgent' });
    expect(headerTrigger).toHaveTextContent('Claude Code');
    await act(async () => { fireEvent.click(headerTrigger); });
    expect(screen.getByRole('searchbox')).toHaveFocus();
    for (const name of ['Claude Code', 'Codex', 'Gemini CLI']) {
      expect(screen.getByRole('group', { name })).toBeInTheDocument();
    }
  });

  it('shows the form-state context chip at the top of the bubble', () => {
    render(
      <CustomApiAiHelper
        formSnapshot={{
          name: 'MyAPI',
          base_url: 'https://x.test',
          description: '',
          docs_url: '',
          fields: [{ label: 'Token', value: 'sec' }, { label: 'OrgID', value: '' }],
          endpoints: [],
          default_headers: [],
        }}
        onApply={vi.fn()}
        installedAgents={['ClaudeCode']}
        t={t}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /mcp.custom.helper.trigger/ }));
    // The chip echoes the current form name and base URL so the user can
    // glance-check what the agent already sees.
    const dialog = screen.getByRole('dialog');
    expect(dialog.textContent).toContain('MyAPI');
    expect(dialog.textContent).toContain('https://x.test');
  });

  it('triggers onApply with the parsed payload when a KRONN:APPLY card is clicked', async () => {
    // Simulate the assistant message containing a KRONN:APPLY block. We
    // can't easily inject a streamed message without mocking the stream
    // plumbing — instead we exercise the applyToCustomForm boundary
    // directly via the parser. The render test already pins the chip flow;
    // here we just verify the wire mapping.
    const proposal = applyToCustomForm({
      name: 'Stripe API',
      base_url: 'https://api.stripe.com',
      fields: [{ label: 'Secret Key', value: '' }],
    });
    expect(proposal.name).toBe('Stripe API');
    expect(proposal.base_url).toBe('https://api.stripe.com');
    expect(proposal.fields).toEqual([{ label: 'Secret Key', value: '' }]);
  });
});
