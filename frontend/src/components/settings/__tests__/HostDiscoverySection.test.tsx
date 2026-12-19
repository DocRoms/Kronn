// Unit tests for HostDiscoverySection — Phase 1 of inbound/outbound MCP feature.
// Covers: empty state, grouping by scope, ownership badge rendering, error path.

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { DiscoveredHostMcp } from '../../../types/generated';
import { dictionaries } from '../../../lib/i18n/testing';
import { pluralForm } from '../../../lib/i18n/plural';

const { hostDiscoveryMock, adoptHostMock } = vi.hoisted(() => ({
  hostDiscoveryMock: vi.fn(),
  adoptHostMock: vi.fn(),
}));
vi.mock('../../../lib/api', () => buildApiMock({
  mcps: {
    hostDiscovery: hostDiscoveryMock as never,
    adoptHost: adoptHostMock as never,
  },
}));

import { HostDiscoverySection } from '../HostDiscoverySection';

const t = (key: string, ...args: (string | number)[]) =>
  args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), dictionaries.fr[key] ?? key);
const tp = (key: string, count: number, ...args: (string | number)[]) =>
  t(`${key}.${pluralForm('fr', count)}`, count, ...args);

vi.mock('../../../lib/I18nContext', () => ({ useT: () => ({ t, tp }) }));

function mkEntry(over: Partial<DiscoveredHostMcp> & { name: string; scope: DiscoveredHostMcp['scope'] }): DiscoveredHostMcp {
  return {
    source_file: over.source_file ?? '/tmp/fake',
    scope: over.scope,
    name: over.name,
    transport: over.transport ?? { Stdio: { command: 'npx', args: ['-y', 'pkg'] } },
    env_keys: over.env_keys ?? [],
    managed_by_kronn: over.managed_by_kronn ?? { type: 'NotManaged' },
  };
}

describe('HostDiscoverySection', () => {
  beforeEach(() => {
    hostDiscoveryMock.mockReset();
    adoptHostMock.mockReset();
  });

  it('renders empty state when no MCPs are discovered', async () => {
    hostDiscoveryMock.mockResolvedValue([]);
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => {
      expect(screen.getByText(/Aucun serveur MCP détecté/)).toBeInTheDocument();
    });
  });

  it('renders entries grouped by scope with correct counts', async () => {
    hostDiscoveryMock.mockResolvedValue([
      mkEntry({ name: 'linear', scope: { kind: 'ClaudeUser' } }),
      mkEntry({ name: 'github', scope: { kind: 'ClaudeUser' } }),
      mkEntry({ name: 'fs', scope: { kind: 'Codex' } }),
    ]);
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => {
      expect(screen.getByText('linear')).toBeInTheDocument();
      expect(screen.getByText('github')).toBeInTheDocument();
      expect(screen.getByText('fs')).toBeInTheDocument();
    });
    // Two scope groups
    expect(screen.getByText(/Claude Code.*global/)).toBeInTheDocument();
    expect(screen.getByText(/Codex.*config\.toml/)).toBeInTheDocument();
    // Total summary shows 3 detected
    expect(screen.getByText(/3 serveurs MCP détectés/)).toBeInTheDocument();
  });

  it('shows the "managed by Kronn" badge for managed entries', async () => {
    hostDiscoveryMock.mockResolvedValue([
      mkEntry({
        name: 'linear',
        scope: { kind: 'ClaudeUser' },
        managed_by_kronn: { type: 'ManagedByMarker', config_id: 'uuid-abc' },
      }),
      mkEntry({
        name: 'rogue',
        scope: { kind: 'ClaudeUser' },
        managed_by_kronn: { type: 'NotManaged' },
      }),
    ]);
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => {
      expect(screen.getByText('linear')).toBeInTheDocument();
    });
    expect(screen.getByText(/Géré par Kronn/)).toBeInTheDocument();
    expect(screen.getByText(/Externe/)).toBeInTheDocument();
    // Summary text is split across <strong> tags. Match the line with both counts.
    const summary = screen.getByText(/géré.*externe/).textContent ?? '';
    expect(summary).toContain('géré');
    expect(summary).toContain('externe');
  });

  it('renders error message when API fails', async () => {
    hostDiscoveryMock.mockRejectedValue(new Error('Backend unreachable'));
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => {
      expect(screen.getByText('Backend unreachable')).toBeInTheDocument();
    });
  });

  it('shows Importer button only for NotManaged entries', async () => {
    hostDiscoveryMock.mockResolvedValue([
      mkEntry({
        name: 'managed-one',
        scope: { kind: 'ClaudeUser' },
        managed_by_kronn: { type: 'ManagedByMarker', config_id: 'uuid' },
      }),
      mkEntry({
        name: 'rogue-one',
        scope: { kind: 'ClaudeUser' },
        managed_by_kronn: { type: 'NotManaged' },
      }),
    ]);
    const { container } = render(<HostDiscoverySection t={t} />);
    await waitFor(() => {
      expect(screen.getByText('rogue-one')).toBeInTheDocument();
    });
    const adoptButtons = container.querySelectorAll('button');
    const adoptVisible = Array.from(adoptButtons).filter(b => b.textContent?.includes('Importer'));
    // Exactly 1 Importer button (the rogue-one — not the managed entry)
    expect(adoptVisible).toHaveLength(1);
  });

  it('opens confirmation modal and warns the source file is not modified', async () => {
    const { fireEvent } = await import('@testing-library/react');
    hostDiscoveryMock.mockResolvedValue([
      mkEntry({
        name: 'rogue',
        scope: { kind: 'ClaudeUser' },
        source_file: '/home/me/.claude.json',
        managed_by_kronn: { type: 'NotManaged' },
      }),
    ]);
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => {
      expect(screen.getByText('rogue')).toBeInTheDocument();
    });
    fireEvent.click(screen.getByText(/Importer/));
    // Modal opens with explicit warning
    await waitFor(() => {
      expect(screen.getByText(/Importer « rogue » dans Kronn/)).toBeInTheDocument();
    });
    expect(screen.getByText(/Ce qui va se passer/)).toBeInTheDocument();
    expect(screen.getByText(/\/home\/me\/\.claude\.json.*pas modifié/)).toBeInTheDocument();
  });

  it('calls adoptHost API and refreshes on confirm', async () => {
    const { fireEvent } = await import('@testing-library/react');
    hostDiscoveryMock
      .mockResolvedValueOnce([
        mkEntry({ name: 'linear', scope: { kind: 'ClaudeUser' }, managed_by_kronn: { type: 'NotManaged' } }),
      ])
      .mockResolvedValueOnce([
        mkEntry({ name: 'linear', scope: { kind: 'ClaudeUser' }, managed_by_kronn: { type: 'ManagedByMarker', config_id: 'newly-adopted' } }),
      ]);
    adoptHostMock.mockResolvedValue({ id: 'newly-adopted' });

    render(<HostDiscoverySection t={t} />);
    await waitFor(() => expect(screen.getByText(/Importer/)).toBeInTheDocument());
    fireEvent.click(screen.getByText(/Importer/));
    await waitFor(() => expect(screen.getByText(/dans Kronn ?/)).toBeInTheDocument());

    // Click the modal's "Importer" button (now there are 2 — one in row, one in modal)
    const buttons = screen.getAllByRole('button').filter(b => b.textContent === 'Importer');
    fireEvent.click(buttons[buttons.length - 1]);

    await waitFor(() => expect(adoptHostMock).toHaveBeenCalledTimes(1));
    expect(adoptHostMock.mock.calls[0][0]).toMatchObject({
      name: 'linear',
      source_file: expect.any(String),
    });
    // After adopt, refresh shows the entry as managed (no more Importer button)
    await waitFor(() => {
      expect(screen.getByText(/Géré par Kronn/)).toBeInTheDocument();
    });
  });

  it('previews the exact scope (KT-2333): a project-local entry goes to its one project and into no CLI file', async () => {
    const { fireEvent } = await import('@testing-library/react');
    hostDiscoveryMock.mockResolvedValue([
      mkEntry({ name: 'gh-local', scope: { kind: 'ClaudeLocal', value: { project_path: '/repo-a' } } }),
    ]);
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => expect(screen.getByText('gh-local')).toBeInTheDocument());
    fireEvent.click(screen.getByText(/Importer/));
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent('Il n’est écrit dans aucun fichier de CLI locale : l’entrée d’origine reste dans son fichier');
    expect(dialog).toHaveTextContent('Dans Kronn uniquement');
    expect(screen.getByTestId('host-adopt-projects'))
      .toHaveTextContent('le seul projet Kronn situé à /repo-a, s’il y en a exactement un ; sinon aucun');
    expect(dialog).toHaveTextContent('Généralnon (les discussions sans projet ne l’ont pas)');
  });

  it('previews the exact scope (KT-2333): a user-level entry goes into no CLI file, no project nor Général', async () => {
    const { fireEvent } = await import('@testing-library/react');
    hostDiscoveryMock.mockResolvedValue([
      mkEntry({ name: 'gh-user', scope: { kind: 'ClaudeUser' } }),
    ]);
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => expect(screen.getByText('gh-user')).toBeInTheDocument());
    fireEvent.click(screen.getByText(/Importer/));
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent('Dans Kronn uniquement');
    expect(dialog).toHaveTextContent('Il n’est écrit dans aucun fichier de CLI locale');
    expect(screen.getByTestId('host-adopt-projects')).toHaveTextContent('aucun (à choisir après l’import)');
    expect(dialog).toHaveTextContent('Généralnon (les discussions sans projet ne l’ont pas)');
    fireEvent.click(screen.getByText(/Détails techniques/));
    expect(dialog).toHaveTextContent('host_sync: None');
  });

  it('says whether an adopted project-local entry found its project (KT-2333)', async () => {
    const { fireEvent } = await import('@testing-library/react');
    const local = mkEntry({ name: 'gh-local', scope: { kind: 'ClaudeLocal', value: { project_path: '/repo-a' } } });
    hostDiscoveryMock.mockResolvedValue([local]);
    adoptHostMock.mockResolvedValueOnce({ label: 'gh-local', project_names: [] });
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => expect(screen.getByText('gh-local')).toBeInTheDocument());
    fireEvent.click(screen.getByText(/Importer/));
    fireEvent.click(await screen.findByTestId('host-adopt-confirm'));
    expect(await screen.findByTestId('host-adopt-notice')).toHaveTextContent(
      '« gh-local » est importé sans projet : aucun projet Kronn unique ne se trouve à /repo-a.',
    );
    adoptHostMock.mockResolvedValueOnce({ label: 'gh-local', project_names: ['Website'] });
    fireEvent.click(screen.getByText(/Importer/));
    fireEvent.click(await screen.findByTestId('host-adopt-confirm'));
    await waitFor(() => expect(screen.getByTestId('host-adopt-notice'))
      .toHaveTextContent('« gh-local » est importé et lié au projet Website.'));
  });

  it('names the scope of the config an adopt merged into (KT-2333)', async () => {
    const { fireEvent } = await import('@testing-library/react');
    const local = mkEntry({ name: 'gh-local', scope: { kind: 'ClaudeLocal', value: { project_path: '/repo-a' } } });
    hostDiscoveryMock.mockResolvedValue([local]);
    adoptHostMock.mockResolvedValueOnce({
      id: 'c1', label: 'gh-local', merged_into_existing: 'c1', is_global: true,
      include_general: false, project_ids: [], project_names: [], host_sync: 'GlobalOnly',
    });
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => expect(screen.getByText('gh-local')).toBeInTheDocument());
    fireEvent.click(screen.getByText(/Importer/));
    fireEvent.click(await screen.findByTestId('host-adopt-confirm'));
    expect(await screen.findByTestId('host-adopt-notice')).toHaveTextContent(
      '« gh-local » était déjà dans Kronn avec la même commande et les mêmes identifiants : rien n’a été ajouté. '
        + 'Il est déjà actif dans tous les projets et les fichiers globaux de vos CLI locales.',
    );
  });

  it('groups ClaudeLocal entries by project_path', async () => {
    hostDiscoveryMock.mockResolvedValue([
      mkEntry({ name: 'linear-a', scope: { kind: 'ClaudeLocal', value: { project_path: '/repo-a' } } }),
      mkEntry({ name: 'linear-b', scope: { kind: 'ClaudeLocal', value: { project_path: '/repo-b' } } }),
    ]);
    render(<HostDiscoverySection t={t} />);
    await waitFor(() => {
      expect(screen.getByText('linear-a')).toBeInTheDocument();
      expect(screen.getByText('linear-b')).toBeInTheDocument();
    });
    expect(screen.getByText(/limité au projet : \/repo-a/)).toBeInTheDocument();
    expect(screen.getByText(/limité au projet : \/repo-b/)).toBeInTheDocument();
  });
});
