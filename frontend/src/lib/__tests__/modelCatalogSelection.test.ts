import { describe, expect, it } from 'vitest';
import type { CatalogModelEntry, ModelCatalogView } from '../../types/generated';
import { catalogModelOptions, catalogModelProvenance, catalogTierEntry, hasDecisionModel, isChatCapable, modelCallVerdict, modelRuntimeTargetId, modelSweepCounts, resolveCatalogTier } from '../modelCatalogSelection';

function entry(id: string, patch: Partial<CatalogModelEntry> = {}): CatalogModelEntry {
  return {
    id, model_id: id, runtime_target_id: 'http:one', agent_type: 'Custom', display_name: id,
    provenance: 'live', availability: 'available', capabilities: ['chat'], reasoning_modes: [],
    tier_assignment: null, manual_origin: false, first_seen_at: '2026-09-09T00:00:00Z',
    last_checked_at: '2026-09-09T00:00:00Z', created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z',
    ...patch,
  };
}
function view(models: CatalogModelEntry[]): ModelCatalogView {
  return { runtime_target_id: 'http:one', agent_type: 'Custom', stale: false, live_refresh_ok: true, models };
}

describe('catalogue selection contract', () => {
  // KT-860 — the pickers read the preflight's own verdict instead of
  // re-deriving one from the row's availability.
  it('follows the backend launch verdict for the model it judged', () => {
    const claude = (patch: Partial<CatalogModelEntry>) => entry(patch.model_id ?? 'x', {
      runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode', ...patch,
    });
    const snapshot = { targets: [{
      runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode', stale: false, live_refresh_ok: true,
      models: [
        claude({ model_id: 'opus[1m]', availability: 'unavailable', unavailable_reason: 'disappeared' }),
        claude({ model_id: 'opus', display_name: 'Opus', tier_assignment: 'reasoning' }),
        claude({ model_id: 'fable[1m]', availability: 'unavailable', unavailable_reason: 'disappeared' }),
      ],
      tier_verdicts: [
        { tier: 'reasoning', requested_model: 'opus[1m]', effective_model: 'opus', launchable: true,
          reason: 'disappeared', detail: 'gone' },
        { tier: 'economy', requested_model: 'fable[1m]', launchable: false, reason: 'disappeared',
          detail: 'model `fable[1m]` disappeared and no available replacement exists' },
      ],
    } as ModelCatalogView] };
    const target = { agent: 'ClaudeCode' as const };
    const replaced = resolveCatalogTier(snapshot, { ...target, modelTiers: { reasoning: 'opus[1m]' } }, 'reasoning');
    expect(replaced.unavailable).toBe(false);
    expect(replaced.replacement).toBe('opus');
    expect(replaced.model).toBe('Opus');

    const refused = resolveCatalogTier(snapshot, { ...target, modelTiers: { economy: 'fable[1m]' } }, 'economy');
    expect(refused.unavailable).toBe(true);
    expect(refused.refusal).toContain('no available replacement');

    // Absent from a complete CLI listing: a warning, still launchable.
    const notListed = resolveCatalogTier({ targets: [{ ...snapshot.targets[0], tier_verdicts: [
      { tier: 'default', requested_model: 'opus', effective_model: 'opus', launchable: true,
        notice: 'model `opus` is not in the complete model list' },
    ] }] }, { ...target, modelTiers: { default: 'opus' } }, 'default');
    expect(notListed.unavailable).toBe(false);
    expect(notListed.notice).toContain('not in the complete model list');

    // A model the verdict did not judge keeps the row's own state.
    const other = resolveCatalogTier(snapshot, { ...target, modelTiers: { reasoning: 'opus' } }, 'reasoning');
    expect(other.unavailable).toBe(false);
    expect(other.replacement).toBeNull();
  });

  it('namespaces a connection independently of its agent family', () => {
    expect(modelRuntimeTargetId('Codex')).toBe('agent:codex');
    expect(modelRuntimeTargetId('OpenCode')).toBe('agent:opencode');
    expect(modelRuntimeTargetId('LiteLlm', 'one')).toBe('http:one');
    expect(modelRuntimeTargetId('Custom', 'one')).toBe('http:one');
  });

  it('keeps an explicit unavailable model instead of substituting an available assignment', () => {
    const configured = entry('configured', { availability: 'unavailable' });
    const target = view([entry('assigned', { tier_assignment: 'reasoning' }), configured]);
    expect(catalogTierEntry(target, 'reasoning', 'configured')).toBe(configured);
    expect(catalogTierEntry(target, 'reasoning', 'unknown')).toBeUndefined();
  });

  it('uses the default assignment only when the caller permits an HTTP fallback', () => {
    const standard = entry('standard', { tier_assignment: 'default' });
    const target = view([standard]);
    expect(catalogTierEntry(target, 'reasoning', '')).toBeUndefined();
    expect(catalogTierEntry(target, 'reasoning', '', true)).toBe(standard);
    expect(catalogTierEntry(target, 'reasoning', 'missing', true)).toBeUndefined();
  });

  it('does not resolve entries from another runtime even when model IDs match', () => {
    const target = view([entry('same', { runtime_target_id: 'http:two', tier_assignment: 'reasoning' })]);
    expect(catalogTierEntry(target, 'reasoning', 'same')).toBeUndefined();
    expect(catalogTierEntry(target, 'reasoning', '')).toBeUndefined();
    expect(catalogTierEntry(undefined, 'reasoning', '')).toBeUndefined();
  });

  it('downgrades live provenance for stale or failed snapshots without relabelling manual entries', () => {
    const live = entry('live');
    const target = view([live]);
    expect(catalogModelProvenance(live, target)).toBe('live');
    expect(catalogModelProvenance(live, { ...target, stale: true })).toBe('cached');
    expect(catalogModelProvenance(live, { ...target, live_refresh_ok: false })).toBe('cached');
    expect(catalogModelProvenance(live, undefined)).toBe('cached');
    expect(catalogModelProvenance(entry('manual', { provenance: 'manual' }), { ...target, stale: true })).toBe('manual');
    expect(catalogModelProvenance(entry('migrated', { provenance: 'migrated' }), target)).toBe('migrated');
  });

  it('keeps an absent configured identity as a disabled option without adopting a foreign row', () => {
    const target = view([entry('same', { runtime_target_id: 'http:two' })]);
    const options = catalogModelOptions(target, 'same', key => key, () => '');
    expect(options).toEqual([{
      value: 'same', label: 'same — modelCatalog.notInCatalog', keywords: 'same',
      description: 'modelCatalog.keepConfigured', disabled: true, notInCatalog: true,
    }]);
  });

  it.each([
    ['not_found', 'modelCatalog.reason.not_found'],
    ['access_denied', 'modelCatalog.reason.access_denied'],
  ] as const)('flags a listed model the proxy refuses to serve (%s) in the selector, with its reason and detail (KT-941)', (reason, key) => {
    const detail = 'Not found or access denied (HTTP 404): choose another model.';
    const target = view([
      entry('vertex_ai/claude-sonnet-5', { availability: 'unavailable', unavailable_reason: reason, unavailable_detail: detail }),
      entry('claude-sonnet-4-6'),
    ]);
    const options = catalogModelOptions(target, 'claude-sonnet-4-6', (k, ...args) => [k, ...args].join(' '), () => '');
    const flagged = options.find(option => option.value === 'vertex_ai/claude-sonnet-5')!;
    // Visible in the list, not selectable, and the reason is in the label.
    expect(flagged.label).toBe(`❌ vertex_ai/claude-sonnet-5 — modelCatalog.unavailable (${key})`);
    expect(flagged.disabled).toBe(true);
    expect(flagged.description).toContain(detail);
    // The model that answers stays an ordinary, selectable option.
    const healthy = options.find(option => option.value === 'claude-sonnet-4-6')!;
    expect(healthy.label).toBe('claude-sonnet-4-6');
    expect(healthy.disabled).toBe(false);
  });

  it('marks only a model a real call proved with a check, never one merely listed (KT-957)', () => {
    const target = view([
      entry('answered', { last_answered_at: '2026-10-02T07:10:00Z' }),
      entry('listed'),
    ]);
    const options = catalogModelOptions(target, '', (k, ...args) => [k, ...args].join(' '), () => '');
    const answered = options.find(option => option.value === 'answered')!;
    expect(answered.label).toBe('✅ answered');
    expect(answered.description).toContain('modelCatalog.answered 2026-10-02T07:10:00Z');
    expect(answered.disabled).toBe(false);
    expect(options.find(option => option.value === 'listed')!.label).toBe('listed');
  });

  it('reads a legacy LiteLLM or NVIDIA agent from its canonical connection (KT-957)', () => {
    expect(modelRuntimeTargetId('LiteLlm')).toBe('http:external-api-litellm');
    expect(modelRuntimeTargetId('Nvidia')).toBe('http:external-api-nvidia');
    expect(modelRuntimeTargetId('LiteLlm', 'named')).toBe('http:named');
    expect(modelRuntimeTargetId('Ollama')).toBe('agent:ollama');
  });

  it('tells what a call proved: this test first, then the saved catalogue (KT-957)', () => {
    const saved = [
      entry('refused', { availability: 'unavailable', unavailable_reason: 'not_found', unavailable_detail: 'HTTP 404' }),
      entry('answered', { last_answered_at: '2026-10-02T07:10:00Z' }),
      entry('gone', { availability: 'unavailable', unavailable_reason: 'disappeared' }),
      entry('listed'),
    ];
    // KT-2003 — with its reason (and code, when Kronn wrote it), so the detail is written in the UI's language.
    expect(modelCallVerdict('refused', undefined, saved)).toEqual({ state: 'refused', detail: 'HTTP 404', reason: 'not_found' });
    expect(modelCallVerdict('answered', undefined, saved)).toEqual({ state: 'answered' });
    // Unavailable for another reason, or only listed: no call proved anything.
    expect(modelCallVerdict('gone', undefined, saved)).toBeNull();
    expect(modelCallVerdict('listed', undefined, saved)).toBeNull();
    // A fresh test wins over what the catalogue remembers.
    const checks = [
      { tier: 'default' as const, model: 'refused', ok: true, status: 'ok' as const },
      { tier: 'economy' as const, model: 'answered', ok: false, status: 'access_denied' as const, hint: 'refused by tags' },
      { tier: 'reasoning' as const, model: 'listed', ok: false, status: 'timeout' as const },
    ];
    expect(modelCallVerdict('refused', checks, saved)).toEqual({ state: 'answered' });
    expect(modelCallVerdict('answered', checks, saved)).toEqual({ state: 'refused', detail: 'refused by tags' });
    // A timeout proves nothing about the model.
    expect(modelCallVerdict('listed', checks, saved)).toBeNull();
  });

  it('counts what a connection test learnt about the listed models (KT-957)', () => {
    expect(modelSweepCounts(undefined)).toEqual({ called: 0, answered: 0, refused: 0 });
    expect(modelSweepCounts([
      { ok: true, status: 'ok' },
      { ok: false, status: 'not_found' },
      { ok: false, status: 'access_denied' },
      // Neither answered nor refused: says nothing about the model.
      { ok: false, status: 'timeout' },
      { ok: false, status: 'http_error' },
    ])).toEqual({ called: 5, answered: 1, refused: 2 });
  });

  it('includes exact ID, alias, reasoning, freshness, unavailable reason, cost and privacy metadata', () => {
    const unavailable = entry('exact/id', {
      display_name: 'Technical name', display_alias: 'Alias', reasoning_modes: ['high'],
      availability: 'unavailable', unavailable_reason: 'disappeared', unavailable_detail: 'No longer listed',
      resolved_model: 'provider/canonical', description: 'Provider description',
      privacy_note: 'Operator note', cost_hint: 'paid',
    });
    const [option] = catalogModelOptions({
      ...view([unavailable]), stale: true,
      alerts: [{ model_id: 'exact/id', replacement: 'replacement/id', references: [] }],
    }, 'exact/id', (key, ...args) => [key, ...args].join(' '), () => 'Observed $0.01');
    expect(option.label).toBe('❌ Alias — modelCatalog.unavailable');
    expect(option.disabled).toBe(true);
    for (const text of ['exact/id', 'Provider description', 'modelCatalog.provenance.cached', unavailable.last_checked_at, 'high', 'No longer listed', 'modelCatalog.replacement replacement/id', 'Observed $0.01', 'Operator note']) {
      expect(option.description).toContain(text);
    }
    expect(option.keywords).toContain('Technical name');
    expect(option.keywords).toContain('provider/canonical');
    expect(option.keywords).toContain('replacement/id');
    expect(catalogModelOptions(undefined, '', key => key, () => '')).toEqual([]);
  });
});

// KT-1366 — a decision model (capabilities without `chat`) is never offered
// where a chat model is chosen; a saved one stays visible, disabled, with why.
describe('decision models in chat pickers', () => {
  const catalogue = view([
    entry('qwen3:8b'),
    entry('clef-flash:9b', { capabilities: ['decision', 'vision'] }),
    entry('legacy', { capabilities: [] }),
  ]);

  it('leaves decision models out of the chat options', () => {
    const values = catalogModelOptions(catalogue, '', key => key, () => '').map(option => option.value);
    expect(values).toEqual(['qwen3:8b', 'legacy']);
  });

  it('keeps a saved decision model visible but disabled, saying it cannot chat', () => {
    const options = catalogModelOptions(catalogue, 'clef-flash:9b', key => key, () => '');
    const saved = options.find(option => option.value === 'clef-flash:9b');
    expect(saved?.disabled).toBe(true);
    expect(saved?.label).toContain('modelCatalog.notChatModel');
    expect(saved?.label).not.toContain('modelCatalog.notInCatalog');
    expect(options.filter(option => option.value === 'clef-flash:9b')).toHaveLength(1);
  });

  it('lists only decision models for the Decision slot', () => {
    const values = catalogModelOptions(catalogue, '', key => key, () => '', 'decision').map(option => option.value);
    expect(values).toEqual(['clef-flash:9b']);
  });

  it('treats an entry without capability tags as a chat model', () => {
    expect(isChatCapable([])).toBe(true);
    expect(isChatCapable(undefined)).toBe(true);
    expect(isChatCapable(['video'])).toBe(false);
  });

  it('tells whether any local or HTTP catalogue holds a decision model', () => {
    expect(hasDecisionModel({ targets: [view([entry('qwen3:8b')])] })).toBe(false);
    expect(hasDecisionModel({ targets: [view([entry('qwen3:8b')]), view([entry('jev', { capabilities: ['decision'] })])] })).toBe(true);
    expect(hasDecisionModel(null)).toBe(false);
  });
});
