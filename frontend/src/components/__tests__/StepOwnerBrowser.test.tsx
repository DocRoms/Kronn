import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, within, waitFor } from '@testing-library/react';
import { StepOwnerBrowser } from '../workflows/StepOwnerBrowser';
import type { WorkflowStep } from '../../types/generated';

const t = (key: string) => key;
const step = (agent: string, on = false) =>
  ({ name: 's', agent, agent_settings: on ? { owner_browser: true } : null }) as unknown as WorkflowStep;
const toggle = () => screen.getByTestId('wf-step-owner-browser-toggle') as HTMLInputElement;

afterEach(() => vi.unstubAllGlobals());

describe('StepOwnerBrowser', () => {
  it('asks for a confirmation in a dialog before turning the browser on, and does nothing when declined', async () => {
    const onChange = vi.fn();
    render(<StepOwnerBrowser step={step('ClaudeCode')} onChange={onChange} t={t} inDocker={false} />);
    fireEvent.click(toggle());
    let dialog = await screen.findByRole('alertdialog');
    expect(within(dialog).getByText('wf.ownerBrowser.confirm')).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.click(toggle());
    dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.ownerBrowser.confirmAction' }));
    await waitFor(() => expect(onChange).toHaveBeenCalledWith(true));
  });

  it('turns it off without a confirmation', () => {
    const onChange = vi.fn();
    render(<StepOwnerBrowser step={step('ClaudeCode', true)} onChange={onChange} t={t} inDocker={false} />);
    expect(toggle().checked).toBe(true);
    fireEvent.click(toggle());
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(onChange).toHaveBeenCalledWith(false);
  });

  it('is unavailable under Docker, with the reason', () => {
    render(<StepOwnerBrowser step={step('ClaudeCode')} onChange={vi.fn()} t={t} inDocker />);
    expect(toggle().disabled).toBe(true);
    expect(screen.getByTestId('wf-step-owner-browser-reason').textContent).toBe('wf.ownerBrowser.docker');
  });

  it('is unavailable for an agent with no adapter, with the reason', () => {
    render(<StepOwnerBrowser step={step('Codex')} onChange={vi.fn()} t={t} inDocker={false} />);
    expect(toggle().disabled).toBe(true);
    expect(screen.getByTestId('wf-step-owner-browser-reason').textContent).toBe('wf.ownerBrowser.noAdapter');
  });
});
