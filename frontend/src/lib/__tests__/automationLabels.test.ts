import { describe, expect, it } from 'vitest';
import { quickExecFormatLabel, runStatusLabel, stepTypeLabel, triggerKindLabel } from '../automationLabels';
import frDict from '../i18n/locales/fr';
import type { RunStatus, StepType } from '../../types/generated';

const fr = (key: string, ...args: (string | number)[]) =>
  args.reduce<string>((text, arg, i) => text.split(`{${i}}`).join(String(arg)), (frDict as Record<string, string>)[key] ?? key);

const RUN_STATUSES: RunStatus[] = [
  'Pending', 'Running', 'Success', 'Partial', 'Failed', 'Cancelled', 'WaitingApproval',
  'StoppedByGuard', 'Interrupted', 'WaitingQuota', 'Routed',
];

describe('runStatusLabel', () => {
  it('translates every run status, never showing the enum', () => {
    for (const status of RUN_STATUSES) {
      const label = runStatusLabel(fr, status);
      expect(label, status).not.toBe(status);
      expect(label, status).not.toMatch(/^run\.|^wf\./);
    }
    expect(runStatusLabel(fr, 'Failed')).toBe('Échec');
    expect(runStatusLabel(fr, 'WaitingApproval')).toBe('En attente de validation');
  });

  it('reads a step envelope status as the matching run status', () => {
    expect(runStatusLabel(fr, 'OK')).toBe(runStatusLabel(fr, 'Success'));
    expect(runStatusLabel(fr, 'ERROR')).toBe(runStatusLabel(fr, 'Failed'));
  });
});

describe('stepTypeLabel', () => {
  it('names every step type in the UI language', () => {
    const types: StepType['type'][] = [
      'Agent', 'ApiCall', 'BatchQuickPrompt', 'Notify', 'Gate', 'Exec', 'BatchApiCall', 'JsonData',
      'CollectApiData', 'TransformData', 'PublishPageData', 'SubWorkflow', 'TriggerWorkflow',
      'DelegateSubtasks', 'TaskBoard', 'Decide',
    ];
    for (const type of types) expect(stepTypeLabel(fr, type), type).not.toMatch(/^wiz\./);
    expect(stepTypeLabel(fr, 'PublishPageData')).toBe('Mettre à jour un Artifact');
    expect(stepTypeLabel(fr, undefined)).toBe('Agent (IA)');
    expect(stepTypeLabel(fr, 'Teleport')).toBe("Type d'étape inconnu (Teleport)");
  });
});

describe('triggerKindLabel and quickExecFormatLabel', () => {
  it('translate a trigger kind written either way, and a text output format', () => {
    expect(triggerKindLabel(fr, 'Manual')).toBe('Manuel');
    expect(triggerKindLabel(fr, 'cron')).toBe('Planifié');
    expect(triggerKindLabel(fr, 'Cron')).toBe('Planifié');
    expect(quickExecFormatLabel(fr, 'text')).toBe('Texte');
    expect(quickExecFormatLabel(fr, 'json')).toBe('JSON');
  });
});
