// Smoke tests for large workflow components (0.3.7 stability).
// Verify they mount without crashing given minimal props.

import { describe, it, expect, vi } from 'vitest';
import { render, fireEvent, screen, within, act } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { Workflow } from '../../../types/generated';

vi.mock('../../../lib/api', () => buildApiMock());
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t: (key: string) => key }),
}));
vi.mock('../../../hooks/useMediaQuery', () => ({
  useIsMobile: () => false,
}));

import { WorkflowWizard } from '../WorkflowWizard';

// A swap that drops a step's content asks through the app's dialog (KT-2325): accept it.
async function confirmSwap() {
  const dialog = await screen.findByRole('alertdialog');
  await act(async () => {
    fireEvent.click(within(dialog).getByRole('button', { name: 'wiz.stepSwapConfirmAction' }));
  });
}

const noop = () => {};

describe('Workflow smoke tests', () => {
  it('WorkflowWizard renders step 1 without crashing', () => {
    render(
      <WorkflowWizard
        projects={[]}
        onDone={noop}
        onCancel={noop}
        installedAgentTypes={['ClaudeCode']}
      />
    );
    // The wizard mounted without crashing — verify some content rendered
    const text = document.body.textContent ?? '';
    expect(text.length).toBeGreaterThan(10);
  });

  // Auto-prep: selecting BatchQuickPrompt on step N flips step N-1 to
  // Structured + reasoning_effort=low so items_from resolves and the
  // producer stops burning tokens on narration the batch never reads.
  it('Selecting BatchQP type auto-configures the upstream step', async () => {
    const editWorkflow: Workflow = {
      id: 'test-id',
      name: 'test-wf',
      project_id: null,
      trigger: { type: 'Cron', schedule: '*/5 * * * *' },
      steps: [
        {
          name: 'fetch',
          step_type: { type: 'Agent' },
          description: null,
          agent: 'ClaudeCode',
          prompt_template: 'Fetch tickets',
          mode: { type: 'Normal' },
          output_format: { type: 'FreeText' },
          mcp_config_ids: [],
          agent_settings: null,
          on_result: [],
          stall_timeout_secs: null,
          retry: null,
          skill_ids: [],
          directive_ids: [],
          profile_ids: [],
          delay_after_secs: null,
          batch_quick_prompt_id: null,
          batch_items_from: null,
          batch_wait_for_completion: null,
          batch_max_items: null,
          batch_workspace_mode: null,
          batch_chain_prompt_ids: [],
          notify_config: null,
        },
        {
          name: 'process',
          step_type: { type: 'Agent' },
          description: null,
          agent: 'ClaudeCode',
          prompt_template: 'Process',
          mode: { type: 'Normal' },
          output_format: { type: 'Structured' },
          mcp_config_ids: [],
          agent_settings: null,
          on_result: [],
          stall_timeout_secs: null,
          retry: null,
          skill_ids: [],
          directive_ids: [],
          profile_ids: [],
          delay_after_secs: null,
          batch_quick_prompt_id: null,
          batch_items_from: null,
          batch_wait_for_completion: null,
          batch_max_items: null,
          batch_workspace_mode: null,
          batch_chain_prompt_ids: [],
          notify_config: null,
        },
      ],
      actions: [],
      safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null,
      concurrency_limit: null,
      enabled: true,
      pinned: false,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };

    const { container } = render(
      <WorkflowWizard
        projects={[]}
        editWorkflow={editWorkflow}
        onDone={noop}
        onCancel={noop}
        installedAgentTypes={['ClaudeCode']}
      />
    );

    // Walk to the Steps pane
    const nextButton = () => Array.from(container.querySelectorAll('button'))
      .find(b => b.textContent?.includes('wiz.next')) as HTMLButtonElement | undefined;
    for (let i = 0; i < 2; i++) {
      const btn = nextButton();
      if (!btn || btn.disabled) break;
      fireEvent.click(btn);
    }

    // Open step 2's compact type catalogue, then choose BatchQP.
    const stepCards = container.querySelectorAll('.wf-step-edit-card');
    const secondCard = stepCards[1] as HTMLElement;
    fireEvent.click(secondCard.querySelector('.wf-step-type-current') as HTMLButtonElement);
    const batchBtn = secondCard.querySelector('.wf-step-type-option[data-type="batch-qp"]') as HTMLButtonElement;
    expect(batchBtn).toBeTruthy();
    fireEvent.click(batchBtn);
    await confirmSwap();

    // After auto-prep, step 1's Structured button must read as selected.
    const structuredBtns = Array.from(container.querySelectorAll('.wf-step-type-btn'))
      .filter(b => b.textContent?.includes('wiz.outputStructured'));
    // The Structured button on step 1 must be the selected one — first match.
    expect(structuredBtns[0]?.getAttribute('data-selected')).toBe('true');

    // The auto-config notice must appear in the BatchQP form (on step 2).
    const noticeVisible = (container.textContent ?? '').includes('wiz.batchAutoPrevNotice');
    expect(noticeVisible).toBe(true);
  });

  // Regression: Workflow B shipped with output_format=FreeText by default and
  // the toggle was hidden inside the "Advanced" panel, so nobody caught that
  // a chained `{{previous_step.data}}` would fail. The default is now
  // Structured and the toggle lives at the root of the step card.
  it('Step card shows output_format toggle with Structured selected by default', () => {
    // editWorkflow with multi-step + cron forces advanced mode, so the
    // Steps pane (wizardStep=2) contains a rendered step card. We reach
    // it by navigating via the Next button.
    const editWorkflow: Workflow = {
      id: 'test-id',
      name: 'test-wf',
      project_id: null,
      trigger: { type: 'Cron', schedule: '*/5 * * * *' },
      steps: [{
        name: 'main',
        step_type: { type: 'Agent' },
        description: null,
        agent: 'ClaudeCode',
        prompt_template: 'Do the thing',
        mode: { type: 'Normal' },
        output_format: { type: 'Structured' },
        mcp_config_ids: [],
        agent_settings: null,
        on_result: [],
        stall_timeout_secs: null,
        retry: null,
        skill_ids: [],
        directive_ids: [],
        profile_ids: [],
        delay_after_secs: null,
        batch_quick_prompt_id: null,
        batch_items_from: null,
        batch_wait_for_completion: null,
        batch_max_items: null,
        batch_workspace_mode: null,
        batch_chain_prompt_ids: [],
        notify_config: null,
      }],
      actions: [],
      safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null,
      concurrency_limit: null,
      enabled: true,
      pinned: false,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };

    const { container } = render(
      <WorkflowWizard
        projects={[]}
        editWorkflow={editWorkflow}
        onDone={noop}
        onCancel={noop}
        installedAgentTypes={['ClaudeCode']}
      />
    );

    // Advance through Infos → Trigger → Steps. Each Next click is the button
    // whose visible label is `wiz.next` (thanks to the key-as-value mock).
    const nextButton = () => Array.from(container.querySelectorAll('button'))
      .find(b => b.textContent?.includes('wiz.next')) as HTMLButtonElement | undefined;
    // Click Next twice to land on the Steps pane.
    for (let i = 0; i < 2; i++) {
      const btn = nextButton();
      if (!btn || btn.disabled) break;
      fireEvent.click(btn);
    }

    // The output format label must render OUTSIDE the advanced panel:
    // the wf-advanced-panel is only present when expanded, and it's not
    // by default. So if the label is in the DOM, it's visible at root.
    const labels = Array.from(container.querySelectorAll('.wf-label'))
      .map(n => n.textContent ?? '');
    expect(labels).toContain('wiz.outputFormat');
    expect(container.querySelector('.wf-advanced-panel')).toBeNull();

    // Structured button must be the one selected by default.
    const buttons = Array.from(container.querySelectorAll('.wf-step-type-btn'));
    const structured = buttons.find(b => b.textContent?.includes('wiz.outputStructured'));
    const free = buttons.find(b => b.textContent?.includes('wiz.outputFree'));
    expect(structured?.getAttribute('data-selected')).toBe('true');
    expect(free?.getAttribute('data-selected')).toBe('false');
  });

  // 0.8.6 regression — Agent → ApiCall → Agent crashed with
  // "Cannot read properties of undefined (reading 'trim')" because
  // `swapStepType` wiped `prompt_template` when entering the new type
  // but the Agent renderer dereferenced `step.prompt_template.trim()`
  // without optional-chaining. Fix : seed `prompt_template: ''` when
  // swapping INTO Agent + defensive optional-chaining at the render.
  it('Step type swap Agent → ApiCall → Agent does not crash', async () => {
    const editWorkflow: Workflow = {
      id: 'test-swap',
      name: 'swap-test',
      project_id: null,
      trigger: { type: 'Cron', schedule: '*/5 * * * *' },
      steps: [
        {
          name: 'step1',
          step_type: { type: 'Agent' },
          description: null,
          agent: 'ClaudeCode',
          prompt_template: 'something',
          mode: { type: 'Normal' },
          output_format: { type: 'Structured' },
          mcp_config_ids: [],
          agent_settings: null,
          on_result: [],
          stall_timeout_secs: null,
          retry: null,
          skill_ids: [],
          directive_ids: [],
          profile_ids: [],
          delay_after_secs: null,
          batch_quick_prompt_id: null,
          batch_items_from: null,
          batch_wait_for_completion: null,
          batch_max_items: null,
          batch_workspace_mode: null,
          batch_chain_prompt_ids: [],
          notify_config: null,
        },
      ],
      actions: [],
      safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null,
      concurrency_limit: null,
      enabled: true,
      pinned: false,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };

    const { container } = render(
      <WorkflowWizard
        projects={[]}
        editWorkflow={editWorkflow}
        onDone={noop}
        onCancel={noop}
        installedAgentTypes={['ClaudeCode']}
      />
    );

    // Walk to the Steps pane.
    const nextButton = () => Array.from(container.querySelectorAll('button'))
      .find(b => b.textContent?.includes('wiz.next')) as HTMLButtonElement | undefined;
    for (let i = 0; i < 2; i++) {
      const btn = nextButton();
      if (!btn || btn.disabled) break;
      fireEvent.click(btn);
    }

    // Open the compact type catalogue and choose ApiCall.
    const card = container.querySelector('.wf-step-edit-card') as HTMLElement;
    fireEvent.click(card.querySelector('.wf-step-type-current') as HTMLButtonElement);
    const apiBtn = card.querySelector('.wf-step-type-option[data-type="api"]') as HTMLButtonElement;
    expect(apiBtn).toBeTruthy();
    fireEvent.click(apiBtn);
    await confirmSwap();
    expect(card.querySelector('.wf-step-type-current')?.getAttribute('data-type')).toBe('api');

    // Click back to Agent — pre-fix this re-rendered the Agent UI
    // with `prompt_template: undefined` and crashed on `.trim()`.
    fireEvent.click(card.querySelector('.wf-step-type-current') as HTMLButtonElement);
    const agentBtn = card.querySelector('.wf-step-type-option[data-type="agent"]') as HTMLButtonElement;
    expect(agentBtn).toBeTruthy();
    fireEvent.click(agentBtn);

    // If we reach here without throwing, the fix is in place.
    // Also assert the compact summary now reports Agent.
    expect(card.querySelector('.wf-step-type-current')?.getAttribute('data-type')).toBe('agent');
  });
});
