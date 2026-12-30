import { fireEvent, within } from '@testing-library/react';

/** The audit panel's agent trigger, in the shared picker. */
export const auditAgentTrigger = (root: ParentNode = document) =>
  root.querySelector<HTMLButtonElement>('[data-testid="audit-timeline-agent"] .kr-agent-switch-btn')!;

/** Opens the picker and returns the rows of one agent (all of them without a name). */
export function openAuditAgentPicker(agent?: string): HTMLElement {
  fireEvent.click(auditAgentTrigger());
  const list = document.querySelector<HTMLElement>('.kr-agent-switch-popover')!;
  return agent ? within(list).getByRole('group', { name: agent }) : list;
}

/** Opens the picker and chooses one level of one agent. */
export function pickAuditTier(agent: string, tier: string) {
  fireEvent.click(openAuditAgentPicker(agent).querySelector<HTMLElement>(`[data-tier="${tier}"]`)!);
}
