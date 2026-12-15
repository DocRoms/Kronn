import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { buildApiMock } from '../../../test/apiMock';
import type { QuickPrompt } from '../../../types/generated';

const { list, ollamaModels } = vi.hoisted(() => ({ list: vi.fn(), ollamaModels: vi.fn() }));
vi.mock('../../../lib/api', () => buildApiMock({
  modelCatalogApi: { list: list as never }, ollama: { models: ollamaModels as never },
}));
vi.mock('../../../lib/I18nContext', () => ({ useT: () => ({ t: (key: string) => key }) }));
import { QuickPromptForm } from '../QuickPromptForm';

function makePrompt(patch: Partial<QuickPrompt> = {}): QuickPrompt {
  return { id: 'catalog-qp', name: 'Review', icon: 'Q', prompt_template: 'Review the changes', variables: [],
    pinned: false, agent: 'Codex', tier: 'default', description: '', project_id: null,
    skill_ids: [], profile_ids: [], directive_ids: [],
    agent_settings: { model: 'configured-model', reasoning_effort: 'xhigh', max_tokens: 12345 },
    created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z', ...patch };
}
afterEach(cleanup);

describe('Quick Prompt header selection', () => {
  it('saves a legacy override intact without exposing extra pickers or requesting the catalogue', async () => {
    const save = vi.fn();
    const prompt = makePrompt();
    render(<QuickPromptForm editPrompt={prompt} projects={[]} onSave={save} onCancel={vi.fn()} />);
    expect(screen.queryByLabelText('disc.switchAgentAndTier')).toBeNull();
    expect(screen.queryByLabelText('wiz.model')).toBeNull();
    expect(screen.queryByLabelText('wiz.reasoningEffort')).toBeNull();
    expect(list).not.toHaveBeenCalled();
    expect(ollamaModels).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'qp.save' }));
    await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls[0][0].agent_settings).toEqual(prompt.agent_settings);
  });

  it('adds a distinct input after deleting an earlier variable', async () => {
    const save = vi.fn();
    render(<QuickPromptForm editPrompt={makePrompt({ prompt_template: '{{var2}}' })}
      projects={[]} onSave={save} onCancel={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'qp.addVariable' }));
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'qp.save' })); });
    expect(save.mock.calls[0][0].variables.map((item: { name: string }) => item.name).sort()).toEqual(['var1', 'var2']);
  });

  it('keeps unsaved text and uses the new header selection after a switch', async () => {
    const save = vi.fn();
    const form = (prompt: QuickPrompt, busy = false) => (
      <QuickPromptForm editPrompt={prompt} projects={[]} busy={busy} onSave={save} onCancel={vi.fn()} />
    );
    const view = render(form(makePrompt()));
    fireEvent.change(screen.getByDisplayValue('Review the changes'), { target: { value: 'Brouillon β' } });
    view.rerender(form(makePrompt(), true));
    expect(screen.getByRole('button', { name: 'qp.save' })).toBeDisabled();
    const next = makePrompt({ agent: 'Custom', connection_id: 'target-2', tier: 'economy',
      agent_settings: { model: null, reasoning_effort: null, max_tokens: 12345, connection_id: 'target-2' } });
    view.rerender(form(next));
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'qp.save' })); });
    expect(save).toHaveBeenCalledWith(expect.objectContaining({
      prompt_template: 'Brouillon β', agent: 'Custom', connection_id: 'target-2', tier: 'economy',
      agent_settings: next.agent_settings,
    }));
  });
});
