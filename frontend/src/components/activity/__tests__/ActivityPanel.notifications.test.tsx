// KT-1684 — the notifications and the category filters; KT-2247 — « Récemment », a section of the side panel.

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../../lib/I18nContext';
import { FILTER_STORAGE_KEY } from '../../../lib/activityFilters';
import {
  confirmOutage,
  getNotifications,
  noteBackendAnswered,
  recordServerError,
  resetNotifications,
  setNotices,
} from '../../../lib/notifications';
import type { ActivityOverview, ActivityRow } from '../../../types/generated';
import { ActivityPanel, type ActivityPanelProps } from '../ActivityPanel';

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});

const row = (overrides: Partial<ActivityRow> & Pick<ActivityRow, 'id' | 'type'>): ActivityRow => ({
  compartment: 'running', state: 'running', source: 'test', title: overrides.id,
  started_at: '2026-11-10T11:56:00Z', stalled: false, actions: [], ...overrides,
});

const ROWS: ActivityRow[] = [
  row({ id: 'turn-1', type: 'agent_turn', title: 'Fix the login' }),
  row({ id: 'turn-2', type: 'agent_turn', title: 'Write the docs' }),
  row({ id: 'run-1', type: 'workflow_run', title: 'Nightly review' }),
  row({ id: 'audit-1', type: 'audit', title: 'Audit Kronn' }),
];

const overview = (rows: ActivityRow[]): ActivityOverview => ({
  rows, stall_after_secs: 900, generated_at: '2026-11-10T12:00:00Z', unavailable_sources: [],
});

function renderPanel(props: Partial<ActivityPanelProps> = {}, rows: ActivityRow[] = ROWS) {
  render(
    <I18nProvider>
      <ActivityPanel overview={overview(rows)} onClose={vi.fn()} onOpenLink={vi.fn()} {...props} />
    </I18nProvider>,
  );
}

const fail = (path: string, status = 500, message = 'oops') => recordServerError({ status, method: 'GET', path, message });
const titles = () => screen.getAllByTestId('activity-row').map(el => within(el).getByText(/Fix|Write|Nightly|Audit/).textContent);

beforeEach(() => { localStorage.clear(); resetNotifications(); });
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe('« Récemment » in view', () => {
  let scrolled: ReturnType<typeof vi.fn>;
  beforeEach(() => {
    scrolled = vi.fn();
    Element.prototype.scrollIntoView = scrolled as unknown as Element['scrollIntoView'];
  });
  afterEach(() => { delete (Element.prototype as Partial<Element>).scrollIntoView; });
  const recentScrolled = () => scrolled.mock.contexts.some(node => (node as Element).getAttribute('data-section') === 'recent');

  it('stays at the top when nothing is unresolved', () => {
    renderPanel();
    expect(recentScrolled()).toBe(false);
  });

  it('scrolls to « Récemment » when an alert is unresolved: the outage, or a pending server error', () => {
    confirmOutage();
    renderPanel();
    expect(recentScrolled()).toBe(true);
    cleanup();
    resetNotifications();
    scrolled.mockClear();

    fail('/projects');
    renderPanel();
    expect(recentScrolled()).toBe(true);
  });

  it('stays at the top when only resolved entries are left, and scrolls when asked to', () => {
    confirmOutage();
    noteBackendAnswered();
    renderPanel();
    expect(recentScrolled()).toBe(false);
    cleanup();
    renderPanel({ showRecent: true });
    expect(recentScrolled()).toBe(true);
  });
});

describe('« Récemment »', () => {
  it('shows the outage as one red entry with a human duration and a Retry', () => {
    vi.useFakeTimers({ now: 100_000 });
    confirmOutage(100_000 - 42_000);
    renderPanel();
    const outage = screen.getByTestId('notif-outage');
    expect(outage).toHaveAttribute('role', 'alert');
    expect(within(outage).getByTestId('notif-outage-title')).toHaveTextContent('Service local injoignable depuis 42 s — reconnexion…');
    expect(within(outage).getByTestId('notif-outage-retry')).toBeInTheDocument();
  });

  it('counts the outage in All and Kronn, and shows no empty state while it is the only entry', () => {
    confirmOutage();
    renderPanel({}, []);
    expect(screen.getByTestId('notif-outage')).toBeInTheDocument();
    expect(screen.queryByTestId('activity-empty')).toBeNull();
    expect(screen.getByTestId('activity-chip-count-all')).toHaveTextContent('1');
    expect(screen.getByTestId('activity-chip-count-kronn')).toHaveTextContent('1');
    expect(screen.getByTestId('activity-chip-count-discussions')).toHaveTextContent('0');

    // The outage stays, and still no empty state, under a filter it is not part of.
    fireEvent.click(screen.getByTestId('activity-chip-discussions'));
    expect(screen.getByTestId('notif-outage')).toBeInTheDocument();
    expect(screen.queryByTestId('activity-empty')).toBeNull();
  });

  it('turns into "Rétabli après …" in the history when the backend answers again', () => {
    confirmOutage(10_000);
    renderPanel();
    expect(screen.getByTestId('notif-outage')).toBeInTheDocument();
    act(() => { noteBackendAnswered(82_000); });
    expect(screen.queryByTestId('notif-outage')).toBeNull();
    expect(screen.getByTestId('notif-history')).toHaveTextContent('Rétabli après 1 min 12');
  });

  it('groups other 5xx by status + method + route, with the count and the server message', () => {
    for (let i = 0; i < 3; i += 1) recordServerError({ status: 500, method: 'POST', path: '/projects/x', message: 'db locked' });
    renderPanel();
    const errors = screen.getAllByTestId('notif-error');
    expect(errors).toHaveLength(1);
    expect(errors[0]).toHaveTextContent('HTTP 500 · POST /api/projects/x · ×3');
    expect(errors[0]).toHaveTextContent('db locked');
  });

  it('acknowledges an error into the history, and "Tout effacer" empties the history', () => {
    fail('/projects');
    renderPanel();
    fireEvent.click(screen.getByTestId('notif-error-ack'));
    expect(screen.queryByTestId('notif-error')).toBeNull();
    expect(screen.getByTestId('notif-history')).toHaveTextContent('HTTP 500 · GET /api/projects');
    expect(getNotifications().errors).toEqual([]);

    fireEvent.click(screen.getByTestId('notif-clear'));
    expect(screen.queryByTestId('notif-history')).toBeNull();
    // Empty, the section is gone.
    expect(screen.queryByTestId('notifications-tab')).toBeNull();
  });

  it('copies the details: status, route, count and the redacted message', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    recordServerError({ status: 500, method: 'POST', path: '/things', message: `token sk-${'b'.repeat(30)}` });
    renderPanel();
    await act(async () => { fireEvent.click(screen.getByTestId('notif-error-copy')); });
    expect(writeText).toHaveBeenCalledTimes(1);
    const text = writeText.mock.calls[0][0] as string;
    expect(text).toContain('HTTP 500');
    expect(text).toContain('POST /api/things');
    expect(text).toContain('sk-***REDACTED***');
    expect(text).not.toContain('bbbbbbbbbb');
  });
});

describe('the category chips', () => {
  it('are drawn once and count what each category holds in every section, All being the total', () => {
    fail('/discussions/1/messages');
    fail('/workflows');
    fail('/projects');
    fail('/discussions/2/notes');
    renderPanel();
    expect(screen.getAllByTestId('activity-chip-all')).toHaveLength(1);
    // Four rows and four errors.
    expect(screen.getByTestId('activity-chip-count-all')).toHaveTextContent('8');
    expect(screen.getByTestId('activity-chip-count-discussions')).toHaveTextContent('4');
    expect(screen.getByTestId('activity-chip-count-automations')).toHaveTextContent('2');
    expect(screen.getByTestId('activity-chip-count-kronn')).toHaveTextContent('2');
  });

  it('group « En cours » into three titled groups under "Tout", and a single category into a flat list', () => {
    renderPanel();
    const groups = Array.from(document.querySelectorAll('.activity-category'));
    expect(groups.map(group => group.getAttribute('data-category'))).toEqual(['discussions', 'automations', 'kronn']);
    expect(screen.getByRole('heading', { name: /Discussions/ })).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: /Automatisations/ })).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: /Kronn/ })).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('activity-chip-discussions'));
    expect(screen.getByTestId('activity-chip-discussions')).toHaveAttribute('aria-pressed', 'true');
    expect(titles()).toEqual(['Fix the login', 'Write the docs']);
    expect(document.querySelector('.activity-category')).toBeNull();
  });

  it('filter « Récemment » the same way', () => {
    fail('/discussions/1/messages');
    fail('/workflows');
    fail('/projects');
    renderPanel();
    expect(screen.getAllByTestId('notif-error')).toHaveLength(3);
    fireEvent.click(screen.getByTestId('activity-chip-automations'));
    const errors = screen.getAllByTestId('notif-error');
    expect(errors).toHaveLength(1);
    expect(errors[0]).toHaveAttribute('data-category', 'automations');
  });

  it('remember the last filter across openings', () => {
    renderPanel();
    fireEvent.click(screen.getByTestId('activity-chip-automations'));
    expect(localStorage.getItem(FILTER_STORAGE_KEY)).toBe('automations');

    cleanup();
    renderPanel();
    expect(screen.getByTestId('activity-chip-automations')).toHaveAttribute('aria-pressed', 'true');
    expect(titles()).toEqual(['Nightly review']);
  });

  it('keep the red alert whatever the filter, counted in All and Kronn, and say when a category is empty', () => {
    confirmOutage();
    fail('/discussions/1/messages');
    renderPanel({}, []);
    for (const chip of ['discussions', 'automations', 'kronn', 'all']) {
      fireEvent.click(screen.getByTestId(`activity-chip-${chip}`));
      expect(screen.getByTestId('notif-outage')).toBeInTheDocument();
    }
    // The outage (Kronn) and the discussions error.
    expect(screen.getByTestId('activity-chip-count-all')).toHaveTextContent('2');
    expect(screen.getByTestId('activity-chip-count-kronn')).toHaveTextContent('1');
    expect(screen.getByTestId('activity-chip-count-discussions')).toHaveTextContent('1');
    fireEvent.click(screen.getByTestId('activity-chip-automations'));
    expect(screen.queryByTestId('notif-error')).toBeNull();

    cleanup();
    resetNotifications();
    fail('/discussions/1/messages');
    renderPanel({}, []);
    fireEvent.click(screen.getByTestId('activity-chip-automations'));
    expect(screen.getByTestId('activity-empty')).toHaveTextContent('Rien dans cette catégorie.');
  });
});

describe('during an outage', () => {
  it('shows the last known state greyed, "as of hh:mm", and no live action', () => {
    confirmOutage();
    const withAction = [row({
      id: 'turn-1', type: 'agent_turn', title: 'Fix the login',
      actions: [{ id: 'stop_dispatch', kind: 'stop', args: { discussion_id: 'd', dispatch_id: 'j' } }],
    })];
    renderPanel({ asOf: Date.parse('2026-11-10T11:58:00Z') }, withAction);
    expect(screen.getByTestId('progress-tab')).toHaveAttribute('data-stale', 'true');
    expect(screen.getByTestId('activity-stale')).toHaveTextContent(/Dernier état connu, à \d{2}:\d{2}/);
    expect(screen.getByTestId('activity-action-stop_dispatch')).toBeDisabled();
    // It is the outage that explains a stale view, not the generic "may be out of date".
    cleanup();
    renderPanel({ failed: true });
    expect(screen.queryByTestId('progress-tab')?.getAttribute('data-stale')).toBeTruthy();
  });

  it('is not greyed once the backend is back', () => {
    renderPanel();
    expect(screen.getByTestId('progress-tab')).not.toHaveAttribute('data-stale');
    expect(screen.queryByTestId('activity-stale')).toBeNull();
  });
});

describe('the standing notices (KT-1686)', () => {
  const key = () => setNotices('key', [{ id: 'beside-data', kind: 'key_beside_data', link: '/config#settings-recovery', category: 'kronn' }]);
  const token = () => setNotices('token', [{ id: 'cfg-1', kind: 'token_refused', label: 'Cloudflare API', link: '/plugins/cfg-1', category: 'automations' }]);

  it('lists the key kept beside its data and a refused token, each with the link that fixes it', () => {
    key();
    token();
    const onClose = vi.fn();
    renderPanel({ onClose });
    const found = screen.getAllByTestId('notif-notice');
    // One list, in the order they came: both are unread.
    expect(found.map(el => el.getAttribute('data-kind'))).toEqual(['key_beside_data', 'token_refused']);
    const notices = found;
    // Plain words: no technical term in the notification itself.
    expect(notices[0]).toHaveTextContent('Protégez vos secrets');
    expect(notices[0].textContent).not.toMatch(/config\.toml|KRONN_ENCRYPTION_KEK/);
    expect(within(notices[0]).getByRole('link')).toHaveTextContent('Créer ma phrase de récupération');
    expect(within(notices[0]).getByRole('link')).toHaveAttribute('href', '/config#settings-recovery');
    expect(notices[1]).toHaveTextContent('Cloudflare API');
    expect(within(notices[1]).getByRole('link')).toHaveAttribute('href', '/plugins/cfg-1');
    expect(within(notices[1]).queryByTestId('notif-error-ack')).toBeNull();
    fireEvent.click(within(notices[1]).getByRole('link'));
    expect(onClose).toHaveBeenCalled();
  });

  it('words every kind, opens a release in a new tab, and puts away what may be put away', () => {
    const put = vi.fn();
    setNotices('key', [
      { id: 'locked', kind: 'key_locked', args: ['Anthropic'], link: '/config#settings-recovery', category: 'kronn' },
      { id: 'credentials', kind: 'credentials_unavailable', args: ['disk full'], category: 'kronn' },
      { id: 'set-aside', kind: 'config_set_aside', args: ['kept as config.toml.corrupt.1'], category: 'kronn', dismiss: put },
    ]);
    setNotices('update', [{ id: '0.15.4', kind: 'update_available', args: ['0.15.3', '0.15.4'], link: 'https://example.test/r', external: true, category: 'kronn', dismiss: put }]);
    renderPanel();
    const by = (kind: string) => screen.getAllByTestId('notif-notice').find(el => el.getAttribute('data-kind') === kind)!;
    expect(by('key_locked')).toHaveTextContent('Anthropic');
    expect(within(by('key_locked')).getByRole('link')).toHaveAttribute('href', '/config#settings-recovery');
    expect(within(by('key_locked')).queryByRole('button')).toBeNull();
    expect(by('credentials_unavailable')).toHaveTextContent('disk full');
    expect(within(by('credentials_unavailable')).queryByRole('link')).toBeNull();
    expect(by('update_available')).toHaveTextContent('0.15.4');
    const release = within(by('update_available')).getByRole('link');
    expect(release).toHaveAttribute('href', 'https://example.test/r');
    expect(release).toHaveAttribute('target', '_blank');
    expect(by('config_set_aside')).toHaveTextContent('config.toml.corrupt.1');
    fireEvent.click(within(by('config_set_aside')).getByRole('button'));
    fireEvent.click(within(by('update_available')).getByRole('button'));
    expect(put).toHaveBeenCalledTimes(2);
    expect(getNotifications().notices.map(n => n.kind)).toEqual(['key_locked', 'credentials_unavailable']);
  });

  it('offers "Plus tard" on the advice to protect the secrets, and announces only what stops work', () => {
    const later = vi.fn();
    setNotices('key', [
      { id: 'beside-data', kind: 'key_beside_data', link: '/config#settings-recovery', category: 'kronn', dismiss: later },
      { id: 'locked', kind: 'key_locked', link: '/config#settings-recovery', category: 'kronn' },
    ]);
    renderPanel();
    const [advice, locked] = screen.getAllByTestId('notif-notice');
    expect(advice).not.toHaveAttribute('role');
    expect(locked).toHaveAttribute('role', 'alert');
    const button = within(advice).getByTestId('notif-notice-dismiss-key:beside-data');
    expect(button).toHaveTextContent('Plus tard');
    expect(button.querySelector('svg')).toBeNull();
    fireEvent.click(button);
    expect(later).toHaveBeenCalledTimes(1);
    expect(getNotifications().notices.map(n => n.kind)).toEqual(['key_locked']);
  });

  it('keeps a pinned panel open when a notice link is followed', () => {
    token();
    const onClose = vi.fn();
    renderPanel({ onClose, pinned: true });
    fireEvent.click(within(screen.getByTestId('notif-notice')).getByRole('link'));
    expect(onClose).not.toHaveBeenCalled();
  });

  it('counts as read once shown', () => {
    key();
    expect(getNotifications().notices[0].seen).toBe(false);
    renderPanel();
    expect(getNotifications().notices[0].seen).toBe(true);
    expect(screen.getByTestId('notif-notice')).toBeInTheDocument();
  });
});
