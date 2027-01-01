// KT-2142 — the bounds on stored run outputs that apply without the user
// choosing a delay: scheduled workflows keep their last runs and a month, and
// a finished run stores each step output up to a size.
import { config as configApi } from '../../lib/api';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import { usePlural } from './usePlural';

export interface RunStorageLimitValues {
  keepLastRuns: number;
  scheduledDays: number;
  stepOutputMaxKib: number;
  revisionsKept: number;
}

interface Props {
  /** Null until the server config is loaded. */
  values: RunStorageLimitValues | null;
  onChange: (values: RunStorageLimitValues) => void;
  t: (key: string, ...args: (string | number)[]) => string;
  onError: (error: unknown) => void;
}

type Field = 'run_payload_keep_last_runs' | 'run_payload_scheduled_days' | 'run_step_output_max_kib' | 'workflow_revisions_kept';

const KEEP_LAST = [10, 25, 50, 100, 200, 0];
const SCHEDULED_DAYS = [7, 14, 30, 60, 90, 0];
const STEP_MAX_KIB = [64, 256, 1024, 4096, 0];
const REVISIONS = [20, 50, 100, 500, 0];
const SUGGESTED = { keepLastRuns: 50, scheduledDays: 30, stepOutputMaxKib: 256, revisionsKept: 100 };

/** The offered values, plus the stored one when it was set by hand. */
function withCurrent(options: number[], current: number | undefined): number[] {
  if (current === undefined || options.includes(current)) return options;
  return [...options.filter(o => o !== 0), current].sort((a, b) => a - b).concat(0);
}

export function RunStorageLimits({ values: current, onChange, t, onError }: Props) {
  const formatBytes = useFormatBytes();
  const tp = usePlural(t);
  const save = async (key: keyof RunStorageLimitValues, field: Field, value: number) => {
    if (!current) return;
    onChange({ ...current, [key]: value });
    try {
      await configApi.setServerConfig({ [field]: value });
    } catch (error) {
      onChange(current);
      onError(error);
    }
  };

  const select = (
    key: keyof RunStorageLimitValues,
    field: Field,
    label: string,
    options: number[],
    optionLabel: (value: number) => string,
    hint?: string,
  ) => (
    <label className="set-db-retention">
      <span className="set-form-label">{label}</span>
      <select
        className="set-input set-input-sm cursor-pointer"
        value={current?.[key] ?? ''}
        disabled={current === null}
        aria-label={label}
        data-testid={`run-storage-${field}`}
        onChange={event => save(key, field, Number(event.target.value))}
      >
        {current === null && <option value="" />}
        {withCurrent(options, current?.[key]).map(value => (
          <option key={value} value={value}>{optionLabel(value)}</option>
        ))}
      </select>
      {hint && <small>{hint}</small>}
    </label>
  );

  return (
    <>
      {select('keepLastRuns', 'run_payload_keep_last_runs', t('config.runPayloadKeepLast'), KEEP_LAST, value =>
        value === 0
          ? t('config.runPayloadNoLimit')
          : tp(value === SUGGESTED.keepLastRuns ? 'config.runPayloadKeepLast.suggested' : 'config.runPayloadKeepLast.runs', value))}
      {select('scheduledDays', 'run_payload_scheduled_days', t('config.runPayloadScheduledDays'), SCHEDULED_DAYS, value =>
        value === 0
          ? t('config.runPayloadNoLimit')
          : tp(value === SUGGESTED.scheduledDays ? 'config.runPayloadRetention.suggested' : 'config.executionVariableRetention.days', value),
      t('config.runPayloadScheduledHint'))}
      {select('stepOutputMaxKib', 'run_step_output_max_kib', t('config.runStepOutputMax'), STEP_MAX_KIB, value =>
        value === 0
          ? t('config.runStepOutputMax.off')
          : value === SUGGESTED.stepOutputMaxKib
            ? t('config.runStepOutputMax.suggested', formatBytes(value * 1024))
            : formatBytes(value * 1024),
      t('config.runStepOutputMaxHint'))}
      {select('revisionsKept', 'workflow_revisions_kept', t('config.workflowRevisionsKept'), REVISIONS, value =>
        value === 0
          ? t('config.runPayloadNoLimit')
          : tp(value === SUGGESTED.revisionsKept ? 'config.workflowRevisionsKept.suggested' : 'config.workflowRevisionsKept.versions', value),
      t('config.workflowRevisionsKeptHint'))}
    </>
  );
}
