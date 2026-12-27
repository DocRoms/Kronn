import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { useDirtyForm } from '../useDirtyForm';
import { guardOpenForms, hasUnsavedForm } from '../../lib/unsavedForms';

vi.mock('../../lib/I18nContext', () => ({ useT: () => ({ t: (key: string) => key, locale: 'en' }) }));

function Form({ save, onClose, start = 'a', resetKey }: {
  save?: (() => Promise<boolean>) | undefined; onClose: () => void; start?: string; resetKey?: string;
}) {
  const [value, setValue] = useState(start);
  const form = useDirtyForm({ current: { value }, save, resetKey });
  return (
    <div {...form.track}>
      {form.dialog}
      <input aria-label="value" value={value} onChange={event => setValue(event.target.value)} />
      <button onClick={() => form.guard(onClose)}>cancel</button>
    </div>
  );
}
const type = (value: string) => fireEvent.change(screen.getByLabelText('value'), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }));
const unload = () => {
  const event = new Event('beforeunload', { cancelable: true });
  window.dispatchEvent(event);
  return event.defaultPrevented;
};

describe('useDirtyForm (KT-1909)', () => {
  it('asks nothing on an untouched form, nor once the input is back to its start', () => {
    const onClose = vi.fn();
    render(<Form onClose={onClose} />);
    press('cancel');
    expect(onClose).toHaveBeenCalledTimes(1);
    type('b');
    expect(unload()).toBe(true);
    type('a');
    expect(unload()).toBe(false);
    press('cancel');
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('takes a default filled in before any input as the start', () => {
    function Late({ onClose }: { onClose: () => void }) {
      const [value, setValue] = useState('');
      const form = useDirtyForm({ current: value });
      return <><button onClick={() => setValue('from the server')}>load</button>
        <div {...form.track}>{form.dialog}<button onClick={() => form.guard(onClose)}>cancel</button></div></>;
    }
    const onClose = vi.fn();
    render(<Late onClose={onClose} />);
    press('load');
    press('cancel');
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('keeps the input on Keep editing and Escape, and leaves on Discard', () => {
    const onClose = vi.fn();
    render(<Form onClose={onClose} />);
    type('b');
    press('cancel');
    expect(screen.queryByRole('button', { name: 'form.unsaved.save' })).toBeNull();
    press('form.unsaved.keep');
    press('cancel');
    fireEvent.keyDown(screen.getByRole('alertdialog'), { key: 'Escape' });
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(screen.getByLabelText('value')).toHaveValue('b');
    expect(onClose).not.toHaveBeenCalled();
    press('cancel');
    press('form.unsaved.discard');
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(hasUnsavedForm()).toBe(false);
    type('c');
    expect(hasUnsavedForm()).toBe(true);
  });

  it('saves then leaves, and stays when the save did not go through', async () => {
    const onClose = vi.fn();
    const save = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
    render(<Form save={save} onClose={onClose} />);
    type('b');
    press('cancel');
    await act(async () => { press('form.unsaved.save'); });
    expect(save).toHaveBeenCalledTimes(1);
    expect(onClose).not.toHaveBeenCalled();
    expect(hasUnsavedForm()).toBe(true);
    press('cancel');
    press('form.unsaved.save');
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it('starts again from what the form shows when its record changes', () => {
    const { rerender } = render(<Form onClose={() => {}} resetKey="one" />);
    type('b');
    expect(hasUnsavedForm()).toBe(true);
    rerender(<Form onClose={() => {}} resetKey="two" />);
    expect(hasUnsavedForm()).toBe(false);
  });

  it('asks for every modified form on screen, and forgets one that left', () => {
    const leave = vi.fn();
    const stay = vi.fn();
    const { unmount } = render(<><Form onClose={() => {}} /></>);
    type('b');
    act(() => guardOpenForms(leave, stay));
    press('form.unsaved.keep');
    expect(stay).toHaveBeenCalledTimes(1);
    unmount();
    guardOpenForms(leave);
    expect(leave).toHaveBeenCalledWith(false);
  });

  it('is frozen while it is saved, so nothing typed meanwhile is lost, and usable again after a refusal', async () => {
    const onClose = vi.fn();
    const answers: ((saved: boolean) => void)[] = [];
    render(<Form onClose={onClose} save={() => new Promise(resolve => { answers.push(resolve); })} />);
    const root = screen.getByLabelText('value').parentElement!;
    type('b');
    press('cancel');
    press('form.unsaved.save');
    expect(root).toHaveAttribute('inert');
    await act(async () => { answers[0]!(false); });
    expect(root).not.toHaveAttribute('inert');
    expect(onClose).not.toHaveBeenCalled();
    expect(hasUnsavedForm()).toBe(true);
    press('cancel');
    press('form.unsaved.save');
    await act(async () => { answers[1]!(true); });
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it('keeps protecting a discarded form when the next one is kept', () => {
    const leave = vi.fn();
    render(<><Form onClose={() => {}} /><Form onClose={() => {}} /></>);
    const [first, second] = screen.getAllByLabelText('value');
    fireEvent.change(first!, { target: { value: 'first' } });
    fireEvent.change(second!, { target: { value: 'second' } });
    act(() => guardOpenForms(leave));
    press('form.unsaved.discard');
    press('form.unsaved.keep');
    fireEvent.change(second!, { target: { value: 'a' } });
    expect(unload()).toBe(true);
    act(() => guardOpenForms(leave));
    press('form.unsaved.discard');
    expect(leave).toHaveBeenCalledTimes(1);
    expect(unload()).toBe(false);
  });
});
