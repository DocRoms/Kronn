import { describe, it, expect, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { TaskExecutionCard } from '../TaskExecutionCard';
import { formatWarmingStepDuration } from '../../lib/warmingStepDuration';
import { allowedActions } from '../../lib/orch-actions';
import { formatRateLimitRestart } from '../../lib/rateLimitWait';
import { getUILocale } from '../../lib/i18n';
import type { TaskExecutionDetail, TaskExecutionStatus, TaskExecutionUsage } from '../../types/generated';

const wrap = (ui: React.ReactElement) => render(<I18nProvider>{ui}</I18nProvider>);

const usage = (over: Partial<TaskExecutionUsage> = {}): TaskExecutionUsage => ({
  duration_ms: 42_000,
  in_app_tokens: 0,
  in_app_messages: 0,
  in_app_breakdown: null,
  in_app_cost_usd: null,
  in_app_cost_is_partial: false,
  in_app_cost_unknown_reasons: [],
  cli_traffic_tokens: 1000,
  cli_billable_tokens: 900,
  cli_sessions: 1,
  cli_sessions_measured: 1,
  cli_sessions_unmeasured: 0,
  http: null,
  ...over,
});

const detail = (over: Partial<TaskExecutionDetail> = {}): TaskExecutionDetail =>
  ({
    lineage: {
      execution: {
        id: 'exec-1',
        status: 'Working' as TaskExecutionStatus,
        worker_agent_type: 'Ollama',
        worker_model: 'qwen3-coder:30b',
        child_branch: 'kronn/task/kt-1',
        candidate_merge_sha: 'abc123',
        integrated_sha: null,
      },
      task_reference: 'KT-1',
      task_title: 'Do the thing',
      parent_discussion_id: 'parent-1',
      sub_discussion_id: 'child-1',
      workspace_canonical_path: '/tmp/wt',
    },
    target_branch: 'main',
    definition_of_done: [],
    attempts: [],
    validation_runs: [],
    recovery: null,
    usage: usage(),
    ...over,
  }) as unknown as TaskExecutionDetail;

describe('allowedActions', () => {
  it('offers review only while a review is actually owed', () => {
    // An action offered in the wrong state is a promise the backend will refuse,
    // and the user only finds out after clicking.
    expect(allowedActions('AwaitingReview').approve).toBe(true);
    expect(allowedActions('Working').approve).toBe(false);
    expect(allowedActions('Done').approve).toBe(false);
  });

  it('never offers to stop something already finished', () => {
    for (const terminal of ['Done', 'Failed', 'Cancelled'] as TaskExecutionStatus[]) {
      expect(allowedActions(terminal).stop).toBe(false);
    }
    expect(allowedActions('Working').stop).toBe(true);
  });

  it('offers reassignment only in backend-resumable worker states', () => {
    expect(allowedActions('Working').reassign).toBe(true);
    expect(allowedActions('ChangesRequested').reassign).toBe(true);
    expect(allowedActions('Interrupted', 'Working').reassign).toBe(true);
    expect(allowedActions('Interrupted', 'AwaitingReview').reassign).toBe(false);
    for (const policyHold of ['Blocked', 'Escalated'] as TaskExecutionStatus[]) {
      expect(allowedActions(policyHold).reassign).toBe(false);
    }
  });
});

describe('review-round limit (KT-1345)', () => {
  const withRounds = (status: TaskExecutionStatus, rounds: number, limit: number) => detail({
    lineage: {
      execution: {
        id: 'exec-1',
        status,
        review_rounds: rounds,
        max_review_rounds: limit,
        worker_agent_type: 'Ollama',
        worker_model: null,
        child_branch: 'kronn/task/kt-1',
        candidate_merge_sha: null,
        integrated_sha: null,
      },
      task_reference: 'KT-1',
      task_title: 'Do the thing',
      parent_discussion_id: 'parent-1',
      sub_discussion_id: 'child-1',
      workspace_canonical_path: '/tmp/wt',
    } as never,
  });

  it('shows merge conflicts at the current target while reviewing a delivery', () => {
    const review = withRounds('AwaitingReview', 0, 3);
    review.review_merge = {
      state: 'conflicts', target_branch: 'main', target_sha: 'abc123456789',
      tree_sha: 'abcd', conflicts: ['my file.txt', 'src/main.rs'],
    };
    wrap(<TaskExecutionCard detail={review} />);
    expect(screen.getByTestId('orch-exec-target')).toHaveTextContent('main@abc1234567');
    expect(screen.getByTestId('orch-exec-merge')).toHaveTextContent('my file.txt, src/main.rs');
  });

  it('shows rounds used over the limit', () => {
    wrap(<TaskExecutionCard detail={withRounds('AwaitingReview', 3, 3)} />);
    expect(screen.getByTestId('orch-exec-rounds')).toHaveTextContent('3 / 3');
  });

  it('shows the unlimited sentinel as a symbol, never as 4294967295', () => {
    wrap(<TaskExecutionCard detail={withRounds('Working', 7, 4_294_967_295)} onExtendRounds={vi.fn()} />);
    const rounds = screen.getByTestId('orch-exec-rounds');
    expect(rounds).toHaveTextContent('7 / ∞');
    expect(rounds.textContent).not.toContain('4294967295');
    // Nothing to extend when there is no cap.
    expect(screen.queryByTestId('orch-exec-extend')).toBeNull();
  });

  it('offers to extend a live execution, escalated ones included, and never a finished one', () => {
    const onExtendRounds = vi.fn();
    const { unmount } = wrap(
      <TaskExecutionCard detail={withRounds('Escalated', 4, 3)} onExtendRounds={onExtendRounds} />,
    );
    screen.getByTestId('orch-exec-extend').click();
    expect(onExtendRounds).toHaveBeenCalledTimes(1);
    unmount();
    wrap(<TaskExecutionCard detail={withRounds('Done', 2, 3)} onExtendRounds={onExtendRounds} />);
    expect(screen.queryByTestId('orch-exec-extend')).toBeNull();
    expect(allowedActions('Done').extendRounds).toBe(false);
    expect(allowedActions('Escalated').extendRounds).toBe(true);
    expect(allowedActions('AwaitingReview').extendRounds).toBe(true);
  });
});

describe('TaskExecutionCard', () => {
  it.each([
    ['fr', 'Validation en cours'],
    ['en', 'Validating'],
    ['es', 'Validación en curso'],
    ['zh', '验证中'],
  ] as const)('uses the %s locale for every task execution status', (locale, validating) => {
    const previous = localStorage.getItem('kronn:ui-locale');
    localStorage.setItem('kronn:ui-locale', locale);
    try {
      const row = detail();
      const labels = new Set<string>();
      const statuses: TaskExecutionStatus[] = [
        'Pending', 'Provisioning', 'Blocked', 'Working', 'AwaitingReview', 'Approved',
        'ChangesRequested', 'Integrating', 'Validating', 'Applying', 'Escalated',
        'Interrupted', 'Done', 'Failed', 'Cancelled',
      ];
      for (const status of statuses) {
        row.lineage.execution.status = status;
        const { unmount } = wrap(<TaskExecutionCard detail={row} />);
        const label = screen.getByTestId('orch-exec-status').textContent ?? '';
        if (status === 'Validating') expect(label).toBe(validating);
        if (locale !== 'en') expect(label).not.toBe(status);
        expect(label).not.toMatch(/^$|^(orch|planning)\./);
        labels.add(label);
        unmount();
      }
      expect(labels.size).toBe(statuses.length);
    } finally {
      if (previous === null) localStorage.removeItem('kronn:ui-locale');
      else localStorage.setItem('kronn:ui-locale', previous);
    }
  });

  it('keeps an unknown status from a newer server out of the badge', () => {
    const row = detail();
    row.lineage.execution.status = 'FutureState' as TaskExecutionStatus;
    wrap(<TaskExecutionCard detail={row} />);
    const badge = screen.getByTestId('orch-exec-status');
    expect(badge.textContent).not.toMatch(/^$|FutureState|orch\.exec\./);
  });

  it('says a token total is incomplete instead of presenting it as the cost', () => {
    // Sessions that never reported are unknown, not zero. A bare total drawn
    // over them reads as "this is what it cost".
    wrap(
      <TaskExecutionCard
        detail={detail({ usage: usage({ cli_sessions: 3, cli_sessions_measured: 1, cli_sessions_unmeasured: 2 }) })}
      />
    );
    const partial = screen.getByTestId('orch-exec-tokens-partial').textContent ?? '';
    expect(partial).toContain('2');
    expect(partial).toContain('3');
  });

  it('stays quiet about completeness when every session reported', () => {
    wrap(<TaskExecutionCard detail={detail()} />);
    expect(screen.queryByTestId('orch-exec-tokens-partial')).toBeNull();
  });

  // ── KT-1632 — a launch held by the cap on local task workers says why ──────

  const progress = (over: Record<string, unknown>) => ({
    phase: 'launching',
    reason: null,
    queue_position: null,
    queued_since: null,
    process_alive: null,
    last_reliable_signal_at: null,
    telemetry_mode: 'unavailable',
    ...over,
  }) as unknown as TaskExecutionDetail['progress'];

  it('shows why and where a launch waits when the task-worker cap is full', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({ progress: progress({ phase: 'queued', reason: 'task_worker_limit:2/2', queue_position: 3 }) })}
      />
    );
    const queued = screen.getByTestId('orch-exec-queued');
    // The test locale is not English: assert the numbers the sentence carries.
    expect(queued.textContent).toMatch(/\b2\b.*\b2\b/);
    expect(queued.textContent).toContain('3');
  });

  it.each([[0, 1], [2, 3]])('shows the initial build position with %i ahead', (ahead, position) => {
    const row = detail({ progress: progress({
      phase: 'queued', reason: `host build queue: 1/1 slots in use, ${ahead} waiting ahead`,
    }) });
    row.lineage.execution.status = 'Validating';
    wrap(<TaskExecutionCard detail={row} />);
    const wait = screen.getByTestId('orch-exec-build-wait').textContent ?? '';
    expect(wait).toContain('1/1');
    expect(wait.replace('1/1', '')).toContain(String(position));
    expect(wait).not.toContain('host build queue');
    expect(screen.queryByTestId('orch-exec-queued')).toBeNull();
  });

  it('shows admission without inventing counts and clears the wait on release', () => {
    const reason = 'host build queue: waiting for admission';
    const view = (phase: string) => (
      <I18nProvider>
        <TaskExecutionCard detail={detail({ progress: progress({ phase, reason }) })} />
      </I18nProvider>
    );
    const { rerender } = render(view('queued'));
    const wait = screen.getByTestId('orch-exec-build-wait').textContent ?? '';
    expect(wait).not.toMatch(/host build queue|\d|undefined/);
    rerender(view('tool_activity'));
    expect(screen.queryByTestId('orch-exec-build-wait')).toBeNull();
  });

  it.each([
    'host build queue: internal detail',
    'host build queue: 1/1 slots in use, 0 waiting ahead, internal detail',
    'host build queue: 1/0 slots in use, 0 waiting ahead',
    'host build queue: 1/1 slots in use, 9007199254740991 waiting ahead',
  ])('does not echo an unknown build reason (%s)', reason => {
    wrap(<TaskExecutionCard detail={detail({ progress: progress({ phase: 'queued', reason }) })} />);
    expect(screen.queryByTestId('orch-exec-build-wait')).toBeNull();
    expect(screen.getByTestId('orch-exec-card').textContent).not.toContain(reason);
  });

  it('shows no position when the queue position is null or skipped from the payload', () => {
    const skipped = progress({ phase: 'queued', reason: 'task_worker_limit:2/2' }) as unknown as Record<string, unknown>;
    delete skipped['queue_position'];
    for (const progressValue of [
      progress({ phase: 'queued', reason: 'task_worker_limit:2/2', queue_position: null }),
      skipped as unknown as TaskExecutionDetail['progress'],
    ]) {
      const { unmount } = wrap(<TaskExecutionCard detail={detail({ progress: progressValue })} />);
      const queued = screen.getByTestId('orch-exec-queued');
      expect(queued.textContent).toMatch(/\b2\b.*\b2\b/);
      expect(queued.textContent).not.toContain('undefined');
      unmount();
    }
  });

  it('says nothing about a queue once the worker runs, or for another kind of wait', () => {
    const { unmount } = wrap(<TaskExecutionCard detail={detail({ progress: progress({ phase: 'launching' }) })} />);
    expect(screen.queryByTestId('orch-exec-queued')).toBeNull();
    unmount();
    wrap(
      <TaskExecutionCard
        detail={detail({ progress: progress({ phase: 'queued', reason: 'concurrency_limit_or_scheduler' }) })}
      />
    );
    expect(screen.queryByTestId('orch-exec-queued')).toBeNull();
  });

  // ── KT-2117 — a worker waiting for its agent's announced rate-limit reset ───

  it('says the worker waits for the announced rate-limit reset, and until when in local time', () => {
    const at = new Date(Date.now() + 10 * 60_000);
    at.setSeconds(0, 0);
    wrap(
      <TaskExecutionCard
        detail={detail({ progress: progress({ phase: 'queued', reason: `rate_limit_wait: redispatch at ${at.toISOString()}` }) })}
      />
    );
    const waiting = screen.getByTestId('orch-exec-rate-limit-wait');
    expect(waiting.textContent).toContain(formatRateLimitRestart(at, getUILocale()));
    expect(waiting.textContent).not.toContain('UTC');
    expect(waiting.textContent).not.toContain(at.toISOString());
    expect(screen.queryByTestId('orch-exec-queued')).toBeNull();
  });

  it('shows a marker written before the instant as it reads', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({ progress: progress({ phase: 'queued', reason: 'rate_limit_wait: redispatch at 15:41 UTC' }) })}
      />
    );
    expect(screen.getByTestId('orch-exec-rate-limit-wait').textContent).toContain('15:41 UTC');
  });

  it('says nothing about a rate-limit wait once the turn runs again', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({ progress: progress({ phase: 'launching', reason: 'rate_limit_wait: redispatch at 15:41 UTC' }) })}
      />
    );
    expect(screen.queryByTestId('orch-exec-rate-limit-wait')).toBeNull();
  });

  it('keeps the selected model and candidate SHA inspectable', () => {
    wrap(<TaskExecutionCard detail={detail()} />);
    expect(screen.getByTestId('orch-exec-model')).toHaveTextContent('qwen3-coder:30b');
    expect(screen.getByTestId('orch-exec-candidate')).toHaveTextContent('abc123');
  });

  it('does not turn an unknown cost into a fake zero', () => {
    wrap(<TaskExecutionCard detail={detail({ usage: usage({ in_app_cost_usd: null }) })} />);
    expect(screen.getByTestId('orch-exec-cost')).toHaveTextContent('—');
  });

  // ── KT-894 — the cache told apart from the real input, and no bare dash ────

  it('says why an unpriced reply has no cost instead of a bare dash', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          usage: usage({
            in_app_cost_usd: null,
            in_app_cost_unknown_reasons: ['no confirmed rate for the serving model'],
          }),
        })}
      />
    );
    const cost = screen.getByTestId('orch-exec-cost');
    expect(cost).toHaveTextContent('—');
    expect(screen.getByTestId('orch-exec-cost-unknown')).toHaveTextContent(
      'no confirmed rate for the serving model',
    );
  });

  it('adds no unknown-cost note when every reply was priced', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({ usage: usage({ in_app_cost_usd: 13.56, in_app_messages: 1, in_app_tokens: 25_261_395 }) })}
      />
    );
    expect(screen.getByTestId('orch-exec-cost')).toHaveTextContent('$13.5600');
    expect(screen.queryByTestId('orch-exec-cost-unknown')).toBeNull();
  });

  it('tells the cache from the real input in the in-app tokens', () => {
    // KT-837: 25 261 395 tokens of which 24 851 584 were cache reads.
    wrap(
      <TaskExecutionCard
        detail={detail({
          usage: usage({
            in_app_tokens: 25_261_395,
            in_app_messages: 1,
            in_app_breakdown: {
              messages: 1,
              input_tokens: 358_194,
              cache_read_tokens: 24_851_584,
              cache_write_tokens: null,
              output_tokens: 51_617,
            },
          }),
        })}
      />
    );
    const row = screen.getByTestId('orch-exec-in-app-tokens');
    expect(row.textContent).toContain((358_194).toLocaleString('fr'));
    expect(row.textContent).toContain((24_851_584).toLocaleString('fr'));
    expect(row.textContent).toContain((51_617).toLocaleString('fr'));
    // The ambiguous total is not what the row leads with any more.
    expect(row.textContent).not.toContain((25_261_395).toLocaleString('fr'));
    expect(screen.queryByTestId('orch-exec-in-app-split-partial')).toBeNull();
  });

  it('keeps the total and flags a split that covers only some replies', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          usage: usage({
            in_app_tokens: 30_000,
            in_app_messages: 3,
            in_app_breakdown: {
              messages: 1,
              input_tokens: 100,
              cache_read_tokens: 800,
              cache_write_tokens: null,
              output_tokens: 100,
            },
          }),
        })}
      />
    );
    const row = screen.getByTestId('orch-exec-in-app-tokens');
    expect(row.textContent).toContain((30_000).toLocaleString('fr'));
    expect(screen.getByTestId('orch-exec-in-app-split-partial')).toBeTruthy();
  });

  it('shows no in-app tokens row when no agent replied', () => {
    wrap(<TaskExecutionCard detail={detail({ usage: usage({ in_app_messages: 0 }) })} />);
    expect(screen.queryByTestId('orch-exec-in-app-tokens')).toBeNull();
  });

  it('shows an em dash rather than zero when the tokens are unknown', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({ usage: usage({ cli_billable_tokens: null, cli_sessions_unmeasured: 1 }) })}
      />
    );
    expect(screen.getByTestId('orch-exec-tokens').textContent).toContain('—');
    expect(screen.getByTestId('orch-exec-tokens').textContent).not.toContain('0 ');
  });

  it('lists the validations that failed, not the ones that passed', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          validation_runs: [
            { id: 'v1', command: 'cargo test', exit_code: 0 },
            { id: 'v2', command: 'cargo clippy', exit_code: 101 },
          ] as unknown as TaskExecutionDetail['validation_runs'],
        })}
      />
    );
    const text = screen.getByTestId('orch-exec-failing').textContent ?? '';
    expect(text).toContain('cargo clippy');
    expect(text).not.toContain('cargo test');
  });

  it('breaks the warm-up down by step and says how much of it nobody measured (KT-1637)', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          progress: {
            phase: 'tool_activity',
            warming_steps: [
              { step: 'worktree_creation', duration_ms: 850 },
              { step: 'seed_clone', duration_ms: 12_400 },
              { step: 'gate_wait', duration_ms: 1_500_000 },
              { step: 'first_build', duration_ms: 408_000 },
            ],
            warming_total_ms: 2_700_000,
          } as unknown as TaskExecutionDetail['progress'],
        })}
      />
    );
    expect(screen.getByTestId('orch-exec-warming-worktree_creation').textContent).toContain('850 ms');
    expect(screen.getByTestId('orch-exec-warming-seed_clone').textContent).toContain('12.4 s');
    expect(screen.getByTestId('orch-exec-warming-gate_wait').textContent).toContain('25 min 0 s');
    expect(screen.getByTestId('orch-exec-warming-first_build').textContent).toContain('6 min 48 s');
    expect(screen.getByTestId('orch-exec-warming-total').textContent).toContain('45 min 0 s');
    // 2 700 000 - (850 + 12 400 + 1 500 000 + 408 000) ms is left unexplained.
    expect(screen.getByTestId('orch-exec-warming-unmeasured').textContent).toContain('12 min 58 s');
    expect(screen.queryByTestId('orch-exec-warming-disagree')).toBeNull();
  });

  it('says what relocating the lane build outputs did, beside its time (KT-2244)', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          progress: {
            phase: 'tool_activity',
            warming_steps: [
              { step: 'seed_clone', duration_ms: 12_400 },
              {
                step: 'output_relocation',
                duration_ms: 850,
                relocation: { files: 2, dropped_units: 1, status: 'relocated' },
              },
            ],
          } as unknown as TaskExecutionDetail['progress'],
        })}
      />
    );
    const text = screen.getByTestId('orch-exec-warming-output_relocation').textContent ?? '';
    expect(text).toContain('Relocalisation des sorties de build: 850 ms');
    expect(text).toContain('(2 fichiers relocalisés, 1 unité à reconstruire)');
    expect(screen.queryByTestId('orch-exec-warming-seed_clone-detail')).toBeNull();
  });

  it('keeps a relocation check that found nothing, with its time, and says so (KT-2244)', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          progress: {
            phase: 'tool_activity',
            warming_steps: [
              {
                step: 'output_relocation',
                duration_ms: 1_200,
                relocation: { files: 0, dropped_units: 0, status: 'nothing_to_do' },
              },
            ],
          } as unknown as TaskExecutionDetail['progress'],
        })}
      />
    );
    const text = screen.getByTestId('orch-exec-warming-output_relocation').textContent ?? '';
    expect(text).toContain('1.2 s');
    expect(text).toContain('(rien à relocaliser)');
    expect(text).not.toContain('0 fichier');
  });

  // KT-2244 — a lane not checked, left as it was, removed or invalidated is
  // never shown as relocated nor as having nothing to relocate, whatever its
  // survey counted: its status and reason are worded in the reader's
  // language, the backend's English note is only the tooltip.
  it.each([
    ['not_checked', 'build_running', ' (non vérifiée : un build occupe la lane)'],
    ['left_as_is', 'out_of_space', ' (sorties visant une autre cible, pas toutes relocalisées : le disque est plein)'],
    ['left_as_is', 'cancelled', ' (sorties visant une autre cible, pas toutes relocalisées : le préchauffage a été annulé)'],
    ['removed', 'relocation_failed', ' (les sorties visant une autre cible n’ont pas pu être relocalisées : sorties de la lane supprimées)'],
    ['invalidated', 'relocation_failed', ' (les sorties visant une autre cible n’ont pas pu être relocalisées : sorties conservées, le premier build est relancé)'],
    ['not_checked', undefined, ' (non vérifiée : raison non enregistrée)'],
  ])('says a %s check (%s) for what it is, never relocated (KT-2244)', (status, reason, shown) => {
    const note = 'the backend says why, in English';
    wrap(
      <TaskExecutionCard
        detail={detail({
          progress: {
            phase: 'tool_activity',
            warming_steps: [
              {
                step: 'output_relocation',
                duration_ms: 400,
                relocation: { files: 449, dropped_units: 0, status, reason, note },
              },
            ],
          } as unknown as TaskExecutionDetail['progress'],
        })}
      />
    );
    const row = screen.getByTestId('orch-exec-warming-output_relocation-detail');
    expect(row.textContent).toBe(shown);
    expect(row.textContent).not.toContain('449');
    expect(row.textContent).not.toContain('English');
    expect(row.getAttribute('title')).toBe(note);
    expect(row.getAttribute('data-status')).toBe(status);
  });

  it('uses the locale punctuation around the relocation detail: full-width in zh (KT-2244)', () => {
    localStorage.setItem('kronn:ui-locale', 'zh');
    try {
      wrap(
        <TaskExecutionCard
          detail={detail({
            progress: {
              phase: 'tool_activity',
              warming_steps: [
                {
                  step: 'output_relocation',
                  duration_ms: 400,
                  relocation: { files: 2, dropped_units: 1, status: 'relocated' },
                },
              ],
            } as unknown as TaskExecutionDetail['progress'],
          })}
        />
      );
      const text = screen.getByTestId('orch-exec-warming-output_relocation-detail').textContent ?? '';
      // No ASCII space nor bracket: the locale's string carries its own.
      expect(text).toBe('（2 个文件已重定位，1 个单元待重新构建）');
      expect(text).not.toMatch(/^ |[(),]/);
    } finally {
      localStorage.removeItem('kronn:ui-locale');
    }
  });

  it('floors the seconds, so a step never reads as a full minute it did not take (KT-1637)', () => {
    expect(formatWarmingStepDuration(119_999)).toBe('1 min 59 s');
    expect(formatWarmingStepDuration(59_999)).toBe('59.9 s');
  });

  it('says the clocks disagree when the steps outlast the total, instead of hiding the gap (KT-1637)', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          progress: {
            phase: 'tool_activity',
            warming_steps: [{ step: 'first_build', duration_ms: 90_000 }],
            warming_total_ms: 60_000,
          } as unknown as TaskExecutionDetail['progress'],
        })}
      />
    );
    expect(screen.queryByTestId('orch-exec-warming-unmeasured')).toBeNull();
    expect(screen.getByTestId('orch-exec-warming-disagree').textContent).toContain('1 min 30 s');
  });

  it('says in one line where the build time went: gate, first Kronn validation result, validations (KT-1727)', () => {
    wrap(
      <TaskExecutionCard
        detail={detail({
          build_timing: {
            gate_wait_ms: 3_500,
            first_test_result_ms: 3_725_000,
            latest_validations: {
              build_ms: 70_000,
              test_ms: 29_600,
              local_crates_compiled: 3,
              dependencies_compiled: 290,
            },
            validations: [],
          },
        })}
      />
    );
    const line = screen.getByTestId('orch-exec-build-timing').textContent ?? '';
    for (const part of ['3.5 s', '62 min 5 s', '1 min 10 s', '29.6 s', '290']) {
      expect(line).toContain(part);
    }
  });

  it('says how many dependencies cargo compiled or checked, zero included, and infers nothing (KT-1727)', () => {
    const line = (dependencies_compiled: number) => {
      const { unmount } = wrap(
        <TaskExecutionCard
          detail={detail({
            build_timing: {
              latest_validations: { build_ms: 3_200, local_crates_compiled: 1, dependencies_compiled },
              validations: [],
            },
          })}
        />
      );
      const text = screen.getByTestId('orch-exec-build-timing').textContent ?? '';
      unmount();
      return text;
    };
    for (const count of [0, 7]) {
      const text = line(count);
      expect(text).toContain('3.2 s');
      expect(text).toContain(' · ');
      expect(text).toMatch(new RegExp(`(^|\\D)${count}(\\D|$)`));
      // An observation, not a verdict on the target.
      expect(text).not.toMatch(/stale|périmé|obsoleto|过期/);
    }
  });

  it('shows no build-time line when nothing was measured (KT-1727)', () => {
    wrap(<TaskExecutionCard detail={detail()} />);
    expect(screen.queryByTestId('orch-exec-build-timing')).toBeNull();
  });

  it('shows no warm-up block for an execution that never warmed', () => {
    wrap(<TaskExecutionCard detail={detail()} />);
    expect(screen.queryByTestId('orch-exec-warming')).toBeNull();
  });

  it('renders nothing before the detail is loaded', () => {
    wrap(<TaskExecutionCard detail={null} />);
    expect(screen.queryByTestId('orch-exec-card')).toBeNull();
  });

  it('hides the review controls on a running execution', () => {
    wrap(<TaskExecutionCard detail={detail()} onApprove={vi.fn()} onRequestChanges={vi.fn()} onStop={vi.fn()} />);
    expect(screen.queryByTestId('orch-exec-approve')).toBeNull();
    expect(screen.getByTestId('orch-exec-stop')).toBeTruthy();
  });
});
