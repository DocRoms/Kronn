/**
 * KT-1496 — a route that returns a secret or destroys data asks for the strong
 * confirmation inline: the server answers 403 `strong_confirmation_required`,
 * the dialog explains why and takes the code, the code buys a single-use grant
 * bound to that call, and the same request is repeated with the grant.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

import { I18nProvider } from '../../lib/I18nContext';
import { ApiRequestError } from '../../lib/apiRequestError';
import { agents, mcps, projects, setup } from '../../lib/api';
import { currentStrongPrompt, isStrongDeclined } from '../../lib/strongConfirm';
import fr from '../../lib/i18n/locales/fr';
import { StrongConfirmDialog } from '../StrongConfirmDialog';

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

const REQUIRED = {
  success: false,
  data: null,
  error: 'this action needs the strong confirmation',
  error_code: 'strong_confirmation_required',
};

const fetchMock = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>();

const callsTo = (path: string) =>
  fetchMock.mock.calls.filter(([url]) => String(url).endsWith(path));

beforeEach(() => {
  fetchMock.mockReset();
  vi.stubGlobal('fetch', fetchMock);
  render(
    <I18nProvider>
      <StrongConfirmDialog />
    </I18nProvider>,
  );
});

afterEach(() => {
  // A prompt left open by a failed test must not leak into the next one.
  currentStrongPrompt()?.answer(null);
  cleanup();
  vi.unstubAllGlobals();
});

describe('the inline strong confirmation', () => {
  it('asks for the code, explains why, then repeats the call with a grant', async () => {
    fetchMock
      .mockResolvedValueOnce(json(REQUIRED, 403))
      .mockResolvedValueOnce(json({ success: true, data: { grant: 'kgr_one', expires_in_secs: 120 }, error: null }))
      .mockResolvedValueOnce(json({ success: true, data: null, error: null }));

    const done = setup.reset();

    await screen.findByTestId('strong-confirm-dialog');
    expect(screen.getByTestId('strong-confirm-action').textContent).toBe('Action : Réinitialiser Kronn');

    fireEvent.change(screen.getByTestId('strong-confirm-input'), { target: { value: ' 123456 ' } });
    fireEvent.click(screen.getByTestId('strong-confirm-submit'));
    await done;

    // The code bought a grant bound to this very call...
    const [mint] = callsTo('/api/trust/grants');
    expect(JSON.parse(String(mint[1]?.body))).toEqual({
      method: 'POST',
      path: '/api/setup/reset',
      code: '123456',
    });
    // ...and the repeated request carries the grant, never the code.
    const resets = callsTo('/api/setup/reset');
    expect(resets).toHaveLength(2);
    const headers = resets[1][1]?.headers as Record<string, string>;
    expect(headers['X-Kronn-Grant']).toBe('kgr_one');
    expect(headers['X-Kronn-Confirm']).toBeUndefined();
    expect(screen.queryByTestId('strong-confirm-dialog')).toBeNull();
  });

  it('keeps the dialog open with the reason when the code is refused', async () => {
    fetchMock
      .mockResolvedValueOnce(json(REQUIRED, 403))
      .mockResolvedValueOnce(json({ ...REQUIRED, error: 'the code is missing, wrong or already used' }, 403))
      .mockResolvedValueOnce(json({ success: true, data: { grant: 'kgr_two', expires_in_secs: 120 }, error: null }))
      .mockResolvedValueOnce(json({ success: true, data: null, error: null }));

    const done = setup.reset();

    fireEvent.change(await screen.findByTestId('strong-confirm-input'), { target: { value: '000000' } });
    fireEvent.click(screen.getByTestId('strong-confirm-submit'));
    // KT-2332: the refusal is worded in the interface's language, from its code.
    const refused = await screen.findByTestId('strong-confirm-refused');
    expect(refused.textContent).toBe(
      'Ce code est incorrect ou a déjà servi : saisissez le code que l\'application affiche maintenant, ou un code de secours.',
    );

    fireEvent.change(screen.getByTestId('strong-confirm-input'), { target: { value: '654321' } });
    fireEvent.click(screen.getByTestId('strong-confirm-submit'));
    await done;
    expect(callsTo('/api/setup/reset')).toHaveLength(2);
  });

  it('gives the refusal back to the caller when the owner declines', async () => {
    fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));

    const done = setup.reset();
    const outcome = done.then(() => null, (error: unknown) => error);

    fireEvent.click(await screen.findByTestId('strong-confirm-cancel'));
    const error = await outcome;
    expect(error).toBeInstanceOf(ApiRequestError);
    expect((error as ApiRequestError).code).toBe('strong_confirmation_required');
    // KT-2332: the caller can tell a closed dialog from a refusal, and say nothing.
    expect(isStrongDeclined(error)).toBe(true);
    expect(callsTo('/api/trust/grants')).toHaveLength(0);
    await waitFor(() => expect(screen.queryByTestId('strong-confirm-dialog')).toBeNull());
  });

  it('does not ask for a call the server accepts as it is', async () => {
    fetchMock.mockResolvedValueOnce(json({ success: true, data: null, error: null }));
    await setup.reset();
    expect(screen.queryByTestId('strong-confirm-dialog')).toBeNull();
    expect(callsTo('/api/setup/reset')).toHaveLength(1);
    expect(callsTo('/api/trust/grants')).toHaveLength(0);
  });
});

/** KT-2332 — the dialog names the action in words, whose it is when the screen
 *  already loaded the name, and why the code is asked: never a method, a route
 *  or an id. */
describe('what the strong confirmation names', () => {
  const ask = async (call: () => Promise<unknown>) => {
    const outcome = call().then(() => null, (error: unknown) => error);
    const dialog = await screen.findByTestId('strong-confirm-dialog');
    return { dialog, outcome };
  };
  const plain = (dialog: HTMLElement) => {
    expect(dialog.textContent).not.toMatch(/\/api\/|\b(GET|POST|PUT|PATCH|DELETE)\b/);
  };

  it('names a project the screen loaded, and the reason of a deletion', async () => {
    fetchMock
      .mockResolvedValueOnce(json({ success: true, data: [{ id: 'p-7f3a', name: 'site-vitrine' }], error: null }))
      .mockResolvedValueOnce(json(REQUIRED, 403));
    await projects.list();
    const { dialog, outcome } = await ask(() => projects.delete('p-7f3a', true));
    expect(screen.getByTestId('strong-confirm-action').textContent).toBe('Action : Supprimer le projet « site-vitrine »');
    expect(screen.getByTestId('strong-confirm-why').textContent).toBe(
      'Cette suppression est définitive : Kronn demande donc le code de votre authentificateur.',
    );
    expect(dialog.textContent).not.toContain('p-7f3a');
    plain(dialog);
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    await outcome;
  });

  it('says « ce projet » for a project it does not know, never its id', async () => {
    fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
    const { dialog, outcome } = await ask(() => projects.delete('p-unknown'));
    expect(screen.getByTestId('strong-confirm-action').textContent).toBe('Action : Supprimer ce projet');
    expect(dialog.textContent).not.toContain('p-unknown');
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    await outcome;
  });

  it('tells the validation widenings apart by what they open', async () => {
    fetchMock
      .mockResolvedValueOnce(json({ success: true, data: [{ id: 'p1', name: 'demo' }], error: null }))
      .mockResolvedValueOnce(json(REQUIRED, 403))
      .mockResolvedValueOnce(json(REQUIRED, 403));
    await projects.list();
    let asked = await ask(() => projects.setValidationsAccess('p1', 'docker'));
    expect(screen.getByTestId('strong-confirm-action').textContent).toBe(
      'Action : Autoriser Docker dans les validations, pour le projet « demo »',
    );
    expect(screen.getByTestId('strong-confirm-why').textContent).toContain('étend ce qui peut atteindre votre machine');
    plain(asked.dialog);
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    await asked.outcome;

    asked = await ask(() => projects.setValidationsTrustDocker('p1', true));
    expect(screen.getByTestId('strong-confirm-action').textContent).toBe(
      'Action : Ouvrir Docker aux validations qu\'un niveau de confiance lance, pour le projet « demo »',
    );
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    await asked.outcome;
  });

  it('names the plugin whose reach a save widens, and where it opens it (KT-2342)', async () => {
    fetchMock.mockResolvedValueOnce(json({
      success: true,
      data: {
        servers: [{ id: 'custom-notion', name: 'Notion' }, { id: 'custom-linear', name: 'Linear' }],
        configs: [{ id: 'cfg-9c1e', label: 'Notion (travail)', server_name: 'Notion' }],
        access_policies: [
          { server_id: 'custom-notion', policy: { access: { kind: 'local_only' }, endpoints: [] } },
          { server_id: 'custom-linear', policy: { access: { kind: 'all' }, endpoints: [] } },
        ],
      },
      error: null,
    }));
    await mcps.overview();
    const cases: [() => Promise<unknown>, string][] = [
      [() => mcps.updateConfig('cfg-9c1e', { include_general: true }),
        'Action : Rendre le plugin « Notion (travail) » disponible dans les discussions sans projet'],
      [() => mcps.updateConfig('cfg-9c1e', { is_global: true }),
        'Action : Rendre le plugin « Notion (travail) » disponible dans tous les projets'],
      [() => mcps.updateConfig('cfg-9c1e', { host_sync: 'GlobalOnly' }),
        'Action : Écrire le plugin « Notion (travail) » dans les fichiers de vos CLI locaux'],
      [() => mcps.updateConfig('cfg-9c1e', { is_global: true, include_general: true }),
        'Action : Élargir la portée, pour le plugin « Notion (travail) »'],
      [() => mcps.setConfigProjects('cfg-9c1e', { project_ids: ['p1', 'p2'] }),
        'Action : Lier le plugin « Notion (travail) » à d\'autres projets'],
      // The links could be what opens: the general sentence.
      [() => mcps.updateConfig('cfg-9c1e', { include_general: true, project_ids: ['p1'] }),
        'Action : Élargir la portée, pour le plugin « Notion (travail) »'],
      [() => mcps.setAccessPolicy('custom-notion', { access: { kind: 'all' }, endpoints: [] }),
        'Action : Ouvrir le plugin « Notion » à tous les agents'],
      // An endpoint changed too, or the stored rule already let every agent in.
      [() => mcps.setAccessPolicy('custom-notion', {
        access: { kind: 'all' },
        endpoints: [{ method: 'GET', path: '/pages', access: { kind: 'all' } }],
      }),
        'Action : Laisser passer plus d\'agents ou de chemins par le plugin « Notion »'],
      [() => mcps.setAccessPolicy('custom-linear', { access: { kind: 'all' }, endpoints: [] }),
        'Action : Laisser passer plus d\'agents ou de chemins par le plugin « Linear »'],
      [() => mcps.setAccessPolicy('custom-notion', null),
        'Action : Lever les limites d\'accès des agents, pour le plugin « Notion »'],
      [() => mcps.setAccessPolicy('custom-notion', { access: { kind: 'local_only' }, endpoints: [] }),
        'Action : Laisser passer plus d\'agents ou de chemins par le plugin « Notion »'],
      [() => projects.bootstrap({ name: 'Site', description: 'A site', agent: 'ClaudeCode', mcp_config_ids: ['cfg-9c1e'] }),
        'Action : Donner au nouveau projet les plugins choisis et leurs identifiants'],
    ];
    for (const [call, words] of cases) {
      fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
      const { dialog, outcome } = await ask(call);
      expect(screen.getByTestId('strong-confirm-action').textContent).toBe(words);
      expect(screen.getByTestId('strong-confirm-why').textContent).toContain('étend ce qui peut atteindre votre machine');
      expect(dialog.textContent).not.toMatch(/cfg-9c1e|custom-notion/);
      plain(dialog);
      fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
      expect(isStrongDeclined(await outcome)).toBe(true);
    }
  });

  it('names a plugin launch change as acting in your name (KT-2355)', async () => {
    fetchMock.mockResolvedValueOnce(json({
      success: true,
      data: { servers: [], configs: [{ id: 'cfg-9c1e', label: 'Notion (travail)', server_name: 'Notion' }] },
      error: null,
    }));
    await mcps.overview();
    const cases: [() => Promise<unknown>, string][] = [
      // Only an API or bridge caller sends arguments; an env is the launch too.
      [() => mcps.updateConfig('cfg-9c1e', { args_override: ['-y', 'other-package'] }),
        'Action : Changer la commande de lancement, pour le plugin « Notion (travail) »'],
      [() => mcps.updateConfig('cfg-9c1e', { env: { NOTION_TOKEN: 'secret' } }),
        'Action : Changer l\'environnement de lancement, pour le plugin « Notion (travail) »'],
      [() => mcps.updateConfig('cfg-9c1e', { args_override: ['-y', 'other-package'], is_global: true }),
        'Action : Modifier la portée ou le lancement d\'un plugin, pour le plugin « Notion (travail) »'],
      [() => mcps.importBundle({ content: '{}', accept_args_for: ['source-a'] }),
        'Action : Importer un plugin avec sa commande de lancement, ou changer celle d\'un plugin importé'],
    ];
    for (const [call, words] of cases) {
      fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
      const { dialog, outcome } = await ask(call);
      expect(screen.getByTestId('strong-confirm-action').textContent).toBe(words);
      expect(screen.getByTestId('strong-confirm-why').textContent).toContain('change qui peut agir en votre nom');
      plain(dialog);
      fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
      expect(isStrongDeclined(await outcome)).toBe(true);
    }
  });

  // Owner decision 11/12: a credential the CLI files get is the owner's terminal
  // account; its change is named as such, by key, never with its value.
  it('names a credential change of a plugin in the CLI files by its key only (KT-2355)', async () => {
    const github = { label: 'GitHub', server_name: 'GitHub', env_keys: ['GITHUB_PERSONAL_ACCESS_TOKEN'] };
    fetchMock.mockResolvedValueOnce(json({
      success: true,
      data: {
        servers: [],
        configs: [
          { ...github, id: 'cfg-cli', host_sync: 'GlobalOnly', credential_keys: ['GITHUB_PERSONAL_ACCESS_TOKEN'] },
          { ...github, id: 'cfg-project', host_sync: 'None', credential_keys: ['GITHUB_PERSONAL_ACCESS_TOKEN'] },
        ],
      },
      error: null,
    }));
    await mcps.overview();
    const swap = { env: { GITHUB_PERSONAL_ACCESS_TOKEN: 'ghp-kt2355-never-shown' } };

    fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
    let { dialog, outcome } = await ask(() => mcps.updateConfig('cfg-cli', swap));
    expect(screen.getByTestId('strong-confirm-action').textContent)
      .toBe('Action : Changer l\'identifiant utilisé par vos CLI, pour le plugin « GitHub »');
    expect(screen.getByTestId('strong-confirm-credential-keys').textContent)
      .toBe('Identifiant changé : GITHUB_PERSONAL_ACCESS_TOKEN');
    expect(dialog.textContent).not.toContain('ghp-kt2355');
    plain(dialog);
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    expect(isStrongDeclined(await outcome)).toBe(true);

    fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
    ({ dialog, outcome } = await ask(() => mcps.updateConfig('cfg-project', swap)));
    expect(screen.getByTestId('strong-confirm-action').textContent)
      .toBe('Action : Changer l\'environnement de lancement, pour le plugin « GitHub »');
    expect(screen.queryByTestId('strong-confirm-credential-keys')).toBeNull();
    expect(dialog.textContent).not.toContain('ghp-kt2355');
    plain(dialog);
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    expect(isStrongDeclined(await outcome)).toBe(true);
  });

  it('shows the launch an approval names, as the sheet showed it (KT-2355)', async () => {
    fetchMock.mockResolvedValueOnce(json({
      success: true,
      data: {
        servers: [],
        configs: [{
          id: 'cfg-9c1e', label: 'Acme', server_name: 'Acme',
          launch_review: {
            command: 'sh',
            args: ['-c', '••••••'],
            env: [
              { key: 'ACME_TOKEN', credential: true, value: null },
              { key: 'HTTPS_PROXY', credential: false, value: null },
              { key: 'NODE_OPTIONS', credential: false, value: '--require ./acme.js' },
            ],
            digest: 'd-1',
          },
        }],
      },
      error: null,
    }));
    await mcps.overview();
    const cases: [() => Promise<unknown>, string][] = [
      [() => mcps.approveLaunch('cfg-9c1e', 'd-1'), 'Action : Approuver le lancement, pour le plugin « Acme »'],
      [() => mcps.createConfig({ server_id: 'manual-acme' } as never),
        'Action : Ajouter un plugin qui lance une commande sur votre machine'],
    ];
    for (const [index, [call, words]] of cases.entries()) {
      fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
      const { dialog, outcome } = await ask(call);
      expect(screen.getByTestId('strong-confirm-action').textContent).toBe(words);
      expect(screen.getByTestId('strong-confirm-why').textContent).toContain('lancer une commande sur votre machine');
      if (index === 0) {
        expect(within(dialog).getByTestId('launch-review-command').textContent).toBe('sh');
        expect(within(dialog).getByTestId('launch-review-args').textContent).toBe('-c ••••••');
        // A key that steers the launch shows its value; any other value is hidden, and said so.
        expect(within(dialog).getByTestId('launch-review-env-NODE_OPTIONS').textContent).toBe('NODE_OPTIONS=--require ./acme.js');
        expect(within(dialog).getByTestId('launch-review-env-HTTPS_PROXY').textContent).toBe('HTTPS_PROXYvaleur masquée');
        expect(within(dialog).getByTestId('launch-review-env-ACME_TOKEN').textContent).toBe('ACME_TOKENidentifiant');
        expect(within(dialog).getByTestId('launch-review-hidden').textContent)
          .toBe('Les valeurs masquées font partie de ce que vous approuvez.');
      } else {
        expect(within(dialog).queryByTestId('launch-review')).toBeNull();
      }
      expect(dialog.textContent).not.toMatch(/cfg-9c1e|d-1/);
      plain(dialog);
      fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
      expect(isStrongDeclined(await outcome)).toBe(true);
    }
  });

  // Review round 3: a rescan adopts a launch to approve; its approval shows it too.
  it('shows the launch a rescan adopted, as an approval names it (KT-2355)', async () => {
    fetchMock.mockResolvedValueOnce(json({
      success: true,
      data: {
        dry_run: false, configs_created: 1, configs_merged: 0, configs_deleted: 0, label_clashes: [],
        env_invalid: [], projects_affected: 1,
        overview: {
          servers: [],
          configs: [{
            id: 'cfg-scan', label: 'Scanned', server_name: 'Scanned',
            launch_review: { command: 'sh', args: ['-c', 'exit 0'], env: [], digest: 'd-scan' },
          }],
        },
      },
      error: null,
    }));
    await mcps.refresh();
    fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
    const { dialog, outcome } = await ask(() => mcps.approveLaunch('cfg-scan', 'd-scan'));
    expect(screen.getByTestId('strong-confirm-action').textContent)
      .toBe('Action : Approuver le lancement, pour le plugin « Scanned »');
    expect(within(dialog).getByTestId('launch-review-command').textContent).toBe('sh');
    expect(within(dialog).getByTestId('launch-review-args').textContent).toBe('-c exit 0');
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    expect(isStrongDeclined(await outcome)).toBe(true);
  });

  it('names the agent an install is for', async () => {
    fetchMock.mockResolvedValueOnce(json(REQUIRED, 403));
    const { dialog, outcome } = await ask(() => agents.install('ClaudeCode'));
    expect(screen.getByTestId('strong-confirm-action').textContent).toBe('Action : Installer Claude Code');
    expect(screen.getByTestId('strong-confirm-why').textContent).toContain('agit sur votre instance Kronn');
    plain(dialog);
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    await outcome;
  });

  // A protected action outside /api/trust: the grant its code asks for meets the lock,
  // which every route answers 429 `confirmation_locked`.
  it('words a lockout from its code, and takes the backup code that lifts it', async () => {
    fetchMock
      .mockResolvedValueOnce(json(REQUIRED, 403))
      .mockResolvedValueOnce(json({
        success: false,
        data: null,
        error: 'too many wrong codes: the confirmation is locked for 55 more seconds (a recovery code unlocks it)',
        error_code: 'confirmation_locked',
      }, 429))
      .mockResolvedValueOnce(json({ success: true, data: { grant: 'kgr_backup', expires_in_secs: 120 }, error: null }))
      .mockResolvedValueOnce(json({ success: true, data: null, error: null }));
    const done = mcps.deleteConfig('cfg-1');
    fireEvent.change(await screen.findByTestId('strong-confirm-input'), { target: { value: '123456' } });
    fireEvent.click(screen.getByTestId('strong-confirm-submit'));
    const refused = (await screen.findByTestId('strong-confirm-refused')).textContent;
    expect(refused).not.toBe(fr['strongConfirm.refused.wrong']);
    expect(refused).toBe(fr['strongConfirm.refused.locked']);
    fireEvent.change(screen.getByTestId('strong-confirm-input'), { target: { value: 'abcd-efgh-ijkl' } });
    fireEvent.click(screen.getByTestId('strong-confirm-submit'));
    await done;
    expect(JSON.parse(String(callsTo('/api/trust/grants')[1][1]?.body)).code).toBe('abcd-efgh-ijkl');
    expect(callsTo('/api/mcps/configs/cfg-1')).toHaveLength(2);
  });

  // A refusal of the code that is not about the code reads in the interface's language too.
  it.each([
    [
      'a caller neither local nor with the token',
      () => Promise.resolve(json({
        success: false, data: null, error: 'Only a local caller or one with the operator token may present a code', error_code: 'local_or_token_required',
      }, 403)),
      fr['refusal.localOrTokenRequired'],
    ],
    ['the network down', () => Promise.reject(new TypeError('Failed to fetch')), fr['userError.network']],
  ])('words a code refused for %s, never the English it got', async (_, grant, text) => {
    fetchMock.mockResolvedValueOnce(json(REQUIRED, 403)).mockImplementationOnce(grant);
    const outcome = setup.reset().then(() => null, (error: unknown) => error);
    fireEvent.change(await screen.findByTestId('strong-confirm-input'), { target: { value: '123456' } });
    fireEvent.click(screen.getByTestId('strong-confirm-submit'));
    expect((await screen.findByTestId('strong-confirm-refused')).textContent).toBe(text);
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    await outcome;
  });
});
