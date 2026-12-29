import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { StepEditFiles } from '../StepEditFiles';
import { buildBlankStep } from '../../../lib/workflowUiUtils';

const t = (key: string) => key;

describe('StepEditFiles', () => {
  it('is on for a new step, and off for a saved one that never said so', () => {
    const fresh = buildBlankStep(0, 'economy');
    expect(fresh.agent_settings).toEqual({ tier: 'economy', edit_files: true });
    const { rerender } = render(<StepEditFiles step={fresh} isolated onChange={vi.fn()} t={t} />);
    expect(screen.getByRole('checkbox')).toBeChecked();
    rerender(<StepEditFiles step={{ ...fresh, agent_settings: null }} isolated onChange={vi.fn()} t={t} />);
    expect(screen.getByRole('checkbox')).not.toBeChecked();
  });

  it('says a step without its own worktree only reads', () => {
    const onChange = vi.fn();
    const step = buildBlankStep(0, null);
    const { rerender } = render(<StepEditFiles step={step} isolated={false} onChange={onChange} t={t} />);
    expect(screen.getByRole('note')).toHaveTextContent('wf.editFiles.notIsolated');
    rerender(<StepEditFiles step={step} isolated onChange={onChange} t={t} />);
    expect(screen.queryByRole('note')).toBeNull();
    fireEvent.click(screen.getByRole('checkbox'));
    expect(onChange).toHaveBeenCalledWith(false);
  });

  it('is offered only to the agents a sandbox holds', () => {
    const step = { ...buildBlankStep(0, null), agent: 'Vibe' as const };
    const { container } = render(<StepEditFiles step={step} isolated onChange={vi.fn()} t={t} />);
    expect(container).toBeEmptyDOMElement();
  });
});
