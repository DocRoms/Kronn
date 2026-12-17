import type { StepResult, WorkflowRun } from '../types/generated';

/** Why a run ended StoppedByGuard, read from the step that stopped it. */
export type GuardStop =
  | { kind: 'timeout'; limitSecs: string }
  | { kind: 'maxLlmCalls'; calls: string; limit: string }
  | { kind: 'loopDetection'; stepName: string; visits: string }
  /** An `on_result` Guard rule: the step's own output says why. */
  | { kind: 'step'; stepName: string; lines: string[]; moreLines: number }
  /** An engine guard this page has no sentence for: its own words. */
  | { kind: 'engine'; message: string };

const MAX_LINES = 6;
const SIGNAL_LINE = /^\s*\[SIGNAL:[^\]]*\]\s*$/;
const ENVELOPE = /---STEP_OUTPUT---([\s\S]*?)---END_STEP_OUTPUT---/;

/** The words a person reads in a step's output: an Exec step's summary,
 *  stdout and stderr out of its envelope; any other step's text with the
 *  envelope set aside, or the envelope itself when nothing else is said. */
function readableOutput(output: string): string {
  const envelope = ENVELOPE.exec(output);
  if (!envelope) return output;
  try {
    const parsed = JSON.parse(envelope[1]) as { summary?: unknown; data?: { stdout?: unknown; stderr?: unknown } };
    const { stdout, stderr } = parsed.data ?? {};
    if (typeof stdout === 'string' || typeof stderr === 'string') {
      return [parsed.summary, stdout, stderr].filter(part => typeof part === 'string').join('\n');
    }
  } catch { /* not JSON: read as text below */ }
  const prose = output.replace(ENVELOPE, '').trim();
  return prose.replace(/(^|\n)\s*\[SIGNAL:[^\]]*\]\s*/g, '$1').trim() ? prose : envelope[1];
}

function engineGuard(step: StepResult): GuardStop {
  const output = step.output.trim();
  let m = /Timeout guard: \d+s elapsed \(limit (\d+)s\)/.exec(output);
  if (step.step_name === '__guard_timeout__' && m) return { kind: 'timeout', limitSecs: m[1] };
  m = /MaxLlmCalls guard: (\d+) LLM calls \(limit (\d+)\)/.exec(output);
  if (step.step_name === '__guard_max_llm_calls__' && m) return { kind: 'maxLlmCalls', calls: m[1], limit: m[2] };
  m = /LoopDetection guard: step '(.+)' visited (\d+) times/.exec(output);
  if (step.step_name === '__guard_loop_detection__' && m) return { kind: 'loopDetection', stepName: m[1], visits: m[2] };
  return { kind: 'engine', message: output };
}

/** The last step that ended StoppedByGuard, read as a reason. Null when the
 *  run did not stop on a guard or no step carries the stop. */
export function runGuardStop(run: Pick<WorkflowRun, 'status' | 'step_results'>): GuardStop | null {
  if (run.status !== 'StoppedByGuard') return null;
  const step = [...run.step_results].reverse().find(s => s.status === 'StoppedByGuard');
  if (!step) return null;
  if (step.step_name.startsWith('__guard_')) return engineGuard(step);
  // Only an `on_result` Guard rule marks its step `condition_result: 'Guard'`.
  // The Timeout guard firing mid-step stops that step under its own name.
  if (step.condition_result !== 'Guard') {
    const inFlight = /Timeout guard after \d+s \(limit (\d+)s\)/.exec(step.output);
    return inFlight ? { kind: 'timeout', limitSecs: inFlight[1] } : { kind: 'engine', message: step.output.trim() };
  }
  const lines = readableOutput(step.output)
    .split('\n')
    .map(line => line.trimEnd())
    .filter(line => line.trim() !== '' && !SIGNAL_LINE.test(line));
  return {
    kind: 'step',
    stepName: step.step_name,
    lines: lines.slice(0, MAX_LINES),
    moreLines: Math.max(0, lines.length - MAX_LINES),
  };
}
