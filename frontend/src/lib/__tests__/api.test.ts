import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

// We mock `fetch` globally to test the internal `api()` function behavior.
beforeEach(async () => {
  vi.stubGlobal('fetch', vi.fn());
  // The base address is module state: a spec that points it somewhere must not
  // decide the URLs the next one expects.
  const { setApiBase } = await import('../api');
  setApiBase('');
});

afterEach(() => {
  vi.restoreAllMocks();
});

function mockFetchResponse(data: unknown, success = true, status = 200) {
  (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
    status,
    headers: {
      get: (name: string) => name === 'content-type' ? 'application/json' : null,
    },
    json: () => Promise.resolve({ success, data, error: success ? null : (data as string) }),
  });
}

function mockFetchError(error: string, status = 400) {
  (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
    status,
    headers: {
      get: (name: string) => name === 'content-type' ? 'application/json' : null,
    },
    json: () => Promise.resolve({ success: false, data: null, error }),
  });
}

function mockFetchHtml(status = 502) {
  (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
    status,
    headers: {
      get: (name: string) => name === 'content-type' ? 'text/html' : null,
    },
    text: () => Promise.resolve('<html>Bad Gateway</html>'),
  });
}

describe('api module', () => {
  async function getApi() {
    const mod = await import('../api');
    return mod;
  }

  it('omits the body and cancellation signal on an ordinary monitor request', async () => {
    const { discussions, setApiBase } = await getApi();
    setApiBase('');
    mockFetchResponse([]);
    await discussions.monitor(['a']);
    const init = vi.mocked(fetch).mock.calls[0]?.[1];
    expect(init).toMatchObject({ method: 'GET' });
    expect(init).not.toHaveProperty('body');
    expect(init).not.toHaveProperty('signal');
  });

  it('reads a bounded discussion monitor batch with GET and forwards cancellation', async () => {
    const { discussions, setApiBase } = await getApi();
    setApiBase(''); mockFetchResponse([]);
    const request = new AbortController();
    await discussions.monitor(['a/b', 'c'], request.signal);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledWith('/api/discussions/monitor?ids=a%2Fb%2Cc', expect.objectContaining({ method: 'GET', signal: request.signal }));
    expect(vi.mocked(fetch).mock.calls[0]?.[1]).not.toHaveProperty('body');
  });

  // ─── setApiBase / getApiBase ─────────────────────────────────────────

  describe('setApiBase / getApiBase', () => {
    it('sets and gets the API base URL', async () => {
      const { setApiBase, getApiBase } = await getApi();
      setApiBase('http://localhost:3000');
      expect(getApiBase()).toBe('http://localhost:3000');
    });

    it('strips trailing slash', async () => {
      const { setApiBase, getApiBase } = await getApi();
      setApiBase('http://localhost:3000/');
      expect(getApiBase()).toBe('http://localhost:3000');
    });

    it('returns empty string by default', async () => {
      const { setApiBase, getApiBase } = await getApi();
      setApiBase('');
      expect(getApiBase()).toBe('');
    });
  });

  // ─── Structure tests ──────────────────────────────────────────────────

  describe('API structure', () => {
    it('exports all expected namespaces', async () => {
      const api = await getApi();
      expect(api.setup).toBeDefined();
      expect(api.config).toBeDefined();
      expect(api.projects).toBeDefined();
      expect(api.agents).toBeDefined();
      expect(api.mcps).toBeDefined();
      expect(api.discussions).toBeDefined();
      expect(api.planning).toBeDefined();
      expect(api.workflows).toBeDefined();
      expect(api.skills).toBeDefined();
      expect(api.stats).toBeDefined();
      expect(api.profiles).toBeDefined();
      expect(api.directives).toBeDefined();
    });

    it('projects has briefing methods', async () => {
      const { projects } = await getApi();
      expect(typeof (projects as Record<string, unknown>)['startBriefing']).toBe('function');
      expect(typeof (projects as Record<string, unknown>)['getBriefing']).toBe('function');
      expect(typeof (projects as Record<string, unknown>)['setBriefing']).toBe('function');
    });

    it('projects has checkDrift method', async () => {
      const { projects } = await getApi();
      expect(typeof (projects as Record<string, unknown>)['checkDrift']).toBe('function');
    });

    it('projects has expected methods', async () => {
      const { projects } = await getApi();
      const expected = [
        'list', 'get', 'scan', 'create', 'bootstrap', 'delete', 'clone',
        'discoverRepos', 'installTemplate', 'auditInfo',
        'fullAuditStream', 'validateAudit', 'markBootstrapped', 'cancelAudit',
        'setDefaultSkills', 'setDefaultProfile',
        'listAiFiles', 'readAiFile', 'searchAiFiles',
        'gitStatus', 'gitDiff', 'gitCreateBranch', 'gitCommit', 'gitPush',
        'exec',
      ];
      for (const method of expected) {
        expect(typeof (projects as Record<string, unknown>)[method]).toBe('function');
      }
    });

    it('workflows has expected methods', async () => {
      const { workflows } = await getApi();
      const expected = ['list', 'get', 'create', 'update', 'delete', 'trigger', 'triggerStream', 'listRuns', 'countRuns', 'getRun', 'deleteRun', 'deleteAllRuns'];
      for (const method of expected) {
        expect(typeof (workflows as Record<string, unknown>)[method]).toBe('function');
      }
    });

    it('discussions has expected methods', async () => {
      const { discussions } = await getApi();
      const expected = ['list', 'get', 'create', 'delete', 'update', '_streamSSE', 'sendMessageStream', 'reviseMessageStream', 'runAgent', 'orchestrate', 'deleteMessage'];
      for (const method of expected) {
        expect(typeof (discussions as Record<string, unknown>)[method]).toBe('function');
      }
    });

    it('config has expected methods', async () => {
      const { config } = await getApi();
      const expected = ['getTokens', 'saveApiKey', 'deleteApiKey', 'activateApiKey', 'syncAgentTokens', 'discoverKeys', 'getLanguage', 'saveLanguage', 'getScanPaths', 'setScanPaths', 'dbInfo', 'exportData', 'importData', 'getServerConfig', 'setServerConfig', 'regenerateAuthToken'];
      for (const method of expected) {
        expect(typeof (config as Record<string, unknown>)[method]).toBe('function');
      }
    });
  });

  // ─── Error handling ───────────────────────────────────────────────────

  describe('error handling', () => {
    it('throws on API error response with message', async () => {
      mockFetchError('Project not found');
      const { projects } = await getApi();
      await expect(projects.get('nonexistent')).rejects.toThrow('Project not found');
    });

    it('throws on non-JSON response (e.g. 502 gateway)', async () => {
      mockFetchHtml(502);
      const { projects } = await getApi();
      await expect(projects.list()).rejects.toThrow('Server error (HTTP 502)');
    });

    // 0.8.5 — Axum returns 422 + Content-Type text/plain when the JSON
    // extractor fails to deserialize the request body. The body holds
    // the actual reason ("missing field `agent`"). Pre-fix we threw
    // away that body and the QP-Improver agent on the JIRA helper had
    // no clue what to fix → went in circles.
    it('surfaces the body in the error message when Content-Type is not JSON', async () => {
      (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
        status: 422,
        headers: {
          get: (name: string) => name === 'content-type' ? 'text/plain' : null,
        },
        text: () => Promise.resolve('Failed to deserialize the JSON body: missing field `agent` at line 1 column 234'),
      });
      const { projects } = await getApi();
      await expect(projects.list()).rejects.toThrow(/missing field `agent`/);
    });

    it('truncates non-JSON error bodies to 500 chars', async () => {
      const huge = 'X'.repeat(2000);
      (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
        status: 500,
        headers: {
          get: (name: string) => name === 'content-type' ? 'text/html' : null,
        },
        text: () => Promise.resolve(huge),
      });
      const { projects } = await getApi();
      try {
        await projects.list();
        throw new Error('expected throw');
      } catch (e) {
        const msg = (e as Error).message;
        expect(msg).toContain('Server error (HTTP 500) — ');
        // 500-char body + "Server error (HTTP 500) — " prefix
        expect(msg.length).toBeLessThanOrEqual(540);
      }
    });

    it('omits the body suffix when the response body is empty', async () => {
      (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
        status: 502,
        headers: {
          get: (name: string) => name === 'content-type' ? 'text/html' : null,
        },
        text: () => Promise.resolve(''),
      });
      const { projects } = await getApi();
      await expect(projects.list()).rejects.toThrow(/^Server error \(HTTP 502\)$/);
    });

    it('omits the body suffix when text() throws (defensive)', async () => {
      (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
        status: 502,
        headers: {
          get: (name: string) => name === 'content-type' ? 'text/html' : null,
        },
        text: () => Promise.reject(new Error('stream error')),
      });
      const { projects } = await getApi();
      await expect(projects.list()).rejects.toThrow(/^Server error \(HTTP 502\)$/);
    });

    it('throws "Unknown API error" when error field is null', async () => {
      (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
        status: 500,
        headers: {
          get: (name: string) => name === 'content-type' ? 'application/json' : null,
        },
        json: () => Promise.resolve({ success: false, data: null, error: null }),
      });
      const { projects } = await getApi();
      await expect(projects.list()).rejects.toThrow('Unknown API error');
    });

    it('throws on network failure', async () => {
      (globalThis.fetch as ReturnType<typeof vi.fn>).mockRejectedValue(new TypeError('Failed to fetch'));
      const { projects } = await getApi();
      await expect(projects.list()).rejects.toThrow('Failed to fetch');
    });
  });

  // ─── Auth token management ────────────────────────────────────────────

  describe('auth token', () => {
    it('setAuthToken and getAuthToken work together', async () => {
      const { setAuthToken, getAuthToken } = await getApi();
      setAuthToken('test-token-123');
      expect(getAuthToken()).toBe('test-token-123');
      setAuthToken(null);
      expect(getAuthToken()).toBeNull();
    });

    it('authHeaders returns empty when no token set', async () => {
      const { authHeaders, setAuthToken } = await getApi();
      setAuthToken(null);
      expect(authHeaders()).toEqual({});
    });

    it('authHeaders includes Bearer token when set', async () => {
      const { authHeaders, setAuthToken } = await getApi();
      setAuthToken('my-token');
      expect(authHeaders()).toEqual({ Authorization: 'Bearer my-token' });
      setAuthToken(null); // cleanup
    });
  });

  // ─── Git API (simplified) ────────────────────────────────────────────

  describe('git API', () => {
    it('gitStatus returns parsed response', async () => {
      mockFetchResponse({ branch: 'main', default_branch: 'main', is_default_branch: true, files: [], ahead: 0, behind: 0 });
      const { projects } = await getApi();
      const result = await projects.gitStatus('proj-1');
      expect(result.branch).toBe('main');
      expect(result.files).toEqual([]);
    });

    it('gitDiff encodes path in URL', async () => {
      mockFetchResponse({ path: 'src/main.rs', diff: '+added line' });
      const { projects } = await getApi();
      await projects.gitDiff('proj-1', 'src/main.rs');
      expect(globalThis.fetch).toHaveBeenCalledWith(
        '/api/projects/proj-1/git-diff?path=src%2Fmain.rs',
        expect.objectContaining({ method: 'GET' }),
      );
    });

    it('repositoryResourceComparison asks for one resource by kind and id, encoded', async () => {
      mockFetchResponse({ file_diffs: [], field_diff: [] });
      const { projects } = await getApi();
      await projects.repositoryResourceComparison('proj-1', 'quick_exec', 'repository:quick_exec:a b');
      expect(globalThis.fetch).toHaveBeenCalledWith(
        '/api/projects/proj-1/repository-resources/comparison?kind=quick_exec&id=repository%3Aquick_exec%3Aa%20b',
        expect.objectContaining({ method: 'GET' }),
      );
    });

    it('usedSkills lists them for every project, and usedSkillFile reads one SKILL.md by path, encoded', async () => {
      mockFetchResponse([]);
      const { projects } = await getApi();
      await projects.usedSkills();
      expect(globalThis.fetch).toHaveBeenCalledWith(
        '/api/projects/used-skills',
        expect.objectContaining({ method: 'GET' }),
      );
      mockFetchResponse({ relative_path: '.agents/skills/a b/SKILL.md', content: '# Skill', truncated: false });
      await projects.usedSkillFile('proj-1', '.agents/skills/a b/SKILL.md');
      expect(globalThis.fetch).toHaveBeenLastCalledWith(
        '/api/projects/proj-1/repository-resources/skills/content?relative_path=.agents%2Fskills%2Fa%20b%2FSKILL.md',
        expect.objectContaining({ method: 'GET' }),
      );
    });

    it('gitCommit sends files and message', async () => {
      mockFetchResponse({ hash: 'abc1234', message: 'fix bug' });
      const { projects } = await getApi();
      const result = await projects.gitCommit('proj-1', { files: ['src/main.rs'], message: 'fix bug' });
      expect(result.hash).toBe('abc1234');
    });
  });

  describe('planning API', () => {
    it('encodes compact list filters without unrelated fields', async () => {
      mockFetchResponse({ items: [], next_cursor: null });
      const { planning } = await getApi();
      await planning.list({
        search: 'upgrade PHP',
        priority: 'high',
        tag: 'platform',
        withDiscussion: false,
        cursor: 50,
        limit: 25,
      });
      expect(globalThis.fetch).toHaveBeenCalledWith(
        '/api/planning/tasks?search=upgrade+PHP&priority=high&tag=platform&with_discussion=false&cursor=50&limit=25',
        expect.objectContaining({ method: 'GET' }),
      );
    });

    it('asks the backend to skip the grouped counts only when told to', async () => {
      mockFetchResponse({ items: [], next_cursor: null });
      const { planning } = await getApi();
      await planning.list({ projectId: 'p1', limit: 1, withCounts: false });
      expect(globalThis.fetch).toHaveBeenCalledWith(
        '/api/planning/tasks?project_id=p1&limit=1&with_counts=false',
        expect.objectContaining({ method: 'GET' }),
      );
    });

    it('uses copyable KT references safely in detail and update routes', async () => {
      mockFetchResponse({});
      const { planning } = await getApi();
      await planning.get('KT-142');
      expect(globalThis.fetch).toHaveBeenLastCalledWith(
        '/api/planning/tasks/KT-142',
        expect.objectContaining({ method: 'GET' }),
      );
      await planning.update('KT-142', { status: 'done' });
      expect(globalThis.fetch).toHaveBeenLastCalledWith(
        '/api/planning/tasks/KT-142',
        expect.objectContaining({
          method: 'PATCH',
          body: JSON.stringify({ status: 'done' }),
        }),
      );
    });

    it('requests only discussion-plan deltas after the supplied timestamp', async () => {
      mockFetchResponse([]);
      const { planning } = await getApi();
      await planning.changes('disc/one', '2026-07-25T09:30:00+02:00');
      expect(globalThis.fetch).toHaveBeenCalledWith(
        '/api/discussions/disc%2Fone/plan/changes?since=2026-07-25T09%3A30%3A00%2B02%3A00',
        expect.objectContaining({ method: 'GET' }),
      );
    });
  });
});

describe('api — a stopped backend', () => {
  it('asks for a health check when the request cannot reach the server', async () => {
    const { onBackendSuspect } = await import('../backendReachability');
    const { projects } = await import('../api');
    const suspect = vi.fn();
    const stop = onBackendSuspect(suspect);
    (globalThis.fetch as ReturnType<typeof vi.fn>).mockRejectedValue(new TypeError('Failed to fetch'));

    await expect(projects.list()).rejects.toThrow('Failed to fetch');

    expect(suspect).toHaveBeenCalledTimes(1);
    stop();
  });

  it('asks for a health check on a gateway answer without JSON (dev proxy, nginx)', async () => {
    const { onBackendSuspect } = await import('../backendReachability');
    const { projects } = await import('../api');
    const suspect = vi.fn();
    const stop = onBackendSuspect(suspect);
    (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: 502,
      headers: { get: () => 'text/plain' },
      text: () => Promise.resolve(''),
    });

    await expect(projects.list()).rejects.toThrow('HTTP 502');

    expect(suspect).toHaveBeenCalledTimes(1);
    stop();
  });

  it('does not suspect the backend for an API error it answered', async () => {
    const { onBackendSuspect } = await import('../backendReachability');
    const { projects } = await import('../api');
    const suspect = vi.fn();
    const stop = onBackendSuspect(suspect);
    mockFetchError('Project not found', 404);

    await expect(projects.list()).rejects.toThrow('Project not found');

    expect(suspect).not.toHaveBeenCalled();
    stop();
  });
});

describe('a refused request', () => {
  it('hands the refusal its whole answer, for the fields beside the message', async () => {
    const answer = { success: false, data: null, error: 'changed', error_code: 'conflict', current_revision_id: 'rev-3' };
    (globalThis.fetch as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: 409,
      headers: { get: (name: string) => name === 'content-type' ? 'application/json' : null },
      json: () => Promise.resolve(answer),
    });
    const { pages } = await import('../api');

    const refusal = await pages.updateHtml('page-1', { html: '<p>x</p>', created_by_agent: null }).catch((cause: unknown) => cause);

    expect(refusal).toMatchObject({ name: 'ApiRequestError', code: 'conflict', message: 'changed', body: answer });
  });
});
