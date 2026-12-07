import { describe, it, expect } from 'vitest';
import { localizedRefusal, userError } from '../userError';
import { ApiRequestError } from '../apiRequestError';
import en from '../i18n/locales/en';
import es from '../i18n/locales/es';
import fr from '../i18n/locales/fr';
import zh from '../i18n/locales/zh';

describe('userError', () => {
  describe('passes backend ApiResponse strings through', () => {
    it('keeps a long inline-code refusal whole, fix included', () => {
      const refusal = 'Quick Exec « Ticket » : le script inline de `python3` interpole `{{ticket}}` — '
        + 'dans du code, une valeur peut toujours être exécutée (heredoc, eval, guillemets), même filtrée par `|sh`. '
        + 'passe la valeur en argument séparé après le script… Arguments proposés : ["-c","import sys\\nprint(sys.argv[1])","{{ticket}}"]';
      expect(userError(new Error(refusal))).toBe(refusal);
      expect(userError(refusal.replace('Quick Exec', 'Step Exec'))).toBe(refusal.replace('Quick Exec', 'Step Exec'));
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
      if (params.child) expect(shown).toContain('Fiche mug');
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

  it('keeps the server sentence for a code it does not know', () => {
    const other = new ApiRequestError('Batch run not found', 'not_found', {});
    expect(localizedRefusal(other, t)).toBe('Batch run not found');
    expect(localizedRefusal(new ApiRequestError('toString', 'toString', {}), t)).toBe('toString');
  });
});
