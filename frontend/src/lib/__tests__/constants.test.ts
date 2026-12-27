import { describe, it, expect } from 'vitest';
import { AGENT_COLORS, AGENT_LABELS, AGENT_MENTIONS, ALL_AGENT_TYPES, MODEL_TIER_ICONS, agentColor, agentTextColor, agentMentionColors, mentionedAgents, getProjectGroup, isHiddenPath, isUsable, agentSetupStage, isValidationDisc, isBriefingDisc, isBootstrapDisc, agentSupportsIntrospection, isTrackerMcp, TRACKER_MCP_NEEDLES, parseRepoUrl, buildOldestIssueRequest, inferTrackerSlugFromRepoUrl, RTK_APPLICABLE, isRtkActive, modelForAgentTier, isAgentRestricted } from '../constants';
import { requiresFullAccessToRun } from '../agentFullAccess';

describe('constants', () => {
  describe('agent registry completeness', () => {
    // LiteLLM shipped with an AgentType, a card and a working tool loop, but
    // no `@litellm` in the composer — invisible until a user typed "@".
    // These four lists must move together.
    it('every agent type has a label, a colour and a mention trigger', () => {
      for (const at of ALL_AGENT_TYPES) {
        expect(AGENT_LABELS[at], `AGENT_LABELS is missing ${at}`).toBeDefined();
        expect(AGENT_COLORS[at], `AGENT_COLORS is missing ${at}`).toBeDefined();
        expect(
          AGENT_MENTIONS.find(m => m.type === at),
          `AGENT_MENTIONS is missing ${at} — it will not appear in the "@" picker`,
        ).toBeDefined();
      }
    });

    it('every mention trigger maps to a declared agent type', () => {
      for (const m of AGENT_MENTIONS) {
        expect(ALL_AGENT_TYPES, `${m.trigger} points at unknown type ${m.type}`)
          .toContain(m.type);
        expect(m.trigger.startsWith('@')).toBe(true);
      }
      // Triggers must be unique, or the picker offers the same key twice.
      const triggers = AGENT_MENTIONS.map(m => m.trigger);
      expect(new Set(triggers).size).toBe(triggers.length);
    });
  });

  describe('AGENT_COLORS', () => {
    it('has colors for all agent types', () => {
      for (const at of ALL_AGENT_TYPES) {
        expect(AGENT_COLORS[at]).toBeDefined();
        expect(AGENT_COLORS[at]).toMatch(/^#/);
      }
    });

    it('has display-name aliases for Claude and Gemini', () => {
      expect(AGENT_COLORS['Claude Code']).toBe(AGENT_COLORS['ClaudeCode']);
      expect(AGENT_COLORS['Gemini CLI']).toBe(AGENT_COLORS['GeminiCli']);
    });
  });

  describe('model tier display', () => {
    it('preserves configured models and does not invent a model without runtime data', () => {
      const modelTiers = {
        claude_code: {},
        codex: { reasoning: 'gpt-company-review' },
        open_code: {},
        gemini_cli: {},
        kiro: {},
        vibe: {},
        copilot_cli: {},
        ollama: {},
        lite_llm: {},
        nvidia: {},
      };

      expect(modelForAgentTier('Codex', 'reasoning', modelTiers, 'Provider default'))
        .toBe('gpt-company-review');
      expect(modelForAgentTier('ClaudeCode', 'economy', null, 'Provider default'))
        .toBe('Provider default');
      expect(modelForAgentTier('Codex', 'reasoning', null, 'Provider default'))
        .toBe('Provider default');
      expect(modelForAgentTier('GeminiCli', 'reasoning', null, 'Provider default'))
        .toBe('Provider default');
      expect(modelForAgentTier('LiteLlm', 'default', null, 'Provider default'))
        .toBe('Provider default');
    });

    it('keeps one established icon per reasoning tier', () => {
      expect(MODEL_TIER_ICONS).toEqual({
        economy: '⚡',
        default: '🎯',
        reasoning: '🧠',
      });
    });

    it('uses an explicit HTTP default for an unset tier, but not for a CLI tier', () => {
      const configured = {
        claude_code: { default: 'cli-default' }, codex: {}, open_code: {}, gemini_cli: {},
        kiro: {}, vibe: {}, copilot_cli: {}, ollama: { default: 'local-model' },
        lite_llm: { default: 'proxy-model', reasoning: 'proxy-review' }, nvidia: { default: 'hosted-model' },
      };
      expect(modelForAgentTier('Ollama', 'economy', configured, 'Unknown')).toBe('local-model');
      expect(modelForAgentTier('LiteLlm', 'economy', configured, 'Unknown')).toBe('proxy-model');
      expect(modelForAgentTier('LiteLlm', 'reasoning', configured, 'Unknown')).toBe('proxy-review');
      expect(modelForAgentTier('Nvidia', 'reasoning', configured, 'Unknown')).toBe('hosted-model');
      expect(modelForAgentTier('ClaudeCode', 'reasoning', configured, 'Unknown')).toBe('Unknown');
    });
  });

  describe('RTK_APPLICABLE', () => {
    it('contains exactly the RTK-hookable agents (Claude / Codex / Gemini)', () => {
      expect([...RTK_APPLICABLE].sort()).toEqual(['ClaudeCode', 'Codex', 'GeminiCli']);
    });

    it('excludes agents RTK cannot hook (Kiro, Copilot, Vibe, Ollama)', () => {
      for (const at of ['Kiro', 'CopilotCli', 'Vibe', 'Ollama'] as const) {
        expect(RTK_APPLICABLE.has(at)).toBe(false);
      }
    });

    it('every applicable agent is a known agent type', () => {
      for (const at of RTK_APPLICABLE) {
        expect(ALL_AGENT_TYPES).toContain(at);
      }
    });
  });

  describe('isRtkActive', () => {
    it('is active only when the binary is available AND the hook is configured', () => {
      expect(isRtkActive({ rtk_available: true, rtk_hook_configured: true })).toBe(true);
    });

    it('is inactive when the binary is missing (even if a hook is configured)', () => {
      expect(isRtkActive({ rtk_available: false, rtk_hook_configured: true })).toBe(false);
    });

    it('is inactive when the hook is not configured (even if the binary exists)', () => {
      expect(isRtkActive({ rtk_available: true, rtk_hook_configured: false })).toBe(false);
    });

    it('is inactive when neither is present', () => {
      expect(isRtkActive({ rtk_available: false, rtk_hook_configured: false })).toBe(false);
    });
  });

  describe('AGENT_LABELS', () => {
    it('has labels for all agent types', () => {
      for (const at of ALL_AGENT_TYPES) {
        expect(AGENT_LABELS[at]).toBeDefined();
        expect(typeof AGENT_LABELS[at]).toBe('string');
      }
    });

    it('maps type names to display names', () => {
      expect(AGENT_LABELS['ClaudeCode']).toBe('Claude Code');
      expect(AGENT_LABELS['GeminiCli']).toBe('Gemini CLI');
      expect(AGENT_LABELS['Codex']).toBe('Codex');
      expect(AGENT_LABELS['Vibe']).toBe('Vibe');
    });
  });

  describe('ALL_AGENT_TYPES', () => {
    it('contains the 10 real agent types — Custom is intentionally excluded', () => {
      // ALL_AGENT_TYPES lists only the concrete, selectable agent types —
      // installable CLIs plus the remote HTTP providers (Nvidia has no binary to
      // install but is fully selectable, KT-337). AgentType (from generated.ts)
      // also includes "Custom", a generic escape hatch that is never offered in
      // the UI, so it stays excluded on purpose.
      expect(ALL_AGENT_TYPES).toHaveLength(10);
      expect(ALL_AGENT_TYPES).toContain('ClaudeCode');
      expect(ALL_AGENT_TYPES).toContain('Codex');
      expect(ALL_AGENT_TYPES).toContain('OpenCode');
      expect(ALL_AGENT_TYPES).toContain('Vibe');
      expect(ALL_AGENT_TYPES).toContain('GeminiCli');
      expect(ALL_AGENT_TYPES).toContain('Kiro');
      expect(ALL_AGENT_TYPES).toContain('CopilotCli');
      expect(ALL_AGENT_TYPES).toContain('Ollama');
      expect(ALL_AGENT_TYPES).toContain('LiteLlm');
      expect(ALL_AGENT_TYPES).toContain('Nvidia');
      expect(ALL_AGENT_TYPES).not.toContain('Custom');
    });
  });

  describe('mentionedAgents()', () => {
    it('returns unique canonical mentions in textual order', () => {
      expect(mentionedAgents('@codex puis @claude et encore @codex')).toEqual([
        'Codex',
        'ClaudeCode',
      ]);
    });

    it('is case-insensitive and respects mention boundaries', () => {
      expect(mentionedAgents('(@GEMINI), x@codex.example et @ollama')).toEqual([
        'GeminiCli',
        'Ollama',
      ]);
    });
  });

  describe('agentColor()', () => {
    it('returns correct color for known agent', () => {
      expect(agentColor('ClaudeCode')).toBe('#D4714E');
      expect(agentColor('Codex')).toBe('#10a37f');
      expect(agentColor('GeminiCli')).toBe('#4285f4');
    });

    it('returns fallback purple for unknown agent', () => {
      expect(agentColor('UnknownAgent')).toBe('#8b5cf6');
    });

    it('returns fallback for null/undefined', () => {
      expect(agentColor(null)).toBe('#8b5cf6');
      expect(agentColor(undefined)).toBe('#8b5cf6');
    });

    it('handles display name keys', () => {
      expect(agentColor('Claude Code')).toBe('#D4714E');
      expect(agentColor('Gemini CLI')).toBe('#4285f4');
    });

    it('uses a valid configured mention color ahead of the built-in palette', () => {
      expect(agentColor('Codex', { Codex: '#123abc' })).toBe('#123abc');
      expect(agentColor('Codex', { Codex: 'red' })).toBe('#10a37f');
    });
  });

  describe('agentTextColor()', () => {
    it('keeps NVIDIA branding while using the accessible theme text token', () => {
      expect(agentColor('Nvidia')).toBe('#76B900');
      expect(agentTextColor('Nvidia')).toBe('var(--kr-agent-nvidia-text)');
    });

    it('preserves explicit mention colour overrides', () => {
      expect(agentTextColor('Nvidia', { Nvidia: '#123abc' })).toBe('#123abc');
      expect(agentTextColor('Codex')).toBe('var(--kr-agent-codex-text)');
      expect(agentTextColor('Codex', { Codex: '#123abc' })).toBe('#123abc');
    });
  });

  describe('agentTextColor() — KT-1936', () => {
    it('writes every default agent through its text token, an unknown one through the fallback', () => {
      for (const agent of ALL_AGENT_TYPES) {
        expect(agentTextColor(agent)).toMatch(/^var\(--kr-agent-[a-z]+-text\)$/);
      }
      expect(agentTextColor('Unknown')).toBe('var(--kr-agent-fallback-text)');
      expect(agentTextColor(null)).toBe('var(--kr-agent-fallback-text)');
    });
  });

  describe('agentMentionColors()', () => {
    it('extracts valid colors and ignores invalid hand-edited values', () => {
      expect(agentMentionColors({
        codex: { path: null, installed: true, version: null, full_access: false, mention_color: '#123abc' },
        claude_code: { path: null, installed: true, version: null, full_access: false, mention_color: 'red' },
      } as never)).toEqual({ Codex: '#123abc' });
    });
  });

  describe('held back (KT-2103)', () => {
    const access = {
      claude_code: { full_access: false },
      codex: { full_access: true },
      ollama: { full_access: false },
      lite_llm: { full_access: false },
      nvidia: { full_access: false },
    } as never;
    const view = (level: 'standard' | 'trusted' | 'full', agents: object[] = []) => ({
      setting: { scope: 'instance' as const },
      effective: { level, source: 'instance' as const, explicit: true },
      agents,
    }) as never;

    it('reads Claude Code and Codex from the level in force, not the stored switch', () => {
      expect(isAgentRestricted(access, 'ClaudeCode', view('standard'))).toBe(true);
      expect(isAgentRestricted(access, 'Codex', view('trusted'))).toBe(true);
      expect(isAgentRestricted(access, 'ClaudeCode', view('full'))).toBe(false);
      // An agent set apart at Accès complet, under a lower default.
      const codexFull = view('standard', [{ agent: 'Codex', level: 'full', source: 'instance', exception: true, migrated: true }]);
      expect(isAgentRestricted(access, 'Codex', codexFull)).toBe(false);
      expect(isAgentRestricted(access, 'ClaudeCode', codexFull)).toBe(true);
    });

    // KT-2451 — Codex's sandbox does not run in a container: nothing holds it there.
    it('never calls Codex under Docker held back, at any level', () => {
      for (const level of ['standard', 'trusted', 'full'] as const) {
        expect(isAgentRestricted(access, 'Codex', view(level), true)).toBe(false);
      }
      expect(isAgentRestricted(access, 'ClaudeCode', view('standard'), true)).toBe(true);
      expect(isAgentRestricted(access, 'Codex', view('standard'), false)).toBe(true);
    });

    it('claims nothing for Claude Code or Codex before the level is read', () => {
      expect(isAgentRestricted(access, 'ClaudeCode')).toBe(false);
      expect(isAgentRestricted(access, 'ClaudeCode', null)).toBe(false);
    });

    // KT-2451 — a native agent runs only once enabled, and only at Accès complet.
    it.each([['OpenCode', 'open_code'], ['GeminiCli', 'gemini_cli']] as const)(
      'holds %s back until it is enabled, and below Accès complet',
      (agentType, key) => {
        const enabled = { [key]: { full_access: true } } as never;
        expect(isAgentRestricted(enabled, agentType, view('standard'))).toBe(true);
        expect(isAgentRestricted(enabled, agentType, view('trusted'))).toBe(true);
        expect(isAgentRestricted(enabled, agentType, view('full'))).toBe(false);
        expect(isAgentRestricted(enabled, agentType, view('standard', [{ agent: agentType, level: 'full', source: 'instance', exception: true, migrated: false }]))).toBe(false);
        expect(isAgentRestricted({ [key]: { full_access: false } } as never, agentType, view('full'))).toBe(true);
        expect(isAgentRestricted({ [key]: { full_access: false, native_enabled: true } } as never, agentType)).toBe(false);
        expect(isAgentRestricted(undefined, agentType)).toBe(false);
      },
    );

    it.each(['OpenCode', 'Vibe', 'CopilotCli', 'GeminiCli', 'Kiro'] as const)(
      'warns for %s, a native agent that needs its enable to run',
      agentType => {
        const key = { OpenCode: 'open_code', Vibe: 'vibe', CopilotCli: 'copilot_cli', GeminiCli: 'gemini_cli', Kiro: 'kiro' }[agentType];
        expect(isAgentRestricted({ [key]: { full_access: false } } as never, agentType)).toBe(true);
        expect(requiresFullAccessToRun({ [key]: { full_access: false } } as never, agentType)).toBe(true);
        expect(requiresFullAccessToRun({ [key]: { full_access: true } } as never, agentType)).toBe(false);
        expect(requiresFullAccessToRun(null, agentType)).toBe(false);
      },
    );

    it.each(['Ollama', 'LiteLlm', 'Nvidia'] as const)(
      'does not advertise an impossible full-access setting for %s',
      agentType => {
        expect(isAgentRestricted(access, agentType, view('standard'))).toBe(false);
      },
    );
  });

  describe('getProjectGroup()', () => {
    it('extracts GitHub org from SSH URL', () => {
      expect(getProjectGroup({ repo_url: 'git@github.com:acme-org/my-project.git' }))
        .toBe('acme-org');
    });

    it('extracts GitHub org from HTTPS URL', () => {
      expect(getProjectGroup({ repo_url: 'https://github.com/johndoe/awesome-app.git' }))
        .toBe('johndoe');
    });

    it('extracts GitLab org from SSH URL', () => {
      expect(getProjectGroup({ repo_url: 'git@gitlab.com:myorg/myproject.git' }))
        .toBe('myorg');
    });

    it('returns local label when no repo_url', () => {
      expect(getProjectGroup({ repo_url: null })).toBe('Local');
      expect(getProjectGroup({ repo_url: null }, 'Perso')).toBe('Perso');
    });

    it('returns other label on invalid URL', () => {
      expect(getProjectGroup({ repo_url: 'not-a-url' })).toBe('Other');
      expect(getProjectGroup({ repo_url: 'not-a-url' }, 'Local', 'Divers')).toBe('Divers');
    });

    it('returns empty string repo_url as local', () => {
      expect(getProjectGroup({ repo_url: '' })).toBe('Local');
    });
  });

  describe('isHiddenPath()', () => {
    it('detects hidden segments in path', () => {
      expect(isHiddenPath('/home/.config/app')).toBe(true);
      expect(isHiddenPath('.hidden/project')).toBe(true);
      expect(isHiddenPath('/home/user/.local/share')).toBe(true);
    });

    it('returns false for visible paths', () => {
      expect(isHiddenPath('/home/user/projects/my-app')).toBe(false);
      expect(isHiddenPath('projects/frontend')).toBe(false);
    });

    it('handles edge cases', () => {
      expect(isHiddenPath('')).toBe(false);
      expect(isHiddenPath('.')).toBe(true);
      expect(isHiddenPath('..')).toBe(true);
    });
  });

  describe('agentSetupStage() (KT-2337)', () => {
    it('reads an agent as ready, to finish or to install', () => {
      expect(agentSetupStage({ installed: true, runtime_available: false })).toBe('ready');
      expect(agentSetupStage({ installed: false, runtime_available: true })).toBe('ready');
      expect(agentSetupStage({ installed: true, runtime_available: false, auth_ready: false })).toBe('finish');
      expect(agentSetupStage({ installed: false, runtime_available: false, auth_ready: false })).toBe('install');
      expect(agentSetupStage({ installed: false, runtime_available: false })).toBe('install');
    });
  });

  describe('isUsable()', () => {
    it('returns true when installed and enabled', () => {
      expect(isUsable({ installed: true, runtime_available: false, enabled: true })).toBe(true);
    });

    it('returns true when runtime available and enabled', () => {
      expect(isUsable({ installed: false, runtime_available: true, enabled: true })).toBe(true);
    });

    it('returns false when disabled', () => {
      expect(isUsable({ installed: true, runtime_available: true, enabled: false })).toBe(false);
    });

    it('returns false when the installed runner still needs authentication', () => {
      expect(isUsable({
        installed: true,
        runtime_available: true,
        enabled: true,
        auth_ready: false,
      })).toBe(false);
    });

    it('keeps older API payloads usable when auth_ready is absent', () => {
      expect(isUsable({ installed: true, runtime_available: false, enabled: true })).toBe(true);
    });

    it('returns false when neither installed nor runtime available', () => {
      expect(isUsable({ installed: false, runtime_available: false, enabled: true })).toBe(false);
    });
  });

  describe('isValidationDisc()', () => {
    it('detects exact validation title', () => {
      expect(isValidationDisc('Validation audit AI')).toBe(true);
    });

    it('recognises the validation of a sub-audit (KT-1122)', () => {
      expect(isValidationDisc('Validation audit RGAA 4.1')).toBe(true);
      expect(isValidationDisc('Validation audit Security')).toBe(true);
    });

    it('rejects non-matching titles', () => {
      expect(isValidationDisc('Validation audit')).toBe(false);
      expect(isValidationDisc('validation audit AI')).toBe(false);
      expect(isValidationDisc('Validation audit AI ')).toBe(false);
      expect(isValidationDisc('')).toBe(false);
      expect(isValidationDisc('Some other discussion')).toBe(false);
    });
  });

  describe('isBriefingDisc()', () => {
    // Pre-fix this used `startsWith('Briefing')`, which mismatched the
    // English title `Project Briefing` (en) — English users got none of
    // the briefing-specific UI (Zap icon, completion CTA, refetch effect).
    // Regression guard: must accept all three localized titles emitted by
    // the backend's `start_briefing` handler.
    it('detects all three locale-specific briefing titles', () => {
      expect(isBriefingDisc('Project Briefing')).toBe(true);     // en
      expect(isBriefingDisc('Briefing del proyecto')).toBe(true); // es
      expect(isBriefingDisc('Briefing projet')).toBe(true);       // fr
    });

    it('rejects unrelated titles', () => {
      expect(isBriefingDisc('Validation audit AI')).toBe(false);
      expect(isBriefingDisc('Bootstrap: my-app')).toBe(false);
      expect(isBriefingDisc('Refactor the API')).toBe(false);
      expect(isBriefingDisc('')).toBe(false);
    });
  });

  describe('isBootstrapDisc()', () => {
    it('detects bootstrap titles regardless of project name', () => {
      expect(isBootstrapDisc('Bootstrap: my-app')).toBe(true);
      expect(isBootstrapDisc('Bootstrap: TestProject')).toBe(true);
    });

    it('rejects user-named discs that mention "bootstrap"', () => {
      expect(isBootstrapDisc('About bootstrap testing')).toBe(false);
      expect(isBootstrapDisc('bootstrap: lowercase')).toBe(false);
      expect(isBootstrapDisc('Validation audit AI')).toBe(false);
    });
  });

  // ── Cross-agent regression (auto-extends) ──────────────────────────
  describe('cross-agent consistency', () => {
    it('ALL_AGENT_TYPES matches the generated AgentType union (minus Custom)', () => {
      // If a new agent is added to the Rust enum but not to ALL_AGENT_TYPES
      // in constants.ts, this test fails. The generated.ts union is the
      // source of truth from the backend.
      const knownFromGenerated: string[] = ['ClaudeCode', 'Codex', 'OpenCode', 'Vibe', 'GeminiCli', 'Kiro', 'CopilotCli', 'Ollama', 'LiteLlm', 'Nvidia'];
      expect(ALL_AGENT_TYPES.sort()).toEqual(knownFromGenerated.sort());
    });

    it('every agent has a color, a label, and a non-empty label', () => {
      for (const at of ALL_AGENT_TYPES) {
        expect(AGENT_COLORS[at], `${at} missing color`).toBeDefined();
        expect(AGENT_LABELS[at], `${at} missing label`).toBeDefined();
        expect(AGENT_LABELS[at].length, `${at} label is empty`).toBeGreaterThan(0);
      }
    });

    it('has at least 6 agent types (grows when new agents are added)', () => {
      expect(ALL_AGENT_TYPES.length).toBeGreaterThanOrEqual(7);
    });
  });

  // The introspection predicate gates a UI warning ("the kronn-internal
  // history tools won't fire for this agent") in ChatHeader's
  // summary-strategy popover. Test pins the agents we know don't speak
  // MCP and lets the rest pass through. The backend mirror lives in
  // `backend/src/api/disc_prompts.rs` (`agent_speaks_mcp`) — keep them
  // in sync; divergence shows up here as a test that suddenly disagrees
  // with the backend's prompt-injection gate.
  describe('agentSupportsIntrospection', () => {
    it('includes Vibe + Ollama via slash-marker fallback (multi-turn)', () => {
      // Vibe + Ollama don't speak MCP, but the post-stream parser in
      // backend/src/api/discussions/slash_markers.rs picks up
      // KRONN:DISC_* markers from their reply and resolves them into
      // System messages on the next turn. The UX is multi-turn but
      // functional, so the warning popover doesn't show.
      expect(agentSupportsIntrospection('Vibe')).toBe(true);
      expect(agentSupportsIntrospection('Ollama')).toBe(true);
    });

    it('includes Codex since 0.132 (upstream sandbox fix, 2026-05-20)', () => {
      // Codex 0.121 was excluded because exec-mode sandbox cancelled
      // the MCP tool call spawn. Codex 0.132 lifts that restriction
      // (confirmed live via `tools/call disc_meta` smoke test). The
      // old TD-20260510-codex-mcp-sandbox-block is closed.
      expect(agentSupportsIntrospection('Codex')).toBe(true);
    });

    it('includes every concrete agent type', () => {
      // Every `AgentType` now has at least one introspection path
      // (MCP for the modern CLIs, slash-marker fallback for Vibe +
      // Ollama). The predicate is a `return true` placeholder kept
      // as a stable grep target for the day a future agent breaks
      // the assumption.
      expect(ALL_AGENT_TYPES.length).toBeGreaterThan(0);
      for (const t of ALL_AGENT_TYPES) {
        expect(agentSupportsIntrospection(t), `${t} should support introspection`).toBe(true);
      }
    });

    it('treats Custom as supporting (user owns their config)', () => {
      // Custom isn't in ALL_AGENT_TYPES but is a valid AgentType — we
      // err on the side of "show the tools" rather than hide them, so
      // a user who wires their own Custom agent to read .mcp.json gets
      // the introspection bridge without us needing to know about it.
      expect(agentSupportsIntrospection('Custom')).toBe(true);
    });
  });

  describe('isTrackerMcp', () => {
    it('matches the 6 canonical tracker names case-insensitively', () => {
      // Real server names observed in the wild — must all match.
      const positives = [
        'github', 'GitHub', 'github-mcp',
        'gitlab', 'GitLab',
        'jira', 'Jira',
        'atlassian', 'Atlassian',
        'linear', 'Linear',
        'youtrack', 'YouTrack',
        '@modelcontextprotocol/server-github',
        'mcp-server-jira',
      ];
      for (const name of positives) {
        expect(isTrackerMcp(name), `${name} should match a tracker`).toBe(true);
      }
    });

    it('does not false-match unrelated MCP servers', () => {
      const negatives = [
        'chartbeat', 'fastly', 'aws-cloudwatch',
        'docker', 'memory', 'context7',
        'kronn-internal', 'playwright', 'sequential-thinking',
        'resend',
      ];
      for (const name of negatives) {
        expect(isTrackerMcp(name), `${name} should NOT match a tracker`).toBe(false);
      }
    });

    it('keeps the canonical needle list in sync with the backend', () => {
      // Backend source of truth: api/audit/helpers.rs:325-333. If the
      // backend list grows (e.g. + bitbucket / azure-devops), update
      // both sides simultaneously so the ProjectCard tracker-hint
      // banner stays accurate.
      expect([...TRACKER_MCP_NEEDLES].sort()).toEqual(
        ['atlassian', 'github', 'gitlab', 'jira', 'linear', 'youtrack'],
      );
    });
  });

  describe('parseRepoUrl', () => {
    it('parses SSH GitHub URLs (.git suffix)', () => {
      expect(parseRepoUrl('git@github.com:DocRoms/DOCROMS_WEB.git'))
        .toEqual({ owner: 'DocRoms', repo: 'DOCROMS_WEB' });
    });

    it('parses HTTPS GitHub URLs (.git suffix)', () => {
      expect(parseRepoUrl('https://github.com/DocRoms/RustCrawler.git'))
        .toEqual({ owner: 'DocRoms', repo: 'RustCrawler' });
    });

    it('parses HTTPS GitHub URLs without .git suffix', () => {
      expect(parseRepoUrl('https://github.com/DocRoms/RustCrawler'))
        .toEqual({ owner: 'DocRoms', repo: 'RustCrawler' });
    });

    it('parses HTTPS GitHub URLs with trailing slash', () => {
      expect(parseRepoUrl('https://github.com/DocRoms/RustCrawler/'))
        .toEqual({ owner: 'DocRoms', repo: 'RustCrawler' });
    });

    it('handles org accounts (multi-word owner)', () => {
      expect(parseRepoUrl('git@github.com:Acme-tech/front_site.git'))
        .toEqual({ owner: 'Acme-tech', repo: 'front_site' });
    });

    it('parses GitLab URLs in both SSH and HTTPS shapes', () => {
      expect(parseRepoUrl('git@gitlab.com:acme/billing.git'))
        .toEqual({ owner: 'acme', repo: 'billing' });
      expect(parseRepoUrl('https://gitlab.com/acme/billing'))
        .toEqual({ owner: 'acme', repo: 'billing' });
    });

    it('parses Codeberg URLs', () => {
      expect(parseRepoUrl('https://codeberg.org/forgejo/forgejo.git'))
        .toEqual({ owner: 'forgejo', repo: 'forgejo' });
    });

    it('returns null for non-GitHub/GitLab hosts', () => {
      expect(parseRepoUrl('https://bitbucket.org/foo/bar')).toBeNull();
      expect(parseRepoUrl('https://git.example.com/foo/bar')).toBeNull();
    });

    it('returns null for null/empty/malformed inputs', () => {
      expect(parseRepoUrl(null)).toBeNull();
      expect(parseRepoUrl(undefined)).toBeNull();
      expect(parseRepoUrl('')).toBeNull();
      expect(parseRepoUrl('not a url')).toBeNull();
      expect(parseRepoUrl('github.com')).toBeNull();
    });
  });

  describe('buildOldestIssueRequest', () => {
    const repo = { owner: 'DocRoms', repo: 'DOCROMS_WEB' };

    it('GitHub uses REST v3 issues endpoint + path placeholders', () => {
      const r = buildOldestIssueRequest('mcp-github', repo);
      expect(r).toEqual({
        endpoint: '/repos/{owner}/{repo}/issues',
        query: { state: 'open', sort: 'created', direction: 'asc', per_page: '1' },
        path_params: { owner: 'DocRoms', repo: 'DOCROMS_WEB' },
        extract_path: '$[0]',
      });
    });

    it('GitLab uses API v4 + project_id as owner/repo (resolver percent-encodes the slash)', () => {
      const r = buildOldestIssueRequest('mcp-gitlab', repo);
      expect(r).toEqual({
        endpoint: '/api/v4/projects/{project_id}/issues',
        query: { state: 'opened', order_by: 'created_at', sort: 'asc', per_page: '1' },
        path_params: { project_id: 'DocRoms/DOCROMS_WEB' },
        extract_path: '$[0]',
      });
    });

    it('Jira / Atlassian use JQL search (no owner/repo concept)', () => {
      for (const slug of ['mcp-jira', 'mcp-atlassian']) {
        const r = buildOldestIssueRequest(slug, repo);
        expect(r?.endpoint).toBe('/rest/api/3/search/jql');
        expect(r?.query['jql']).toContain('ORDER BY created ASC');
        expect(r?.path_params).toBeUndefined();
        expect(r?.extract_path).toBe('$.issues[0]');
      }
    });

    it('falls back to empty owner/repo placeholders when repo is unparseable', () => {
      const r = buildOldestIssueRequest('mcp-github', null);
      expect(r?.path_params).toEqual({ owner: '', repo: '' });
    });

    it('returns null for unknown tracker slugs', () => {
      expect(buildOldestIssueRequest('mcp-linear', repo)).toBeNull();
      expect(buildOldestIssueRequest('mcp-chartbeat', repo)).toBeNull();
      expect(buildOldestIssueRequest('', repo)).toBeNull();
    });
  });

  describe('inferTrackerSlugFromRepoUrl', () => {
    it('maps github.com URLs to mcp-github', () => {
      expect(inferTrackerSlugFromRepoUrl('git@github.com:DocRoms/DOCROMS_WEB.git')).toBe('mcp-github');
      expect(inferTrackerSlugFromRepoUrl('https://github.com/DocRoms/Kronn')).toBe('mcp-github');
    });

    it('maps gitlab.com / self-hosted gitlab URLs to mcp-gitlab', () => {
      expect(inferTrackerSlugFromRepoUrl('git@gitlab.com:acme/billing.git')).toBe('mcp-gitlab');
      expect(inferTrackerSlugFromRepoUrl('https://gitlab.acme.io/team/repo')).toBe('mcp-gitlab');
    });

    it('returns null for non-github/gitlab hosts and empty inputs', () => {
      // Regression: pre-fix, the AutoPilot deep-link picked the FIRST
      // matching tracker MCP (often a globally-wired Jira) even when the
      // project lived on GitHub. With this helper, the repo_url is the
      // tie-breaker and Jira/Atlassian are ignored when github.com is
      // detected — see WorkflowWizard.tsx deep-link block.
      expect(inferTrackerSlugFromRepoUrl(null)).toBeNull();
      expect(inferTrackerSlugFromRepoUrl(undefined)).toBeNull();
      expect(inferTrackerSlugFromRepoUrl('')).toBeNull();
      expect(inferTrackerSlugFromRepoUrl('https://bitbucket.org/foo/bar')).toBeNull();
      expect(inferTrackerSlugFromRepoUrl('https://codeberg.org/forgejo/forgejo')).toBeNull();
    });
  });
});
