import { afterEach, describe, it, expect } from 'vitest';
import { localizedRefusal, runActionRefusal, storedLocaleRefusal, userError } from '../userError';
import { ApiRequestError } from '../apiRequestError';
import en from '../i18n/locales/en';
import es from '../i18n/locales/es';
import fr from '../i18n/locales/fr';
import zh from '../i18n/locales/zh';

describe('userError', () => {
  describe('passes backend ApiResponse strings through', () => {
    it('keeps a long inline-code refusal whole, fix included', () => {
      const refusal = 'Action rapide CLI « Ticket » : le script inline de `python3` interpole `{{ticket}}` — '
        + 'dans du code, une valeur peut toujours être exécutée (heredoc, eval, guillemets), même filtrée par `|sh`. '
        + 'passe la valeur en argument séparé après le script… Arguments proposés : ["-c","import sys\\nprint(sys.argv[1])","{{ticket}}"]';
      expect(userError(new Error(refusal))).toBe(refusal);
      expect(userError(refusal.replace('Action rapide CLI', 'Étape Exec'))).toBe(refusal.replace('Action rapide CLI', 'Étape Exec'));
      // A timeout field in a step refusal is unrelated to a network timeout.
      const source = 'Step Collect data “Suivi”, source “CI” — Timeout must be between 1 and 1800 seconds.';
      expect(userError(new Error(source))).toBe(source);
      // A server from before KT-2328 still names it « Step Exec ».
      expect(userError(refusal.replace('Action rapide CLI', 'Step Exec'))).toBe(refusal.replace('Action rapide CLI', 'Step Exec'));
      const cli = 'CLI quick action “Suivi” needs activation. The trust level approved the command with the vault sandbox, which is currently unavailable. A human must review the arguments before running the command again.';
      expect(userError(cli)).toBe(cli);
      // A server from before the rename still names it « Quick Exec ».
      expect(userError(refusal.replace('Action rapide CLI', 'Quick Exec'))).toBe(refusal.replace('Action rapide CLI', 'Quick Exec'));
    });

    it('keeps "Project path" prefix verbatim', () => {
      expect(userError('Project path not found: /home/foo')).toBe(
        'Project path not found: /home/foo',
      );
    });

    it('keeps "Directory does not exist" verbatim', () => {
      expect(userError('Directory does not exist: /var/empty')).toBe(
        'Directory does not exist: /var/empty',
      );
    });

    it('keeps "Invalid" prefix verbatim (path traversal, branch name, etc.)', () => {
      expect(userError('Invalid branch name')).toBe('Invalid branch name');
      expect(userError('Invalid path')).toBe('Invalid path');
    });

    it('keeps "partial_pending" sentinel verbatim — the chat path matches it as a substring', () => {
      // `discussionsApi.sendMessageStream`'s onError checks for this exact
      // sentinel. If userError reformats it, the partial-recovery prompt
      // never fires and the user is stuck.
      const sentinel = 'partial_pending';
      expect(userError(sentinel)).toBe(sentinel);
    });

    it('keeps "Workflow" prefix verbatim', () => {
      expect(userError('Workflow not found')).toBe('Workflow not found');
    });
  });

  describe('translates network failures', () => {
    it('"Failed to fetch" → connection-lost message', () => {
      const out = userError('TypeError: Failed to fetch');
      expect(out.toLowerCase()).toContain('serveur');
    });

    it('"NetworkError" → connection-lost message', () => {
      const out = userError(new Error('NetworkError when attempting to fetch resource.'));
      expect(out.toLowerCase()).toContain('serveur');
    });

    // KT-2386 (round 4) — a connection reset reads `network error` (Chrome) or `Load failed` (Safari), in any case.
    it.each(['TypeError: network error', 'TypeError: Load failed', 'TypeError: NETWORK ERROR', 'failed to fetch'])('"%s" → connection-lost message', raw => {
      expect(userError(raw).toLowerCase()).toContain('serveur');
    });

    it('"timeout" → too-long message', () => {
      const out = userError('Request timeout after 30s');
      expect(out.toLowerCase()).toMatch(/temps|timeout|réessayez|retry/i);
    });

    it('413 / "too large" → file-too-large message', () => {
      const out = userError('413: too large');
      expect(out.toLowerCase()).toMatch(/volumineux|too large/i);
    });

    it('401 / "Unauthorized" → expired-session message', () => {
      const out = userError('401 Unauthorized');
      expect(out.toLowerCase()).toMatch(/session|expir|recharger/i);
    });
  });

  // KT-2335 — its own sentences follow the interface's language; a server's text stays as sent.
  describe('speaks the interface language', () => {
    const cases: [unknown, string][] = [
      ['TypeError: Failed to fetch', 'userError.network'],
      ['Request timeout after 30s', 'userError.timeout'],
      ['413: too large', 'userError.tooLarge'],
      ['401 Unauthorized', 'userError.sessionExpired'],
      [null, 'userError.generic'],
    ];
    afterEach(() => { localStorage.removeItem('kronn:ui-locale'); });

    it.each([['en', en], ['es', es], ['zh', zh], ['fr', fr]] as const)('in %s', (locale, dictionary) => {
      localStorage.setItem('kronn:ui-locale', locale);
      for (const [error, key] of cases) {
        expect(userError(error), key).toBe((dictionary as Record<string, string>)[key]);
      }
      expect(userError('Invalid project name')).toBe('Invalid project name');
    });
  });

  describe('falls back to generic for gibberish', () => {
    it('returns fallback for stack traces (multi-line, contains "at ")', () => {
      const trace = 'TypeError: Cannot read property\n    at Object.<anonymous> (file.js:1:1)';
      const out = userError(trace);
      expect(out).not.toContain('at ');
      // Generic fallback (not the trace text)
      expect(out).not.toContain('TypeError');
    });

    it('returns fallback for very long messages', () => {
      const long = 'x'.repeat(500);
      const out = userError(long);
      expect(out).not.toBe(long);
    });

    it('uses caller-supplied fallback over the generic default', () => {
      expect(userError('TypeError: foo\n    at bar.js:1:1', 'Custom fallback')).toBe(
        'Custom fallback',
      );
    });

    it('returns the generic message when no error is supplied', () => {
      expect(userError(null)).not.toBe('');
      expect(userError(undefined)).not.toBe('');
      expect(userError('')).not.toBe('');
    });
  });

  describe('extracts message from any error shape', () => {
    it('Error instance', () => {
      expect(userError(new Error('Project path missing'))).toBe('Project path missing');
    });

    it('object with `message` property', () => {
      expect(userError({ message: 'Workflow not found' })).toBe('Workflow not found');
    });

    it('object with `error` property (some axios-style payloads)', () => {
      expect(userError({ error: 'Invalid token' })).toBe('Invalid token');
    });

    it('plain string', () => {
      expect(userError('Discussion not found')).toBe('Discussion not found');
    });
  });

  describe('keeps short backend-style messages even without a known prefix', () => {
    it('"DB error: column missing" passes through (short, no stack trace)', () => {
      // Not in BACKEND_PREFIXES, but short + no newline + no "at " marker.
      expect(userError('DB error: column missing')).toBe('DB error: column missing');
    });
  });

  describe('0.8.6 regression — server error from api() helper stays visible', () => {
    // Pre-fix : axum's Json deserialize error contains `at line N column M`
    // which tripped the "looks like stack trace" guard → user saw generic
    // "Une erreur est survenue. Réessayez." with zero debug signal. The
    // QP improver deploy flow hit this when the agent emitted `null` for
    // a non-Optional field. Fix: prefix `Server error (HTTP` joins
    // BACKEND_PREFIXES.
    it('keeps "Server error (HTTP 422)" verbatim even with "at line X column Y" in body', () => {
      const raw = "Server error (HTTP 422) — Failed to deserialize the JSON body into the target type: description: invalid type: null, expected a string at line 1 column 234";
      const out = userError(new Error(raw));
      expect(out).toContain('Server error (HTTP 422)');
      expect(out).toContain('description');
    });

    it('keeps "Server error (HTTP 500)" body verbatim too', () => {
      expect(userError(new Error('Server error (HTTP 500) — internal DB error'))).toBe(
        'Server error (HTTP 500) — internal DB error',
      );
    });
  });
});

describe('localizedRefusal (KT-2270)', () => {
  const dict = fr as Record<string, string>;
  const t = (key: string, ...args: (string | number)[]) =>
    args.reduce<string>((text, arg, index) => text.split(`{${index}}`).join(String(arg)), dict[key] ?? key);

  it('words a coded refusal in the interface language, with the name the server gave', () => {
    const running = new ApiRequestError(
      '«Fiche mug» cannot be deleted: its agent or one of its commands is still running.',
      'batch_child_running',
      { error_params: { child: 'Fiche mug' } },
    );
    const noBase = new ApiRequestError(
      'Isolated needs a commit to start each worktree from: HEAD names none', 'isolated_base_unresolved', {},
    );
    expect(localizedRefusal(running, t)).toBe(
      'la discussion «\u00a0Fiche mug\u00a0» du batch a encore son agent ou une de ses commandes en cours.',
    );
    expect(localizedRefusal(noBase, t)).toBe(dict['refusal.isolatedBaseUnresolved']);
    expect(localizedRefusal(noBase, t)).not.toMatch(/Isolated needs|HEAD/);
  });

  it('keeps the server sentence when the server sent no name for it (an older server)', () => {
    const sentence = '«Fiche mug» cannot be deleted: its agent or one of its commands is still running.';
    const older = new ApiRequestError(sentence, 'batch_child_running', {});
    expect(localizedRefusal(older, t)).toBe(sentence);
  });

  // KT-2270 — every batch delete refusal the backend codes (ApiErrorCode), with its
  // English text and the values it sends.
  const child = { child: 'Fiche mug' };
  const batchRefusals: [string, string, Record<string, string>][] = [
    ['batch_child_running', 'its agent or one of its commands is still running.', child],
    ['revisions_changed', 'The revisions that would go are no longer those shown: nothing was removed. Look again', {}],
    ['batch_changed', 'This batch changed while its delete was being checked: nothing was deleted. Retry.', {}],
    ['batch_child_worktree_in_use', 'workflow run r-1 is still working in /repo/.kronn/worktrees/p--a-1a2b3c4d', child],
    ['batch_child_unsaved_work', 'the worktree /repo/.kronn/worktrees/p--a-1a2b3c4d holds uncommitted work', child],
    ['batch_child_worktree_unreadable', 'Kronn could not read the state of /repo/.kronn/worktrees/p--a-1a2b3c4d', child],
    ['batch_child_orphan_checkout', 'an orphaned worker checkout still holds work: /repo/.kronn/worktrees/w-1', child],
    ['batch_child_worktree_changed', 'its worktree changed since the check: /repo/.kronn/worktrees/p--a-1a2b3c4d', child],
    ['batch_child_task_execution', 'this discussion is the room or sub-discussion of unfinished task execution(s) e-1',
      { ...child, executions: '1' }],
    ['batch_child_checkout_held', 'the checkout /repo/.kronn/worktrees/w-1 cannot be released yet', child],
    ['batch_child_checkout_held', 'the checkout /repo/.kronn/worktrees/w-1 cannot be released yet; retry after 2026-12-06T12:34:00Z',
      { ...child, retry_after: '2026-12-06T12:34:00Z' }],
  ];

  it.each(batchRefusals)('words %s in every language, with the child and no path', (code, english, params) => {
    const error = new ApiRequestError(`«Fiche mug» cannot be deleted: ${english}`, code, { error_params: params });
    for (const [name, locale] of Object.entries({ en, fr, es, zh }) as [string, Record<string, string>][]) {
      const tl = (key: string, ...args: (string | number)[]) =>
        args.reduce<string>((text, arg, index) => text.split(`{${index}}`).join(String(arg)), locale[key] ?? key);
      const tpl = (key: string, count: number, ...args: (string | number)[]) =>
        tl(`${key}.${count === 1 ? 'one' : 'other'}`, count, ...args);
      const shown = localizedRefusal(error, tl, tpl, name);
      expect(shown).not.toBe(error.message);
      expect(shown).not.toMatch(/^refusal\./);
      // No path; a date may hold slashes in some locales (12/6/26).
      expect(shown).not.toMatch(/(^|[\s«("'])[/~]|[A-Za-z]:\\|\.kronn/);
      expect(shown).not.toMatch(/\{\d\}/);
      if (params['child']) expect(shown).toContain('Fiche mug');
    }
  });

  it('shows the time to retry after in the interface language, and counts what to cancel', () => {
    const at = new Date();
    at.setHours(9, 5, 0, 0);
    const held = new ApiRequestError('…', 'batch_child_checkout_held', {
      error_params: { child: 'Fiche mug', retry_after: at.toISOString() },
    });
    expect(localizedRefusal(held, t, undefined, 'fr'))
      .toContain(`avant ${at.toLocaleTimeString('fr', { hour: '2-digit', minute: '2-digit' })}`);
    const tp = (key: string, count: number, ...args: (string | number)[]) =>
      t(`${key}.${count === 1 ? 'one' : 'other'}`, count, ...args);
    const one = new ApiRequestError('…', 'batch_child_task_execution', {
      error_params: { child: 'Fiche mug', executions: '1' },
    });
    expect(localizedRefusal(one, t, tp)).toContain('a 1 run de tâche pas encore terminé');
  });

  // KT-2340 — the project create refusals (and later codes of the same shape), with their values.
  const createRefusals: [string, string, Record<string, string>, string | null][] = [
    ['project_name_required', 'Project name is required', {}, null],
    ['project_name_invalid', 'Invalid project name', {}, null],
    ['project_folder_exists', 'Directory already exists: /repos/news-site', { folder: '/repos/news-site' }, '/repos/news-site'],
    ['project_parent_missing', 'Parent directory not found: /repos', { folder: '/repos' }, '/repos'],
    ['project_no_parent', 'No scan path configured and no existing projects.', {}, null],
    ['project_create_failed', 'git init failed', { detail: 'git init failed' }, 'git init failed'],
    ['project_path_parent', 'Server detail', {}, null],
    ['project_path_protected', 'Server detail', {}, null],
    ['project_path_taken', 'Server detail', {}, null],
    ['project_path_required', 'Server detail', {}, null],
    ['project_path_missing', 'Server detail', { folder: '/repos/app' }, '/repos/app'],
    ['project_save_failed', 'Server detail', {}, null],
    ['project_missing', 'Server detail', {}, null],
    ['project_read_failed', 'Server detail', {}, null],
    ['project_clone_url', 'Server detail', {}, null],
    ['project_clone_name', 'Server detail', {}, null],
    ['project_clone_parent', 'Server detail', {}, null],
    ['project_clone_failed', 'git clone failed: no route', { detail: 'no route' }, 'no route'],
    ['project_clone_save', 'Server detail', { folder: '/repos/app' }, '/repos/app'],
    ['project_remap_url', 'Server detail', {}, null],
    ['project_remap_exists', 'Server detail', { folder: '/repos/app' }, '/repos/app'],
    ['bootstrap_agent_cannot_audit', 'Vibe cannot run a bootstrap', { agent: 'Vibe' }, 'Vibe'],
    ['bootstrap_agent_unavailable', 'Codex is not available on this host.', { agent: 'Codex' }, 'Codex'],
    ['bootstrap_agent_not_installed', 'Codex is not installed.', { agent: 'Codex' }, 'Codex'],
    ['bootstrap_agent_disabled', 'Codex is disabled.', { agent: 'Codex' }, 'Codex'],
    ['bootstrap_agent_no_api_key', 'Codex has no API key.', { agent: 'Codex' }, 'Codex'],
    ['bootstrap_agent_not_signed_in', 'Codex is not signed in.', { agent: 'Codex' }, 'Codex'],
    ['sub_workflow_foreach_needs_worktree', 'Étape Sous-workflow « review_each » : sa boucle foreach lit un fichier du worktree', { step: 'review_each' }, 'review_each'],
    // KT-2332 — a run value not revealed, and a Quick Exec block lifted already.
    ['snapshot_key_unavailable', 'Snapshot key unavailable', {}, null],
    ['variable_unavailable', 'Variable unavailable or expired', {}, null],
    ['variable_reveal_failed', 'Reveal failed: aead::Error', { detail: 'aead::Error' }, 'aead::Error'],
    ['quick_exec_block_already_lifted', 'No such block: it was lifted already', {}, null],
    ['workflow_save_name_long', 'Server detail', { max: '200' }, '200'],
    ['workflow_save_too_many_steps', 'Server detail', { max: '20' }, '20'],
    ['workflow_save_steps_empty', 'Server detail', {}, null],
    ['workflow_save_timeout', 'Server detail', {}, null],
    ['workflow_save_calls', 'Server detail', {}, null],
    ['workflow_save_revisits', 'Server detail', {}, null],
    ['workflow_save_keep_hours', 'Server detail', { max: '8784' }, '8784'],
    ['workflow_save_keep_days', 'Server detail', { max: '3660' }, '3660'],
    ['workflow_save_variables', 'Server detail', {}, null],
    ['workflow_save_trigger', 'Server detail', {}, null],
    ['workflow_save_references', 'Server detail', {}, null],
    ['workflow_script_limit', 'Server detail', { max: '17' }, '17'],
    ['disc_git_status', 'Server detail', {}, null],
    ['disc_git_workspace', 'Server detail', {}, null],
    ['disc_git_unavailable', 'Server detail', {}, null],
    ['disc_git_path', 'Server detail', {}, null],
    ['disc_git_diff', 'Server detail', {}, null],
    ['disc_git_files', 'Server detail', {}, null],
    ['disc_git_message', 'Server detail', {}, null],
    ['disc_git_commit', 'Server detail', {}, null],
    ['disc_git_branch', 'Server detail', {}, null],
    ['disc_git_push', 'Server detail', {}, null],
    ['disc_git_review', 'Server detail', {}, null],
    ['disc_git_not_worktree', 'Server detail', {}, null],
    ['disc_git_no_worktree', 'Server detail', {}, null],
    ['disc_git_no_project', 'Server detail', {}, null],
    ['disc_git_unlock', 'Server detail', {}, null],
    ['disc_git_locked', 'Server detail', {}, null],
    ['disc_git_no_branch', 'Server detail', {}, null],
    ['disc_git_lock', 'Server detail', {}, null],
    ['disc_git_check', 'Server detail', {}, null],
    ['disc_git_stash', 'Server detail', {}, null],
    ['disc_git_checkout', 'Server detail', {}, null],
    ['disc_git_restore_state', 'Server detail', { branch: '17' }, '17'],
    ['disc_git_test_inactive', 'Server detail', {}, null],
    ['disc_git_restore', 'Server detail', { branch: '17' }, '17'],
    ['disc_git_command_empty', 'Server detail', {}, null],
    ['disc_git_access', 'Server detail', {}, null],
    ['disc_git_command_refused', 'Server detail', {}, null],
    ['disc_git_shutdown', 'Server detail', {}, null],
    ['disc_git_command_failed', 'Server detail', {}, null],
    ['disc_git_pull_request', 'Server detail', {}, null],
    ['disc_git_template', 'Server detail', {}, null],
    ['connection_read', 'Server detail', {}, null],
    ['connection_catalog_reload', 'Server detail', {}, null],
    ['connection_catalog_save', 'Server detail', {}, null],
    ['connection_list', 'Server detail', {}, null],
    ['connection_locked', 'Server detail', {}, null],
    ['connection_settings', 'Server detail', {}, null],
    ['connection_remove', 'Server detail', {}, null],
    ['connection_key_removal', 'Server detail', {}, null],
    ['peer_token', 'Server detail', {}, null],
    ['peer_agent', 'Server detail', {}, null],
    ['peer_session', 'Server detail', {}, null],
    ['peer_conversation', 'Server detail', {}, null],
    ['peer_held', 'Server detail', {}, null],
    ['peer_remote_off', 'Server detail', {}, null],
    ['peer_join', 'Server detail', {}, null],
    ['peer_resume_token', 'Server detail', {}, null],
    ['peer_expected', 'Server detail', {}, null],
    ['peer_next_token', 'Server detail', {}, null],
    ['peer_resume', 'Server detail', {}, null],
    ['peer_return', 'Server detail', {}, null],
    ['peer_leave_fields', 'Server detail', {}, null],
    ['peer_leave', 'Server detail', {}, null],
    ['peer_wait', 'Server detail', {}, null],
    ['peer_participants', 'Server detail', {}, null],
    ['peer_create', 'Server detail', {}, null],
    ['peer_contact', 'Server detail', {}, null],
    ['peer_lookup', 'Server detail', {}, null],
    ['peer_resolve', 'Server detail', {}, null],
    ['peer_share', 'Server detail', {}, null],
    ['peer_file', 'Server detail', {}, null],
    ['peer_model', 'Server detail', { max: '17' }, '17'],
    ['setup_docker_bind', 'Server detail', {}, null],
    ['setup_public_origin', 'Server detail', {}, null],
    ['setup_proxy_origin', 'Server detail', {}, null],
    ['setup_plain_http', 'Server detail', {}, null],
    ['setup_save', 'Server detail', {}, null],
    ['setup_complete', 'Server detail', {}, null],
    ['setup_key_value', 'Server detail', {}, null],
    ['setup_key_missing', 'Server detail', {}, null],
    ['setup_locale', 'Server detail', {}, null],
    ['setup_context_mode', 'Server detail', {}, null],
    ['setup_check_mode', 'Server detail', {}, null],
    ['setup_voice', 'Server detail', {}, null],
    ['setup_access', 'Server detail', {}, null],
    ['setup_access_unchanged', 'Server detail', {}, null],
    ['setup_access_save', 'Server detail', {}, null],
    ['setup_switch_off', 'Server detail', {}, null],
    ['setup_level_off', 'Server detail', {}, null],
    ['setup_concurrency', 'Server detail', {}, null],
    ['setup_connection_tools', 'Server detail', {}, null],
    ['setup_tools', 'Server detail', {}, null],
    ['setup_color', 'Server detail', {}, null],
    ['setup_custom_color', 'Server detail', {}, null],
    ['setup_tiers', 'Server detail', {}, null],
    ['setup_thresholds', 'Server detail', {}, null],
    ['setup_origin', 'Server detail', {}, null],
    ['setup_timezone', 'Server detail', {}, null],
    ['setup_home', 'Server detail', {}, null],
    ['setup_import_keys', 'Server detail', {}, null],
    ['setup_database', 'Server detail', {}, null],
    ['setup_memory', 'Server detail', {}, null],
    ['setup_backup_path', 'Server detail', {}, null],
    ['setup_backup_folder', 'Server detail', {}, null],
    ['setup_backup', 'Server detail', {}, null],
    ['setup_compact', 'Server detail', {}, null],
    ['setup_upload', 'Server detail', {}, null],
    ['setup_multipart', 'Server detail', {}, null],
    ['setup_archive', 'Server detail', {}, null],
    ['setup_import', 'Server detail', {}, null],
    ['setup_json', 'Server detail', {}, null],
    ['setup_proxy_reset', 'Server detail', {}, null],
    ['setup_reset', 'Server detail', {}, null],
    ['setup_reset_folder', 'Server detail', {}, null],
    ['setup_reset_keys', 'Server detail', {}, null],
    ['setup_reset_config', 'Server detail', {}, null],
    ['setup_reset_restart', 'Server detail', {}, null],
    ['setup_directory', 'Server detail', {}, null],
    ['setup_key_active', 'Server detail', {}, null],
    ['setup_set_aside', 'Server detail', {}, null],
    ['setup_new_key', 'Server detail', {}, null],
    ['setup_delete_aside', 'Server detail', {}, null],
    ['setup_recovery', 'Server detail', {}, null],
    ['setup_restored', 'Server detail', {}, null],
    ['setup_restore', 'Server detail', {}, null],
    ['setup_reencrypted', 'Server detail', {}, null],
    ['setup_reencrypt', 'Server detail', {}, null],
    ['setup_scheme', 'Server detail', {}, null],
    ['setup_open', 'Server detail', {}, null],
    ['setup_browse', 'Server detail', {}, null],
    ['setup_fallback_model', 'Server detail', {}, null],
    ['setup_fallback_unknown', 'Server detail', {}, null],
    ['setup_fallback_mode', 'Server detail', {}, null],
    ['setup_fallback_chain', 'Server detail', {}, null],
    ['setup_fallback_media', 'Server detail', {}, null],
    ['setup_fallback_agent', 'Server detail', {}, null],
    ['source_bind', 'Server detail', {}, null],
    ['source_reply', 'Server detail', {}, null],
    ['source_author', 'Server detail', {}, null],
    ['source_mentions', 'Server detail', {}, null],
    ['source_session', 'Server detail', {}, null],
    ['source_length', 'Server detail', { agent: '17', session: '18' }, '17'],
    ['source_link', 'Server detail', {}, null],
    ['source_confirm', 'Server detail', {}, null],
    ['source_transfer_fields', 'Server detail', {}, null],
    ['source_transfer_length', 'Server detail', { agent: '17', session: '18', discussion: '19' }, '17'],
    ['source_transfer', 'Server detail', {}, null],
    ['source_status', 'Server detail', {}, null],
    ['source_unlink', 'Server detail', {}, null],
    ['source_find', 'Server detail', {}, null],
    ['source_query', 'Server detail', {}, null],
    ['source_search', 'Server detail', {}, null],
    ['source_bindings', 'Server detail', {}, null],
    ['project_git_blame', 'Server detail', {}, null],
    ['project_git_commit_detail', 'Server detail', {}, null],
    ['project_git_branches', 'Server detail', {}, null],
    ['project_git_occupancy', 'Server detail', {}, null],
    ['project_git_test', 'Server detail', {}, null],
    ['project_git_running', 'Server detail', {}, null],
    ['project_git_switch', 'Server detail', {}, null],
    ['project_git_branch_name', 'Server detail', {}, null],
    ['project_git_branch_create', 'Server detail', {}, null],
    ['project_git_source_path', 'Server detail', {}, null],
    ['project_list', 'Server detail', {}, null],
    ['project_scan', 'Server detail', {}, null],
    ['project_hidden_path', 'Server detail', {}, null],
    ['project_protected_delete', 'Server detail', {}, null],
    ['project_remove_folder', 'Server detail', {}, null],
    ['project_remove', 'Server detail', {}, null],
    ['project_rust_roots', 'Server detail', {}, null],
    ['project_hook_limit', 'Server detail', { hook: '17', max: '18' }, '17'],
    ['project_worktree_roots', 'Server detail', {}, null],
    ['project_warm', 'Server detail', {}, null],
    ['project_linked_name', 'Server detail', { position: '17' }, '17'],
    ['project_linked_location', 'Server detail', { position: '17' }, '17'],
    ['project_linked_kind', 'Server detail', { position: '17' }, '17'],
    ['project_linked_missing', 'Server detail', { name: '17', folder: '18' }, '17'],
    ['project_linked_limit', 'Server detail', { max: '17' }, '17'],
    ['project_linked_busy', 'Server detail', {}, null],
    ['project_linked_candidates', 'Server detail', {}, null],
    ['discussion_assistant', 'Server detail', {}, null],
    ['discussion_batch_delete', 'Server detail', {}, null],
    ['discussion_creation', 'Server detail', {}, null],
    ['discussion_delete', 'Server detail', {}, null],
    ['discussion_directives', 'Server detail', { pairs: '17' }, '17'],
    ['discussion_empty_message', 'Server detail', {}, null],
    ['discussion_empty_note', 'Server detail', {}, null],
    ['discussion_file_count', 'Server detail', { max: '17' }, '17'],
    ['discussion_file_delete', 'Server detail', {}, null],
    ['discussion_file_link', 'Server detail', {}, null],
    ['discussion_file_list', 'Server detail', {}, null],
    ['discussion_file_missing', 'Server detail', {}, null],
    ['discussion_file_pending', 'Server detail', { max: '17' }, '17'],
    ['discussion_file_read', 'Server detail', {}, null],
    ['discussion_file_required', 'Server detail', {}, null],
    ['discussion_file_save', 'Server detail', {}, null],
    ['discussion_key', 'Server detail', {}, null],
    ['discussion_mask', 'Server detail', {}, null],
    ['discussion_message_conflict', 'Server detail', {}, null],
    ['discussion_missing', 'Server detail', {}, null],
    ['discussion_no_change', 'Server detail', {}, null],
    ['discussion_note_missing', 'Server detail', {}, null],
    ['discussion_note_save', 'Server detail', {}, null],
    ['discussion_queue', 'Server detail', {}, null],
    ['discussion_read_failed', 'Server detail', {}, null],
    ['discussion_recovery', 'Server detail', {}, null],
    ['discussion_reply', 'Server detail', {}, null],
    ['discussion_response_missing', 'Server detail', {}, null],
    ['discussion_retry', 'Server detail', {}, null],
    ['discussion_revise', 'Server detail', {}, null],
    ['discussion_send', 'Server detail', {}, null],
    ['discussion_share', 'Server detail', {}, null],
    ['discussion_skill', 'Server detail', {}, null],
    ['discussion_stop', 'Server detail', {}, null],
    ['discussion_targets', 'Server detail', {}, null],
    ['discussion_text_limit', 'Server detail', { max: '17' }, '17'],
    ['discussion_title', 'Server detail', { max: '17' }, '17'],
    ['discussion_update', 'Server detail', {}, null],
    ['discussion_variables_unavailable', 'Server detail', {}, null],
    ['workflow_script_check', 'Server detail', {}, null],
    ['workflow_step_schema', 'Server detail', {}, null],
    ['workflow_read_failed', 'Server detail', {}, null],
    ['workflow_enable_human', 'Server detail', {}, null],
    ['workflow_enable_failed', 'Server detail', {}, null],
    ['workflow_shadow_promotion', 'Server detail', {}, null],
    ['workflow_shadow_read', 'Server detail', {}, null],
    ['workflow_project_scope', 'Server detail', {}, null],
    ['workflow_resources', 'Server detail', {}, null],
    ['workflow_bindings', 'Server detail', {}, null],
    ['workflow_browser_human', 'Server detail', {}, null],
    ['workflow_shadow_human', 'Server detail', {}, null],
    ['workflow_shadows', 'Server detail', {}, null],
    ['workflow_connections', 'Server detail', {}, null],
    ['workflow_artifact_path', 'Server detail', {}, null],
    ['workflow_recovery_step', 'Server detail', {}, null],
    ['workflow_allowlist', 'Server detail', {}, null],
    ['workflow_command', 'Server detail', {}, null],
    ['workflow_quick_exec', 'Server detail', {}, null],
    ['workflow_json_data', 'Server detail', { max: '17' }, '17'],
    ['workflow_concurrency', 'Server detail', {}, null],
    ['workflow_foreach', 'Server detail', {}, null],
    ['workflow_base_ref', 'Server detail', {}, null],
    ['workflow_child_variables', 'Server detail', {}, null],
    ['workflow_child_graph', 'Server detail', {}, null],
    ['workflow_script_pin', 'Server detail', {}, null],
    ['workflow_child_target', 'Server detail', {}, null],
    ['workflow_save_failed', 'Server detail', {}, null],
    ['workflow_decision_scope', 'Server detail', {}, null],
    ['workflow_decision_read', 'Server detail', {}, null],
    ['workflow_step_patch', 'Server detail', {}, null],
    ['workflow_retention_human', 'Server detail', {}, null],
    ['workflow_delete_blocked', 'Server detail', { count: '17' }, '17'],
    ['workflow_delete_failed', 'Server detail', {}, null],
    ['workflow_import_read', 'Server detail', {}, null],
    ['workflow_import_failed', 'Server detail', {}, null],
    ['workflow_run_read', 'Server detail', {}, null],
    ['workflow_run_cancel', 'Server detail', {}, null],
    ['workflow_quota_switch', 'Server detail', {}, null],
    ['workflow_batch_retry', 'Server detail', {}, null],
    ['workflow_batch_delete', 'Server detail', {}, null],
    ['workflow_batch_stop', 'Server detail', {}, null],
    ['workflow_mask_failed', 'Server detail', {}, null],
    ['workflow_run_delete', 'Server detail', {}, null],
    ['workflow_import_file', 'Server detail', {}, null],
    ['export_folder', 'Server detail', {}, null],
    ['export_needs_kronn', 'Server detail', { version: '99.0.0' }, '99.0.0'],
    ['workflow_import_version', 'Server detail', { max: '4' }, '4'],
    ['workflow_import_artifact', 'Server detail', {}, null],
    ['workflow_import_origin', 'Server detail', {}, null],
    ['workflow_import_copy', 'Server detail', {}, null],
    ['workflow_import_connection', 'Server detail', {}, null],
    ['workflow_import_skills', 'Server detail', {}, null],
    ['workflow_import_bindings', 'Server detail', {}, null],
    ['workflow_import_settings', 'Server detail', {}, null],
    ['workflow_import_prompt', 'Server detail', { name: 'Weekly' }, 'Weekly'],
    ['workflow_import_exec', 'Server detail', { name: 'Weekly' }, 'Weekly'],
    ['workflow_import_references', 'Server detail', {}, null],
    ['workflow_import_exec_reference', 'Server detail', {}, null],
    ['workflow_import_child', 'Server detail', { name: 'Weekly' }, 'Weekly'],
    ['workflow_import_skill_write', 'Server detail', {}, null],
    ['workflow_import_binding_write', 'Server detail', {}, null],
    ['test_worktree_branch', 'Server detail', {}, null],
    ['test_worktree_project', 'Server detail', {}, null],
    ['test_worktree_parent', 'Server detail', {}, null],
    ['test_worktree_create', 'Server detail', {}, null],
    ['test_worktree_cleanup', 'Server detail', {}, null],
    ['test_worktree_mismatch', 'Server detail', { head: 'abcd1234' }, 'abcd1234'],
    ['test_worktree_unverified', 'Server detail', {}, null],
    ['run_gate_not_waiting', 'Server detail', {}, null],
    ['run_gate_changed', 'Server detail', { gate: 'Review' }, 'Review'],
    ['run_gate_comment', 'Server detail', {}, null],
    ['run_gate_decision', 'Server detail', {}, null],
    ['run_gate_pre_start', 'Server detail', {}, null],
    ['run_gate_decided', 'Server detail', {}, null],
    ['run_gate_busy', 'Server detail', {}, null],
    ['run_resume_disabled', 'Server detail', {}, null],
    ['run_resume_failed', 'Server detail', {}, null],
    ['run_resume_limit_reached', 'Server detail', { running: '2', max: '2' }, '2/2'],
    ['run_resume_worktree_gone', 'Server detail', { path: '/w/run' }, '/w/run'],
    ['run_resume_human_confirmation_required', 'Server detail', {}, null],
    ['instruction_missing', 'Server detail', {}, null],
    ['plugin_key_missing', 'Server detail', {}, null],
    ['plugin_config_missing', 'Server detail', {}, null],
    ['plugin_server_missing', 'Server detail', {}, null],
    ['plugin_project_missing', 'Server detail', {}, null],
    ['plugin_interface_missing', 'Server detail', {}, null],
    ['plugin_launch_changed', 'Server detail', {}, null],
    ['plugin_args_limit', 'Server detail', { max: '256', bytes: '65536' }, '65536'],
    ['plugin_args_masked', 'Server detail', {}, null],
    ['plugin_api_required', 'Server detail', {}, null],
    ['plugin_api_name', 'Server detail', {}, null],
    ['plugin_api_url', 'Server detail', {}, null],
    ['plugin_api_invalid', 'Server detail', {}, null],
    ['plugin_policy_invalid', 'Server detail', {}, null],
    ['plugin_read_failed', 'Server detail', {}, null],
    ['plugin_save_failed', 'Server detail', {}, null],
    ['plugin_delete_failed', 'Server detail', {}, null],
    ['plugin_check_failed', 'Server detail', {}, null],
    ['plugin_scan_failed', 'Server detail', {}, null],
    ['plugin_import_failed', 'Server detail', {}, null],
    ['plugin_context_missing', 'Server detail', {}, null],
    ['plugin_context_read', 'Server detail', {}, null],
    ['plugin_context_save', 'Server detail', {}, null],
    ['masked_description_edited', 'Server detail', {}, null],
    ['masked_header_edited', 'Server detail', {}, null],
    ['description_too_large', 'Server detail', {}, null],
    ['withheld_description_edited', 'Server detail', {}, null],
    ['plugin_env_invalid', 'Server detail', {}, null],
    ['instruction_builtin', 'Server detail', {}, null],
    ['instruction_save_failed', 'Server detail', {}, null],
    ['instruction_reload_failed', 'Server detail', {}, null],
    ['instruction_persona_failed', 'Server detail', {}, null],
    ['instruction_skill_name_required', 'Server detail', {}, null],
    ['instruction_skill_name_invalid', 'Server detail', {}, null],
    ['instruction_skill_description_too_long', 'Server detail', { max: '1024' }, '1024'],
    ['instruction_project_missing', 'Server detail', {}, null],
    ['instruction_project_read_failed', 'Server detail', {}, null],
    ['instruction_tools_human_only', 'Server detail', {}, null],
    ['instruction_skill_origin_failed', 'Server detail', {}, null],
    ['instruction_workflows_failed', 'Server detail', {}, null],
    ['instruction_delete_failed', 'Server detail', {}, null],
    ['instruction_history_failed', 'Server detail', {}, null],
    ['instruction_restore_failed', 'Server detail', {}, null],
    ['instruction_unlink_failed', 'Server detail', {}, null],
    ['quick_name_invalid', 'Server detail', { max: '200' }, '200'],
    ['quick_prompt_empty', 'Server detail', {}, null],
    ['quick_batch_size', 'Server detail', { max: '50' }, '50'],
    ['quick_compare_size', 'Server detail', { max: '50' }, '50'],
    ['quick_batch_name', 'Server detail', {}, null],
    ['quick_compare_prompt', 'Server detail', {}, null],
    ['quick_batch_project', 'Server detail', {}, null],
    ['quick_batch_workspace', 'Server detail', {}, null],
    ['quick_launch_approval', 'Server detail', {}, null],
    ['quick_launch_key', 'Server detail', {}, null],
    ['quick_launch_variables', 'Server detail', {}, null],
    ['quick_launch_failed', 'Server detail', {}, null],
    ['quick_isolated_check', 'Server detail', {}, null],
    ['quick_variables_invalid', 'Server detail', {}, null],
    ['quick_skills_invalid', 'Server detail', {}, null],
    ['quick_directives_invalid', 'Server detail', {}, null],
    ['quick_model_invalid', 'Server detail', { max: '256' }, '256'],
    ['quick_connection_invalid', 'Server detail', {}, null],
    ['quick_save_failed', 'Server detail', {}, null],
    ['quick_missing', 'Server detail', {}, null],
    ['quick_read_failed', 'Server detail', {}, null],
    ['quick_delete_failed', 'Server detail', {}, null],
    ['quick_current_version', 'Server detail', { version: '17' }, '17'],
    ['quick_import_invalid', 'Server detail', {}, null],
    ['quick_api_load_failed', 'Server detail', {}, null],
    ['quick_api_plugin', 'Server detail', {}, null],
    ['quick_api_connection', 'Server detail', {}, null],
    ['quick_api_endpoint', 'Server detail', {}, null],
    ['quick_api_run_failed', 'Server detail', {}, null],
    ['quick_api_variables_failed', 'Server detail', {}, null],
    ['media_prompt', 'Server detail', {}, null],
    ['media_duration', 'Server detail', { max: '15' }, '15'],
    ['media_resolution', 'Server detail', { choices: '480p, 720p' }, '480p'],
    ['media_connection', 'Server detail', {}, null],
    ['media_connection_read', 'Server detail', {}, null],
    ['media_model_changed', 'Server detail', {}, null],
    ['media_references', 'Server detail', {}, null],
    ['media_options', 'Server detail', {}, null],
    ['media_request_key', 'Server detail', {}, null],
    ['media_queue_failed', 'Server detail', {}, null],
    ['media_job_missing', 'Server detail', {}, null],
    ['media_job_read', 'Server detail', {}, null],
    ['media_estimate', 'Server detail', {}, null],
    ['asset_missing', 'Server detail', {}, null],
    ['asset_invalid', 'Server detail', {}, null],
    ['asset_too_large', 'Server detail', { limit: '250' }, '250'],
    ['asset_space_full', 'Server detail', { used: '41', limit: '250' }, '250'],
    ['asset_disk_full', 'Server detail', { free: '2000' }, '2000'],
    ['asset_read_only', 'Server detail', {}, null],
    ['asset_person_only', 'Server detail', {}, null],
    ['asset_failed', 'Server detail', {}, null],
    ['doc_file_read', 'Server detail', {}, null],
    ['source_path', 'Server detail', {}, null],
    ['source_folder', 'Server detail', {}, null],
    ['source_exclusion_limit', 'Server detail', { max: '17' }, '17'],
    ['source_exclusion_path', 'Server detail', {}, null],
    ['source_exclusion_save', 'Server detail', {}, null],
    ['source_file_read', 'Server detail', {}, null],
    ['source_search_limit', 'Server detail', { max: '17' }, '17'],
    ['learning_read', 'Server detail', {}, null],
    ['learning_missing', 'Server detail', {}, null],
    ['learning_not_pending', 'Server detail', {}, null],
    ['learning_evidence', 'Server detail', {}, null],
    ['learning_document', 'Server detail', {}, null],
    ['learning_fact', 'Server detail', {}, null],
    ['learning_preference', 'Server detail', {}, null],
    ['learning_project', 'Server detail', {}, null],
    ['learning_update', 'Server detail', {}, null],
    ['learning_promote', 'Server detail', {}, null],
    ['learning_reload', 'Server detail', {}, null],
    ['bundle_model', 'Server detail', {}, null],
    ['bundle_id', 'Server detail', {}, null],
    ['bundle_duplicate', 'Server detail', {}, null],
    ['bundle_api_name', 'Server detail', {}, null],
    ['bundle_base_url', 'Server detail', {}, null],
    ['bundle_api', 'Server detail', {}, null],
    ['bundle_structure', 'Server detail', {}, null],
    ['bundle_reference', 'Server detail', {}, null],
    ['bundle_definition', 'Server detail', {}, null],
    ['bundle_save', 'Server detail', {}, null],
    ['contact_read', 'Server detail', {}, null],
    ['contact_offer', 'Server detail', {}, null],
    ['contact_repair', 'Server detail', {}, null],
    ['contact_connect', 'Server detail', {}, null],
    ['contact_save', 'Server detail', {}, null],
    ['contact_restore', 'Server detail', {}, null],
    ['contact_chat', 'Server detail', {}, null],
    ['contact_delete', 'Server detail', {}, null],
    ['contact_ping', 'Server detail', {}, null],
    ['contact_address', 'Server detail', {}, null],
    ['audit_read', 'Server detail', {}, null],
    ['audit_busy', 'Server detail', {}, null],
    ['audit_disputes', 'Server detail', {}, null],
    ['audit_repository', 'Server detail', {}, null],
    ['audit_no_run', 'Server detail', {}, null],
    ['audit_incomplete', 'Server detail', {}, null],
    ['audit_agent_busy', 'Server detail', {}, null],
    ['audit_wrong_project', 'Server detail', {}, null],
    ['audit_no_discussion', 'Server detail', {}, null],
    ['audit_discussion_pending', 'Server detail', {}, null],
    ['audit_validation', 'Server detail', {}, null],
    ['audit_bootstrap', 'Server detail', {}, null],
    ['audit_evidence', 'Server detail', {}, null],
    ['audit_confirmation', 'Server detail', {}, null],
    ['audit_attest', 'Server detail', {}, null],
    ['audit_restore', 'Server detail', {}, null],
    ['audit_checkout', 'Server detail', {}, null],
    ['audit_context', 'Server detail', {}, null],
    ['audit_baseline', 'Server detail', {}, null],
    ['audit_human', 'Server detail', {}, null],
    ['audit_latest', 'Server detail', {}, null],
    ['audit_interrupted', 'Server detail', {}, null],
    ['audit_kind', 'Server detail', {}, null],
    ['audit_step_missing', 'Server detail', { step: '17' }, '17'],
    ['audit_step_done', 'Server detail', { step: '17' }, '17'],
    ['audit_target_missing', 'Server detail', { target: '17' }, '17'],
    ['audit_template', 'Server detail', { target: '17' }, '17'],
    ['audit_target_read', 'Server detail', {}, null],
    ['audit_override', 'Server detail', {}, null],
    ['audit_accept', 'Server detail', {}, null],
    ['docker_list', 'Server detail', {}, null],
    ['docker_root', 'Server detail', {}, null],
    ['docker_compose', 'Server detail', {}, null],
    ['docker_services', 'Server detail', {}, null],
    ['docker_service', 'Server detail', { service: '17' }, '17'],
    ['docker_logs', 'Server detail', {}, null],
    ['docker_socket', 'Server detail', {}, null],
    ['docker_action', 'Server detail', {}, null],
    ['compare_create', 'Server detail', {}, null],
    ['compare_read', 'Server detail', {}, null],
    ['compare_score', 'Server detail', {}, null],
    ['compare_prompts', 'Server detail', {}, null],
    ['compare_user_prompt', 'Server detail', {}, null],
    ['compare_answers', 'Server detail', {}, null],
    ['compare_connection', 'Server detail', {}, null],
    ['compare_judge', 'Server detail', {}, null],
    ['compare_improve', 'Server detail', {}, null],
    ['seed_read', 'Server detail', {}, null],
    ['seed_paths', 'Server detail', {}, null],
    ['seed_check', 'Server detail', {}, null],
    ['seed_save', 'Server detail', {}, null],
    ['seed_reload', 'Server detail', {}, null],
    ['seed_candidates', 'Server detail', {}, null],
    ['audit_docs_root', 'Server detail', {}, null],
    ['audit_cleanup', 'Server detail', {}, null],
    ['audit_drift', 'Server detail', {}, null],
    ['audit_acknowledge_human', 'Server detail', {}, null],
    ['audit_acknowledge', 'Server detail', {}, null],
    ['debt_read', 'Server detail', {}, null],
    ['debt_decision', 'Server detail', {}, null],
    ['debt_task', 'Server detail', {}, null],
    ['debt_chat', 'Server detail', {}, null],
    ['debt_agents', 'Server detail', {}, null],
    ['comfy_list', 'Server detail', {}, null],
    ['comfy_slot', 'Server detail', {}, null],
    ['comfy_save', 'Server detail', {}, null],
    ['comfy_address', 'Server detail', {}, null],
    ['comfy_denoise', 'Server detail', {}, null],
    ['comfy_steps', 'Server detail', {}, null],
    ['comfy_guidance', 'Server detail', {}, null],
    ['comfy_family', 'Server detail', {}, null],
    ['catalog_read', 'Server detail', {}, null],
    ['catalog_refresh', 'Server detail', {}, null],
    ['catalog_saved', 'Server detail', {}, null],
    ['catalog_deleted', 'Server detail', {}, null],
    ['user_file_read', 'Server detail', {}, null],
    ['user_file_name', 'Server detail', {}, null],
    ['user_file_missing', 'Server detail', {}, null],
    ['user_file_size', 'Server detail', {}, null],
    ['user_file_write', 'Server detail', {}, null],
    ['user_file_delete', 'Server detail', {}, null],
    ['media_reference_range', 'Server detail', {}, null],
    ['media_reference_changed', 'Server detail', {}, null],
    ['media_reference_maximum', 'Server detail', { max: '17' }, '17'],
    ['media_reference_save', 'Server detail', {}, null],
    ['shared_run_read', 'Server detail', {}, null],
    ['shared_run_missing', 'Server detail', {}, null],
    ['shared_outcome', 'Server detail', {}, null],
    ['briefing_save', 'Server detail', {}, null],
    ['briefing_start', 'Server detail', {}, null],
    ['briefing_defaults', 'Server detail', {}, null],
    ['briefing_rules', 'Server detail', {}, null],
    ['discussion_action_read', 'Server detail', {}, null],
    ['discussion_action_missing', 'Server detail', {}, null],
    ['discussion_action_cancel', 'Server detail', {}, null],
    ['discussion_action_agents', 'Server detail', {}, null],
    ['discussion_action_launch', 'Server detail', {}, null],
    ['preview_empty', 'Server detail', {}, null],
    ['preview_variables', 'Server detail', {}, null],
    ['preview_failed', 'Server detail', {}, null],
    ['preview_missing', 'Server detail', {}, null],
    ['preview_read', 'Server detail', {}, null],
    ['dependency_scan', 'Server detail', {}, null],
    ['dependency_interval', 'Server detail', {}, null],
    ['dependency_save', 'Server detail', {}, null],
    ['docs_migrate', 'Server detail', {}, null],
    ['resource_publish', 'Server detail', {}, null],
    ['resource_values_to_choose', 'Server detail', {}, null],
    ['resource_align_human', 'Server detail', {}, null],
    ['resource_import', 'Server detail', {}, null],
    ['resource_approve', 'Server detail', {}, null],
    ['resource_skill_use', 'Server detail', {}, null],
    ['resource_skill_copy', 'Server detail', {}, null],
    ['audit_cancel_pending', 'Server detail', {}, null],
    ['audit_cancel_files', 'Server detail', {}, null],
    ['tour_discussion', 'Server detail', {}, null],
    ['discussion_imports', 'Server detail', {}, null],
    ['discussion_import_file', 'Server detail', {}, null],
    ['discussion_import', 'Server detail', {}, null],
    ['ollama_catalog', 'Server detail', {}, null],
    ['ollama_model', 'Server detail', {}, null],
    ['ollama_name_limit', 'Server detail', { max: '17' }, '17'],
    ['ollama_context_min', 'Server detail', { min: '17' }, '17'],
    ['ollama_context_max', 'Server detail', { max: '17' }, '17'],
    ['ollama_context_save', 'Server detail', {}, null],
    ['desktop_port_read', 'Server detail', {}, null],
    ['desktop_port_range', 'Server detail', { min: '17', max: '65535' }, '17'],
    ['desktop_port_save', 'Server detail', {}, null],
    ['desktop_port_reload', 'Server detail', {}, null],
    ['question_read', 'Server detail', {}, null],
    ['question_answer', 'Server detail', {}, null],
    ['question_decline', 'Server detail', {}, null],
    ['question_comment', 'Server detail', {}, null],
    ['doc_export_unavailable', 'Server detail', {}, null],
    ['doc_export', 'Server detail', {}, null],
    ['api_log_read', 'Server detail', {}, null],
    ['api_log_mask', 'Server detail', {}, null],
    ['api_log_purge', 'Server detail', {}, null],
    ['assistant_read', 'Server detail', {}, null],
    ['assistant_update', 'Server detail', {}, null],
    ['provenance_read', 'Server detail', {}, null],
    ['provenance_confirm', 'Server detail', {}, null],
    ['revalidation_plan', 'Server detail', {}, null],
    ['audit_validate_docs', 'Server detail', {}, null],
    ['audit_proof_save', 'Server detail', {}, null],
    ['fallback_read', 'Server detail', {}, null],
    ['fallback_chain', 'Server detail', {}, null],
    ['fallback_save', 'Server detail', {}, null],
    ['monitor_selection', 'Server detail', {}, null],
    ['monitor_read', 'Server detail', {}, null],
    ['disk_read', 'Server detail', {}, null],
    ['backup_confirm', 'Server detail', {}, null],
    ['backup_memory', 'Server detail', {}, null],
    ['disk_purge', 'Server detail', {}, null],
    ['credential_revoke', 'Server detail', {}, null],
    ['credential_rotate', 'Server detail', {}, null],
    ['credential_read', 'Server detail', {}, null],
    ['credential_proof', 'Server detail', {}, null],
    ['template_install', 'Server detail', {}, null],
    ['template_plan', 'Server detail', {}, null],
    ['template_reinstall', 'Server detail', {}, null],
    ['skill_scan_read', 'Server detail', {}, null],
    ['skill_scan_incomplete', 'Server detail', {}, null],
    ['workflow_step_fields', 'Server detail', {}, null],
    ['agent_toggle', 'Server detail', {}, null],
    ['artifact_preview', 'Server detail', {}, null],
    ['artifact_origin', 'Server detail', {}, null],
    ['artifact_import', 'Server detail', {}, null],
    ['briefing_document', 'Server detail', {}, null],
    ['discussion_info', 'Server detail', {}, null],
    ['weight_empty', 'Server detail', {}, null],
    ['weight_limit', 'Server detail', { max: '17' }, '17'],
    ['weight_read', 'Server detail', {}, null],
    ['nvidia_models', 'Server detail', {}, null],
    ['nvidia_model', 'Server detail', {}, null],
    ['nvidia_key', 'Server detail', {}, null],
    ['provider_quota', 'Server detail', {}, null],
    ['worker_catalog', 'Server detail', {}, null],
    ['worker_reassign', 'Server detail', {}, null],
    ['agent_files_save', 'Server detail', {}, null],
    ['agent_files_cleanup', 'Server detail', {}, null],
    ['commit_policy_read', 'Server detail', {}, null],
    ['unlock_invalid', 'Server detail', {}, null],
    ['preferences_read', 'Server detail', {}, null],
    ['preferences_invalid', 'Server detail', {}, null],
    ['preferences_save', 'Server detail', {}, null],
    ['activity_read', 'Server detail', {}, null],
    ['debt_tasks', 'Server detail', {}, null],
    ['telemetry_coverage', 'Server detail', {}, null],
    ['token_cost', 'Server detail', {}, null],
    ['default_todo_read', 'Server detail', {}, null],
    ['default_todo_install', 'Server detail', {}, null],
    ['plugin_preview', 'Server detail', {}, null],
    ['plugin_import_secret', 'Server detail', {}, null],
    ['validation_access_save', 'Server detail', {}, null],
    ['rtk_missing', 'Server detail', {}, null],
    ['artifact_export', 'Server detail', {}, null],
    ['audit_estimate_read', 'Server detail', {}, null],
    ['discovery_connection', 'Server detail', {}, null],
    ['important_read', 'Server detail', {}, null],
    ['clip_order_read', 'Server detail', {}, null],
    ['github_connection', 'Server detail', {}, null],
    ['skill_migration', 'Server detail', {}, null],
    ['template_merge', 'Server detail', {}, null],
    ['usage_read', 'Server detail', {}, null],
    ['quick_exec_command_invalid', 'Server detail', {}, null],
    ['quick_exec_args_invalid', 'Server detail', { max: '200' }, '200'],
    ['quick_exec_timeout_invalid', 'Server detail', { max: '200' }, '200'],
    ['quick_exec_unsafe', 'Server detail', {}, null],
    ['quick_exec_project', 'Server detail', {}, null],
    ['quick_exec_approval', 'Server detail', {}, null],
    ['quick_exec_load_failed', 'Server detail', {}, null],
    ['quick_exec_run_failed', 'Server detail', {}, null],
    ['quick_exec_variables_failed', 'Server detail', {}, null],
    ['quick_exec_human_only', 'Server detail', {}, null],
    ['quick_exec_decision_failed', 'Server detail', {}, null],
    ['quick_exec_changed', 'Server detail', {}, null],
    ['quick_exec_stale', 'Server detail', {}, null],
    ['quick_exec_not_waiting', 'Server detail', {}, null],
    ['quick_exec_batch_empty', 'Server detail', {}, null],
    ['quick_exec_batch_size', 'Server detail', { requested: '207', max: '200' }, '207'],
    ['quick_exec_batch_duplicate', 'Server detail', {}, null],
    ['changed_meanwhile', 'Server detail', {}, null],
  ];

  it.each(createRefusals)('words %s in every language, with its value', (code, english, params, shows) => {
    const error = new ApiRequestError(english, code, { error_params: params });
    for (const locale of [en, fr, es, zh] as Record<string, string>[]) {
      const tl = (key: string, ...args: (string | number)[]) =>
        args.reduce<string>((text, arg, index) => text.split(`{${index}}`).join(String(arg)), locale[key] ?? key);
      const shown = localizedRefusal(error, tl);
      expect(shown).not.toBe(english);
      expect(shown).not.toMatch(/^refusal\.|\{\d\}/);
      if (shows) expect(shown).toContain(shows);
    }
    expect(localizedRefusal(error, t)).toBe(
      t(Object.keys(dict).find(key => key === `refusal.${code.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase())}`) ?? '', ...Object.values(params)),
    );
  });

  it.each([
    ['setup_import', 'refusal.setupImport', 'Import aborted, nothing was changed: project unavailable'],
    ['setup_archive', 'refusal.setupArchive', 'data.json exceeds the 512-byte decompressed limit'],
  ] as const)('keeps the original cause of %s below the translated message', (code, key, detail) => {
    const error = new ApiRequestError(detail, code, { error: detail });
    for (const locale of [en, fr, es, zh] as Record<string, string>[]) {
      expect(localizedRefusal(error, k => locale[k] ?? k)).toBe(`${locale[key]}\n${detail}`);
    }
  });

  it('names the refused step and keeps the offending program in a notification', () => {
    const raw = 'Step Exec “Build” — Binary `cargo` is missing from the workflow allowlist. Allowed binaries [git].';
    const error = new ApiRequestError(raw, 'workflow_command', { error: raw, error_params: { step: 'Build' } });
    for (const locale of [en, fr, es, zh] as Record<string, string>[]) {
      const translate = (key: string, ...args: (string | number)[]) =>
        args.reduce<string>((text, arg, index) => text.split(`{${index}}`).join(String(arg)), locale[key] ?? key);
      const shown = localizedRefusal(error, translate);
      expect(shown).toContain('Build');
      expect(shown).toContain(locale['refusal.workflowCommand']);
      expect(shown.split(raw)).toHaveLength(2);
    }
    const other = new ApiRequestError(raw, 'workflow_read_failed', { error: raw });
    expect(localizedRefusal(other, t)).not.toContain(raw);
  });

  it('interprets shared lookup and validation codes only in the relevant run action', () => {
    const missing = new ApiRequestError('Run not found', 'not_found');
    const target = new ApiRequestError('Invalid target', 'validation', { error_params: { target: 'Review' } });
    const failed = new ApiRequestError('DB error', 'internal');
    for (const locale of [en, fr, es, zh] as Record<string, string>[]) {
      const translate = (key: string, value?: string | number) => locale[key]?.replace('{0}', String(value)) ?? key;
      expect(runActionRefusal('choices', failed, translate)).toBe(locale['refusal.runGateChoices']);
      expect(runActionRefusal('decision', failed, translate)).toBe(locale['refusal.runGateSave']);
      expect(runActionRefusal('decision', target, translate)).toContain('Review');
      expect(runActionRefusal('resume', target, translate)).toBe(locale['refusal.runResumeRequest']);
      expect(runActionRefusal('resume', missing, translate)).toBe(locale['refusal.runActionMissing']);
      expect(runActionRefusal('resume', new ApiRequestError('busy', 'conflict'), translate))
        .toBe(locale['refusal.runResumeFailed']);
      expect(localizedRefusal(target, translate)).toBe('Invalid target');
      expect(localizedRefusal(missing, translate)).toBe('Run not found');
    }
  });

  it('names the branch that keeps the commits of a run whose worktree is gone', () => {
    const gone = new ApiRequestError('Server detail', 'run_resume_worktree_gone', { error_params: { path: '/w/run', branches: 'kronn/run-1' } });
    for (const locale of [en, fr, es, zh] as Record<string, string>[]) {
      const translate = (key: string, ...args: (string | number)[]) => args.reduce<string>((text, value, i) => text.replace(`{${i}}`, String(value)), locale[key] ?? key);
      expect(runActionRefusal('resume', gone, translate)).toMatch(/\/w\/run.*kronn\/run-1/s);
    }
  });

  it('keeps the server sentence for a code it does not know', () => {
    const other = new ApiRequestError('Batch run not found', 'not_found', {});
    expect(localizedRefusal(other, t)).toBe('Batch run not found');
    expect(localizedRefusal(new ApiRequestError('toString', 'toString', {}), t)).toBe('toString');
  });
});

// KT-2369 — the contact and shared-room refusals the server codes: worded in
// every language, never the server's English.
describe('contact and shared-room refusals (KT-2369)', () => {
  const coded: [string, string, Record<string, string>][] = [
    ['contact_plain_address', 'A plain kronn: address is only dialled on this machine', { address: '192.168.1.20:3140' }],
    ['room_not_shared', 'The host did not share this discussion with you', {}],
    ['message_origin_unknown', 'This message of a shared discussion predates Kronn 0.15.4', {}],
    ['give_back_unproven', 'This contact has not connected from its own address yet', {}],
    ['give_back_nothing', 'No discussion to give back to this contact', {}],
    // KT-2410 — « Chat » with no chat yet, for a contact that is not accepted.
    ['contact_not_found', 'Contact not found', {}],
    ['contact_needs_repair', 'This contact refuses the connection: re-pair it, then open the chat again', { contact: 'Bob' }],
    ['contact_not_accepted', 'A chat opens with an accepted contact only', { contact: 'Bob' }],
  ];

  it.each(coded)('words %s in every language', (code, english, params) => {
    const error = new ApiRequestError(english, code, { error: english, error_code: code, error_params: params });
    for (const locale of [en, fr, es, zh] as Record<string, string>[]) {
      const tl = (key: string, ...args: (string | number)[]) =>
        args.reduce<string>((text, arg, index) => text.split(`{${index}}`).join(String(arg)), locale[key] ?? key);
      const shown = localizedRefusal(error, tl);
      expect(shown).not.toBe(english);
      expect(shown).not.toMatch(/^refusal\./);
      expect(shown).not.toMatch(/\{\d\}/);
      if (params['address']) expect(shown).toContain(params['address']);
      if (params['contact']) expect(shown).toContain(params['contact']);
    }
  });

  it('words a coded refusal for a caller with no translate function, in the stored language', () => {
    const error = new ApiRequestError('…', 'message_origin_unknown', { error_code: 'message_origin_unknown' });
    expect(storedLocaleRefusal(error)).not.toMatch(/^refusal\./);
    expect(Object.values({ en, fr, es, zh }).map(dict => (dict as Record<string, string>)['refusal.messageOriginUnknown']))
      .toContain(storedLocaleRefusal(error));
  });
});
