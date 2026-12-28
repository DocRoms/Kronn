import { useState } from 'react';
import { describe, expect, it } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { AuditAgentPicker } from '../AuditAgentPicker';
import type { AuditAgentGroup } from '../../hooks/useAuditAgentChoices';
import type { AgentType } from '../../types/generated';

const choices = [{
  kind: 'cli', items: [{ key: 'claude', agent: 'ClaudeCode', label: 'Claude Code', kind: 'cli', usable: true, connection: null }],
}] as unknown as AuditAgentGroup[];

function Host({ initial }: { initial: AgentType | null }) {
  const [agent, setAgent] = useState(initial);
  return (
    <I18nProvider>
      <AuditAgentPicker choices={choices} line={agent && 'Claude Code'} selected={agent} selectedTier="reasoning"
        connectionId={null} tierModel={() => ''} onSelect={setAgent} />
    </I18nProvider>
  );
}

const fold = () => screen.getByTestId('audit-timeline-agent') as HTMLDetailsElement;

describe('AuditAgentPicker (KT-1497)', () => {
  it('stays open after the first choice, with the levels now available', () => {
    render(<Host initial={null} />);
    expect(fold().open).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: /Claude Code/ }));
    expect(fold().open).toBe(true);
    for (const level of fold().querySelectorAll('.audit-tl-tier')) expect(level).toBeEnabled();
  });

  it('is closed once an agent is known, and its line opens and closes it', () => {
    render(<Host initial="ClaudeCode" />);
    expect(fold().open).toBe(false);
    const line = fold().querySelector('summary') as HTMLElement;
    fireEvent.click(line);
    expect(fold().open).toBe(true);
    fireEvent.click(line);
    expect(fold().open).toBe(false);
  });
});
