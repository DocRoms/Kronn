import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { ContextHelp } from '../ContextHelp';

describe('ContextHelp', () => {
  it('opens on demand and closes with Escape', async () => {
    render(
      <ContextHelp title="Understand this">
        <p>Contextual explanation</p>
      </ContextHelp>,
    );

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Understand this' }));
    expect(screen.getByRole('dialog')).toHaveTextContent('Contextual explanation');
    expect(['normal', '400']).toContain(
      getComputedStyle(screen.getByText('Contextual explanation').parentElement!).fontWeight,
    );

    // Focus moves into the open panel; Escape there closes it.
    await waitFor(() => expect(screen.getByRole('dialog')).toContainElement(document.activeElement as HTMLElement));
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Understand this' })).toHaveFocus());
  });

  it('KT-2327: opens in <body> at a fixed place under its trigger, out of a sidebar that clips', () => {
    render(
      <aside style={{ overflow: 'hidden', width: 80 }} data-testid="sidebar">
        <ContextHelp title="Help">
          <p>Details</p>
        </ContextHelp>
      </aside>,
    );
    const trigger = screen.getByRole('button', { name: 'Help' });
    trigger.getBoundingClientRect = () => ({ top: 64, bottom: 98, left: 213, right: 247, width: 34, height: 34, x: 213, y: 64, toJSON: () => ({}) });
    fireEvent.click(trigger);

    const panel = screen.getByRole('dialog');
    expect(screen.getByTestId('sidebar')).not.toContainElement(panel);
    expect(panel.parentElement).toBe(document.body);
    expect(panel.style.position).toBe('fixed');
    expect(panel.style.top).toBe('102px');
    expect(panel.style.left).toBe('213px');
  });

  it('closes when the user clicks outside', () => {
    render(
      <div>
        <ContextHelp title="Help">
          <p>Details</p>
        </ContextHelp>
        <button type="button">Outside</button>
      </div>,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Help' }));
    fireEvent.pointerDown(screen.getByRole('button', { name: 'Outside' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
});
