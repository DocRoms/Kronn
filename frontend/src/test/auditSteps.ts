import { expect } from 'vitest';
import { fireEvent, waitFor } from '@testing-library/react';

/** Opens the audit's steps, every group of them. */
export async function openAuditSteps(container: HTMLElement): Promise<void> {
  const toggle = await waitFor(() => {
    const found = container.querySelector<HTMLElement>('[data-testid="audit-timeline-steps-toggle"]');
    expect(found).not.toBeNull();
    return found as HTMLElement;
  });
  if (toggle.getAttribute('aria-expanded') === 'false') fireEvent.click(toggle);
  container.querySelectorAll<HTMLElement>('.audit-tl-group-head[aria-expanded="false"]').forEach(head => fireEvent.click(head));
}
