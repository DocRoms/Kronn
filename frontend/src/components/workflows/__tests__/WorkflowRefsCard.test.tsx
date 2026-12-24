import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import { WorkflowRefsCard } from '../WorkflowRefsCard';
import { isSafeRefId, isValidRefName, suggestedWorkflowRefs, type RefOptions } from '../../../lib/workflowRefs';

const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join(',')}` : key);
const options: RefOptions = {
  page: [{ id: 'page-1', label: 'Équipe 🦀' }, { id: 'repository:p:x', label: 'Not referable' }],
  workflow: [{ id: 'wf-1', label: 'Nightly' }],
  quick_prompt: [], quick_api: [], quick_exec: [], skill: [{ id: 'custom-review', label: 'Review' }],
};

afterEach(() => cleanup());

describe('WorkflowRefsCard', () => {
  it('lets the editor adopt known IDs from regular and recovery steps in one draft edit', () => {
    const onChange = vi.fn();
    const api = '60da68cf-4e78-466a-9264-94cbacaf8629';
    const value = { skill_review: { kind: 'page' as const, id: 'page-1' } };
    const steps = [{ json_data_payload: { tools: ['custom-review', 'custom-review'] } }];
    const onFailure = [{ exec_args: ['-c', `send("${api}")`] }];
    const props = { value, steps, onFailure, onChange, t };
    const { rerender } = render(<WorkflowRefsCard {...props} options={options} />);
    const loaded = { ...options, quick_api: [{ id: api, label: 'Tickets' }] };
    rerender(<WorkflowRefsCard {...props} options={loaded} />);
    expect(onChange).not.toHaveBeenCalled();
    const button = screen.getByTestId('adopt-refs');
    expect(button).toHaveAttribute('type', 'button');
    expect(screen.getByText('KRONN_REF_SKILL_REVIEW_2')).toBeVisible();
    expect(screen.getByText('KRONN_REF_SKILL_REVIEW_2').closest('li')).toHaveTextContent('wiz.refs.kind.skill');
    fireEvent.click(button);
    expect(onChange).toHaveBeenCalledTimes(1);
    const next = {
      ...value,
      skill_review_2: { kind: 'skill', id: 'custom-review' },
      quick_api_tickets: { kind: 'quick_api', id: api },
    } as const;
    expect(onChange).toHaveBeenCalledWith(next);
    expect(steps[0].json_data_payload.tools).toEqual(['custom-review', 'custom-review']);
    rerender(<WorkflowRefsCard {...props} options={loaded} value={next} />);
    expect(screen.queryByTestId('adopt-refs')).toBeNull();
  });

  it('ignores partial IDs, unknown IDs, typed fields and objects already bound under another name', () => {
    const steps = [{
      exec_stdin: "startswith('custom-rev') custom-review-v2 pre-custom-review custom-elsewhere",
      skill_ids: ['custom-review'],
    }];
    expect(suggestedWorkflowRefs(options, {}, steps)).toEqual([]);
    expect(suggestedWorkflowRefs(options, { alias: { kind: 'skill', id: 'custom-review' } },
      [{ prompt_template: 'Use custom-review.' }])).toEqual([]);
  });

  it('finds whole IDs after a newline or tab in raw prompts, scripts, JSON keys and values', () => {
    const skill = ['prompt', 'script', 'key', 'value'].map(label => ({ id: 'custom-' + label, label }));
    const result = suggestedWorkflowRefs({ ...options, skill }, {}, [{
      prompt_template: 'Use:\ncustom-prompt',
      exec_stdin: '- x\tcustom-script',
      json_data_payload: { 'First\ncustom-key': ['Next\tcustom-value'] },
    }]);
    expect(result.map(([, ref]) => ref.id)).toEqual(skill.map(item => item.id));
  });

  it('respects the 32-ref limit and keeps generated names valid even for long labels', () => {
    const value = Object.fromEntries(Array.from({ length: 31 }, (_, n) =>
      ['page_' + n, { kind: 'page' as const, id: 'page-' + n }]));
    const skill = ['first', 'second'].map(id => ({ id: 'custom-' + id, label: 'A'.repeat(90) }));
    const steps = [{ json_data_payload: { 'custom-first': ['custom-second'] } }];
    const proposed = suggestedWorkflowRefs({ ...options, skill }, value, steps);
    expect(proposed).toHaveLength(1);
    expect(isValidRefName(proposed[0][0])).toBe(true);
    expect(suggestedWorkflowRefs({ ...options, skill }, { ...value, ...Object.fromEntries(proposed) }, steps)).toEqual([]);
    render(<WorkflowRefsCard value={{ ...value, ...Object.fromEntries(proposed) }} options={{ ...options, skill }} onChange={vi.fn()} t={t} />);
    expect(screen.getByText('wiz.refs.full:32')).toBeVisible();
  });

  it('adds a named ref to the picked object and shows how steps read it', () => {
    const onChange = vi.fn();
    render(<WorkflowRefsCard value={{}} onChange={onChange} options={options} t={t} />);
    fireEvent.click(screen.getByRole('button', { name: /wiz\.refs\.title/ }));
    const add = screen.getByRole('button', { name: /wiz\.refs\.add/ });
    expect(add).toBeDisabled();
    fireEvent.change(screen.getByLabelText('wiz.refs.name'), { target: { value: 'board' } });
    const object = screen.getByLabelText('wiz.refs.object');
    expect(screen.queryByRole('option', { name: 'Not referable' })).toBeNull();
    fireEvent.change(object, { target: { value: 'page-1' } });
    fireEvent.click(add);
    expect(onChange).toHaveBeenLastCalledWith({ board: { kind: 'page', id: 'page-1' } });
  });

  it('lists existing refs with their placeholder and env name, and removes one', () => {
    const onChange = vi.fn();
    render(<WorkflowRefsCard
      value={{ board: { kind: 'page', id: 'page-1' }, review: { kind: 'skill', id: 'custom-gone' } }}
      onChange={onChange} options={options} t={t} />);
    expect(screen.getByText('{{refs.board}}')).toBeInTheDocument();
    expect(screen.getByText('KRONN_REF_BOARD')).toBeInTheDocument();
    expect(screen.getByText('Équipe 🦀', { selector: 'span' })).toBeInTheDocument();
    expect(screen.getByText('custom-gone')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'wiz.refs.remove:board' }));
    expect(onChange).toHaveBeenLastCalledWith({ review: { kind: 'skill', id: 'custom-gone' } });
  });

  it('refuses an invalid or duplicate name', () => {
    render(<WorkflowRefsCard value={{ board: { kind: 'page', id: 'page-1' } }} onChange={vi.fn()} options={options} t={t} />);
    const name = screen.getByLabelText('wiz.refs.name');
    fireEvent.change(name, { target: { value: 'Board' } });
    expect(screen.getByRole('alert')).toHaveTextContent('wiz.refs.invalidName');
    fireEvent.change(name, { target: { value: 'board' } });
    expect(screen.getByRole('alert')).toHaveTextContent('wiz.refs.duplicate');
    expect(screen.getByRole('button', { name: /wiz\.refs\.add/ })).toBeDisabled();
  });

  it('follows the backend charset rules', () => {
    expect(isValidRefName('page_2')).toBe(true);
    expect(isValidRefName('2page')).toBe(false);
    expect(isValidRefName(`a${'b'.repeat(41)}`)).toBe(false);
    expect(isSafeRefId('550e8400-e29b-41d4-a716-446655440000')).toBe(true);
    expect(isSafeRefId('-rf')).toBe(false);
    expect(isSafeRefId('a;b')).toBe(false);
  });
});
