import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';
import { auditAgentTrigger, openAuditAgentPicker, pickAuditTier } from '../../test/auditAgentPicker';

vi.mock('../../lib/api', () => buildApiMock());

import { I18nProvider } from '../../lib/I18nContext';
import { AuditAgentPicker } from '../AuditAgentPicker';
import type { AgentType, ModelTier } from '../../types/generated';

const targets = [
  { agent: 'ClaudeCode' as const },
  { agent: 'Custom' as const, connectionId: 'c1', label: 'Gateway', modelTiers: { economy: 'g/small', default: 'g/mid', reasoning: 'g/big' } },
];

function show(p: { selected?: AgentType | null; tier?: ModelTier; connectionId?: string | null; model?: string | null; none?: boolean } = {}) {
  const onSelect = vi.fn();
  render(
    <I18nProvider>
      <AuditAgentPicker targets={p.none ? [] : targets} selected={p.selected === undefined ? 'ClaudeCode' : p.selected}
        selectedTier={p.tier ?? 'reasoning'} connectionId={p.connectionId ?? null} model={p.model ?? null} onSelect={onSelect} />
    </I18nProvider>,
  );
  return onSelect;
}

describe('AuditAgentPicker (KT-2753)', () => {
  it('chooses an agent and its level in one click, in the shared list', () => {
    const onSelect = show();
    pickAuditTier('Gateway', 'default');
    expect(onSelect).toHaveBeenCalledWith('Custom', 'default', 'c1', null);
  });

  it('takes an exact model typed in the search, for the agent chosen', async () => {
    const onSelect = show({ selected: 'Custom', connectionId: 'c1' });
    const list = openAuditAgentPicker();
    fireEvent.change(list.querySelector('input')!, { target: { value: 'g/exact' } });
    fireEvent.click(list.querySelector<HTMLElement>('[data-kind="free"]')!);
    expect(onSelect).toHaveBeenCalledWith('Custom', 'reasoning', 'c1', 'g/exact');
  });

  it('shows the exact model held, without the lower-level warning', () => {
    show({ model: 'claude-exact', tier: 'economy' });
    expect(auditAgentTrigger()).toHaveTextContent('claude-exact');
    expect(screen.queryByTestId('audit-timeline-agent-warning')).toBeNull();
  });

  it('asks for an agent while none is chosen, and says when none can audit', () => {
    show({ selected: null });
    expect(auditAgentTrigger()).toBeEnabled();
    expect(auditAgentTrigger()).not.toHaveTextContent('Claude Code');
    show({ none: true });
    expect(screen.getAllByTestId('audit-timeline-agent')).toHaveLength(1);
  });
});
