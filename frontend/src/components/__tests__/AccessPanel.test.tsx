// KT-2185 — one « Accès » view for a room and a workflow: an intro, the level
// the agents run at, then the projects opened to it.
import { afterEach, describe, it, expect, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

vi.mock('../../lib/api', () => buildApiMock());
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string) => key, tp: (key: string) => key }),
}));

import { AccessPanel } from '../AccessPanel';
import { discussions as discussionsApi, trust as trustApi } from '../../lib/api';

const view = (scope: 'room' | 'workflow', id: string) => ({
  setting: { scope, scope_id: id, grants: true },
  effective: { level: 'standard', source: 'instance', explicit: false },
  agents: [],
  instance_level_explicit: false,
  migration_rows: [],
});

afterEach(() => {
  cleanup();
  vi.mocked(trustApi.get).mockReset();
});

describe('AccessPanel', () => {
  it('shows a room its level first, then its projects', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(view('room', 'd-1') as never);
    vi.mocked(discussionsApi.scope).mockResolvedValue({
      discussion_id: 'd-1', primary_project_id: 'p-1', grants: [], revoked: [], requests: [], fingerprint: 'fp', requestable: [], code_access: [],
    });
    render(<AccessPanel subject={{ kind: 'room', discussionId: 'd-1', primaryProjectId: 'p-1' }} projects={[]} toast={vi.fn()} />);
    const panel = screen.getByTestId('access-panel');
    expect(panel.getAttribute('data-kind')).toBe('room');
    expect(within(panel).getByText('access.panel.introRoom')).toBeInTheDocument();
    expect(within(panel).getByRole('heading', { name: 'access.panel.level' })).toBeInTheDocument();
    const control = await within(panel).findByTestId('access-control-room');
    const projects = await within(panel).findByTestId('disc-scope-section');
    expect(control.compareDocumentPosition(projects) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(trustApi.get).toHaveBeenCalledWith('room', 'd-1');
    // KT-2451 — an agent line's « Accès › Niveau » link leads to this section.
    expect(panel.querySelector('#access-panel-level')?.contains(control)).toBe(true);
    // The journal of every access change sits under both sections.
    const journal = within(panel).getByTestId('access-panel-journal');
    expect(journal.getAttribute('href')).toContain('settings-trust');
    expect(projects.compareDocumentPosition(journal) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('shows a workflow its level first, then the scope its runs may open', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(view('workflow', 'wf-1') as never);
    render(<AccessPanel subject={{ kind: 'workflow', workflowId: 'wf-1', ownProjectId: null }} projects={[]} toast={vi.fn()} />);
    const panel = screen.getByTestId('access-panel');
    expect(panel.getAttribute('data-kind')).toBe('workflow');
    expect(within(panel).getByText('access.panel.introWorkflow')).toBeInTheDocument();
    const control = await within(panel).findByTestId('access-control-workflow');
    const projects = within(panel).getByTestId('workflow-scope-editor');
    expect(control.compareDocumentPosition(projects) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1');
  });

  it('scrolls to the journal when its Settings section is on the page, instead of loading Configuration', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(view('workflow', 'wf-1') as never);
    const section = document.createElement('div');
    section.id = 'settings-trust';
    section.scrollIntoView = vi.fn();
    document.body.appendChild(section);
    try {
      render(<AccessPanel subject={{ kind: 'workflow', workflowId: 'wf-1', ownProjectId: null }} projects={[]} toast={vi.fn()} />);
      await screen.findByTestId('access-control-workflow');
      fireEvent.click(screen.getByTestId('access-panel-journal'));
      expect(section.scrollIntoView).toHaveBeenCalledWith({ behavior: 'smooth', block: 'start' });
    } finally {
      section.remove();
    }
  });
});
