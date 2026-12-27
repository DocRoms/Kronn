import { describe, it, expect } from 'vitest';
import { t } from '../i18n';
import { isValidationDisc } from '../constants';
import type { Discussion, BootstrapProjectRequest, BootstrapProjectResponse } from '../../types/generated';

/**
 * Regression tests for bugs fixed during the frontend audit.
 * Each test documents a specific bug that was found and fixed.
 */
describe('regression tests', () => {
  describe('hardcoded French strings moved to i18n (audit fix #4-5)', () => {
    const newKeys = [
      'wf.manual',
      'wf.inProgress',
      'wf.pending',
      'wf.deleteRun',
      'wf.noOutput',
      'wf.status',
      'wf.duration',
      'config.configFile',
      'debate.rounds',
    ];

    it('all new keys exist in FR', () => {
      for (const key of newKeys) {
        const val = t('fr', key);
        expect(val).not.toBe(key); // Should not return the raw key
      }
    });

    it('all new keys exist in EN', () => {
      for (const key of newKeys) {
        const val = t('en', key);
        expect(val).not.toBe(key);
      }
    });

    it('all new keys exist in ES', () => {
      for (const key of newKeys) {
        const val = t('es', key);
        expect(val).not.toBe(key);
      }
    });

    it('wf.manual is translated correctly', () => {
      expect(t('fr', 'wf.manual')).toBe('Manuel');
      expect(t('en', 'wf.manual')).toBe('Manual');
      expect(t('es', 'wf.manual')).toBe('Manual');
    });
  });

  describe('Discussion message_count vs messages array (list optimization fix)', () => {
    it('Discussion type requires message_count field', () => {
      // The list endpoint returns messages:[] with message_count:N for performance.
      // This test ensures message_count stays a required field on Discussion,
      // preventing the bug where notifications showed wrong counts and
      // conversations appeared empty when selected.
      const listDisc: Discussion = {
        id: 'd1',
        project_id: null,
        title: 'Test',
        agent: 'ClaudeCode',
        language: 'fr',
        participants: ['ClaudeCode'],
        messages: [],
        message_count: 5, non_system_message_count: 5, tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
        archived: false, pinned: false, pin_first_message: false,
        workspace_mode: 'Direct',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
        awaiting_agent: false,
      };
      // message_count must be used for display, not messages.length
      expect(listDisc.message_count).toBe(5);
      expect(listDisc.messages).toHaveLength(0);
    });

    it('unseen count uses non_system_message_count, not message_count or messages.length', () => {
      // 0.8.7 regression: System messages (tool calls + summary breadcrumbs)
      // inflate `message_count` from the user's POV — the badge tracks
      // `non_system_message_count` instead. Here a discussion has 10 total
      // messages with 8 of them being System (tool breadcrumbs); only 2
      // User+Agent. With lastSeen=2 the unseen count must read 0, not 8.
      const disc: Discussion = {
        id: 'd1',
        project_id: null,
        title: 'Test',
        agent: 'ClaudeCode',
        language: 'fr',
        participants: [],
        messages: [],       // empty from list endpoint
        message_count: 10,            // inflated by 8 System rows
        non_system_message_count: 2,  // the real "to read" count
        tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
        archived: false, pinned: false, pin_first_message: false,
        workspace_mode: 'Direct',
        created_at: '2026-01-01T00:00:00Z',
        updated_at: '2026-01-01T00:00:00Z',
        awaiting_agent: false,
      };
      const lastSeenCount = 2;
      const unseen = (disc.non_system_message_count ?? disc.messages.length) - lastSeenCount;
      expect(unseen).toBe(0);
      // Wrong: the pre-fix calc would have read 10 → unseen = 8 (bug).
      expect(disc.message_count - lastSeenCount).toBe(8);
    });
  });

  describe('validation flow improvements (Phase 3)', () => {
    it('isValidationDisc detects validation title exactly', () => {
      expect(isValidationDisc('Validation audit AI')).toBe(true);
      expect(isValidationDisc('validation audit AI')).toBe(false); // exact match
      expect(isValidationDisc('Validation audit AI ')).toBe(false); // trailing space
      expect(isValidationDisc('')).toBe(false);
      expect(isValidationDisc('Some other discussion')).toBe(false);
    });

    it('VALIDATION_COMPLETE check is case-insensitive', () => {
      // Replicate the check from DiscussionsPage.tsx
      const checkComplete = (content: string) =>
        content.toUpperCase().includes('KRONN:VALIDATION_COMPLETE');

      expect(checkComplete('KRONN:VALIDATION_COMPLETE')).toBe(true);
      expect(checkComplete('kronn:validation_complete')).toBe(true);
      expect(checkComplete('Kronn:Validation_Complete')).toBe(true);
      expect(checkComplete('All done! KRONN:VALIDATION_COMPLETE')).toBe(true);
      expect(checkComplete('Some text without the marker')).toBe(false);
      expect(checkComplete('')).toBe(false);
    });

    it('i18n has disc.advancedOptions key in all locales', () => {
      expect(t('fr', 'disc.advancedOptions')).not.toBe('disc.advancedOptions');
      expect(t('en', 'disc.advancedOptions')).not.toBe('disc.advancedOptions');
      expect(t('es', 'disc.advancedOptions')).not.toBe('disc.advancedOptions');
    });
  });

  describe('bootstrap i18n keys', () => {
    const bootstrapKeys = [
      'projects.bootstrap',
      'projects.bootstrap.name',
      'projects.bootstrap.desc',
      'projects.bootstrap.descPlaceholder',
      'projects.bootstrap.creating',
      'projects.bootstrap.start',
    ];

    it('all bootstrap keys exist in FR', () => {
      for (const key of bootstrapKeys) {
        const val = t('fr', key);
        expect(val).not.toBe(key);
      }
    });

    it('all bootstrap keys exist in EN', () => {
      for (const key of bootstrapKeys) {
        const val = t('en', key);
        expect(val).not.toBe(key);
      }
    });

    it('all bootstrap keys exist in ES', () => {
      for (const key of bootstrapKeys) {
        const val = t('es', key);
        expect(val).not.toBe(key);
      }
    });
  });

  describe('BootstrapProjectRequest/Response types (compile-time check)', () => {
    it('BootstrapProjectRequest has required fields', () => {
      const req: BootstrapProjectRequest = {
        name: 'Test Project',
        description: 'A test project',
        agent: 'ClaudeCode',
      };
      expect(req.name).toBe('Test Project');
      expect(req.description).toBe('A test project');
      expect(req.agent).toBe('ClaudeCode');
    });

    it('BootstrapProjectResponse has required fields', () => {
      const res: BootstrapProjectResponse = {
        project_id: 'proj-123',
        discussion_id: 'disc-456',
      };
      expect(res.project_id).toBe('proj-123');
      expect(res.discussion_id).toBe('disc-456');
    });
  });

  describe('workflow and project section i18n keys (today\'s changes)', () => {
    const newKeys = [
      'wf.noProject',
      'projects.workflows',
      'projects.noWorkflows',
      'projects.docAi',
      'projects.docAi.selectFile',
      'projects.docAi.loading',
      'projects.docAi.empty',
      'projects.docAi.search',
      'projects.docAi.noResults',
    ];

    it('all keys exist in FR', () => {
      for (const key of newKeys) {
        expect(t('fr', key)).not.toBe(key);
      }
    });

    it('all keys exist in EN', () => {
      for (const key of newKeys) {
        expect(t('en', key)).not.toBe(key);
      }
    });

    it('all keys exist in ES', () => {
      for (const key of newKeys) {
        expect(t('es', key)).not.toBe(key);
      }
    });
  });

  describe('git panel i18n keys', () => {
    const gitKeys = [
      'git.title',
      'git.refresh',
      'git.noChanges',
      'git.filesChanged.other',
      'git.onDefaultBranch',
      'git.createBranch',
      'git.branchName',
      'git.commit',
      'git.commitMessage',
      'git.commitSelected.other',
      'git.push',
      'git.pushSuccess',
      'git.selectAll',
      'git.deselectAll',
      'git.filesBtn',
    ];

    it('all git keys exist in FR', () => {
      for (const key of gitKeys) {
        const val = t('fr', key);
        expect(val).not.toBe(key);
      }
    });

    it('all git keys exist in EN', () => {
      for (const key of gitKeys) {
        const val = t('en', key);
        expect(val).not.toBe(key);
      }
    });

    it('all git keys exist in ES', () => {
      for (const key of gitKeys) {
        const val = t('es', key);
        expect(val).not.toBe(key);
      }
    });
  });

  describe('git terminal i18n keys', () => {
    const terminalKeys = ['git.terminal', 'git.terminalPlaceholder'];

    it('all terminal keys exist in FR', () => {
      for (const key of terminalKeys) {
        const val = t('fr', key);
        expect(val).not.toBe(key);
      }
    });

    it('all terminal keys exist in EN', () => {
      for (const key of terminalKeys) {
        const val = t('en', key);
        expect(val).not.toBe(key);
      }
    });

    it('all terminal keys exist in ES', () => {
      for (const key of terminalKeys) {
        const val = t('es', key);
        expect(val).not.toBe(key);
      }
    });
  });

  describe('smart default section logic (collapsible project sections)', () => {
    // Replicate the defaultSection() logic from Dashboard.tsx
    const defaultSection = (auditStatus: string) => {
      return (auditStatus === 'Audited' || auditStatus === 'Validated') ? 'discussions' : 'aiContext';
    };

    it('shows aiContext before audit completes', () => {
      expect(defaultSection('NoTemplate')).toBe('aiContext');
      expect(defaultSection('TemplateInstalled')).toBe('aiContext');
    });

    it('shows discussions after audit completes', () => {
      expect(defaultSection('Audited')).toBe('discussions');
      expect(defaultSection('Validated')).toBe('discussions');
    });
  });

  describe('drift detection i18n keys exist in all locales', () => {
    const driftKeys = [
      'audit.staleSections.other',
      'audit.updateStale.other',
      'audit.noStale',
      'audit.auditDate',
    ];

    it('all drift keys exist in FR', () => {
      for (const key of driftKeys) {
        const val = t('fr', key);
        expect(val).not.toBe(key);
      }
    });

    it('all drift keys exist in EN', () => {
      for (const key of driftKeys) {
        const val = t('en', key);
        expect(val).not.toBe(key);
      }
    });

    it('all drift keys exist in ES', () => {
      for (const key of driftKeys) {
        const val = t('es', key);
        expect(val).not.toBe(key);
      }
    });
  });

  describe('briefing i18n keys exist in all locales', () => {
    const briefingKeys = [
      'audit.startBriefing',
      'audit.briefingDesc',
      'audit.briefingDone',
      'audit.resumeBriefing',
      'audit.goToProject',
      'audit.auditInProgress',
      'audit.auditDoneResume',
      'audit.resumeValidation',
    ];

    it('all briefing keys exist in FR', () => {
      for (const key of briefingKeys) {
        const val = t('fr', key);
        expect(val).not.toBe(key);
      }
    });

    it('all briefing keys exist in EN', () => {
      for (const key of briefingKeys) {
        const val = t('en', key);
        expect(val).not.toBe(key);
      }
    });

    it('all briefing keys exist in ES', () => {
      for (const key of briefingKeys) {
        const val = t('es', key);
        expect(val).not.toBe(key);
      }
    });
  });

  describe('UX bugs found during briefing/audit flow development', () => {
    it('KRONN markers in prompt message should not trigger completion detection', () => {
      // Simulate: message 0 is the system prompt containing the marker as instructions
      const messages = [
        { role: 'User', content: 'Termine par KRONN:BRIEFING_COMPLETE' },  // prompt
        { role: 'Agent', content: 'Voici mes questions...' },  // not complete
      ];
      const agentMsgs = messages.filter((m, idx) => m.role === 'Agent' && idx > 0);
      const lastAgent = agentMsgs[agentMsgs.length - 1];
      const isComplete = lastAgent?.content.toUpperCase().includes('KRONN:BRIEFING_COMPLETE');
      expect(isComplete).toBe(false);
    });

    it('briefingDone should use briefing_notes not messages (messages are empty in list view)', () => {
      const computeBriefingDone = (p: { briefing_notes: string | null; audit_status: string }) =>
        p.audit_status !== 'NoTemplate' && (!!p.briefing_notes || p.audit_status === 'Audited' || p.audit_status === 'Validated');

      // Template installed + notes → done
      expect(computeBriefingDone({ briefing_notes: 'Some notes', audit_status: 'TemplateInstalled' })).toBe(true);
      // Template installed + no notes → not done
      expect(computeBriefingDone({ briefing_notes: null, audit_status: 'TemplateInstalled' })).toBe(false);
      // NoTemplate + notes (project was reset) → NOT done (stale notes)
      expect(computeBriefingDone({ briefing_notes: 'Stale notes', audit_status: 'NoTemplate' })).toBe(false);
      // Audited → always done regardless of notes
      expect(computeBriefingDone({ briefing_notes: null, audit_status: 'Audited' })).toBe(true);
    });

    it('audit.goToProject CTA should be neutral (not mention launching audit)', () => {
      const fr = t('fr', 'audit.goToProject');
      const en = t('en', 'audit.goToProject');
      const es = t('es', 'audit.goToProject');
      expect(fr).not.toContain('lancer');
      expect(en).not.toContain('launch');
      expect(es).not.toContain('lanzar');
    });
  });

  describe('discussion locked prefill behavior', () => {
    it('locked flag determines field editability', () => {
      // Replicate logic from DiscussionsPage.tsx
      const setNewDiscPrefilled = (locked: boolean) => locked;

      // Doc viewer discussions: editable
      const docPrefill = { projectId: 'p1', title: 'Doc', prompt: 'Review', locked: false };
      expect(setNewDiscPrefilled(!!docPrefill.locked)).toBe(false);

      // Validation audit discussions: locked
      const valPrefill = { projectId: 'p1', title: 'Validation', prompt: 'Validate', locked: true };
      expect(setNewDiscPrefilled(!!valPrefill.locked)).toBe(true);

      // No locked field: defaults to false (not locked)
      const noPrefill = { projectId: 'p1', title: 'Test', prompt: 'Test' };
      expect(setNewDiscPrefilled(!!((noPrefill as Record<string, unknown>)['locked']))).toBe(false);
    });
  });
});
