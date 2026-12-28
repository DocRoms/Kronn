import { requireAt } from '../../test/requireAt';
import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, act } from '@testing-library/react';
import { Button } from '../../components/ui/Button';
import { useSolidButtonCheck } from '../useSolidButtonCheck';
import { solidButtonsByScope, visibleSolidButtons } from '../../lib/solidButtons';

function Screen({ solid, enabled = true, modal = false }: { solid: number; enabled?: boolean; modal?: boolean }) {
  useSolidButtonCheck(enabled);
  return (
    <>
      {Array.from({ length: solid }, (_, i) => <Button key={i} variant="primary">{`Go ${i}`}</Button>)}
      <Button>Neutral</Button>
      {modal && <div role="dialog" aria-modal="true"><Button variant="primary">Save</Button></div>}
    </>
  );
}

const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(400); });

describe('useSolidButtonCheck (KT-1899)', () => {
  afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

  it('stays quiet with one solid button', async () => {
    vi.useFakeTimers();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    render(<Screen solid={1} />);
    await settle();
    expect(warn).not.toHaveBeenCalled();
  });

  it('warns once when a second solid button shows, naming both', async () => {
    vi.useFakeTimers();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { rerender } = render(<Screen solid={1} />);
    await settle();
    rerender(<Screen solid={2} />);
    await settle();
    expect(warn).toHaveBeenCalledTimes(1);
    expect(requireAt(warn.mock.calls, 0)[0]).toContain('2 solid buttons');
    expect(requireAt(warn.mock.calls, 0)[1]).toEqual(['Go 0', 'Go 1']);
  });

  it('counts an open modal dialog as its own screen', async () => {
    vi.useFakeTimers();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    render(<Screen solid={1} modal />);
    await settle();
    expect(warn).not.toHaveBeenCalled();
    expect(visibleSolidButtons().map(b => b.textContent)).toEqual(['Save']);
  });

  it('counts each data-solid-scope on its own, and warns for a crowded one', async () => {
    vi.useFakeTimers();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    function Sections({ crowded }: { crowded: boolean }) {
      useSolidButtonCheck(true);
      return (
        <>
          <section data-solid-scope><Button variant="primary">Save A</Button></section>
          <section data-solid-scope>
            <Button variant="primary">Save B</Button>
            {crowded && <Button variant="primary">Test B</Button>}
          </section>
        </>
      );
    }
    const { rerender } = render(<Sections crowded={false} />);
    await settle();
    expect(warn).not.toHaveBeenCalled();
    expect(solidButtonsByScope().map(group => group.length)).toEqual([1, 1]);
    rerender(<Sections crowded />);
    await settle();
    expect(warn).toHaveBeenCalledTimes(1);
    expect(requireAt(warn.mock.calls, 0)[1]).toEqual(['Save B', 'Test B']);
  });

  it('ignores hidden buttons and does nothing when disabled', async () => {
    vi.useFakeTimers();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    render(<><Screen solid={1} enabled={false} /><div hidden><Button variant="primary">Hidden</Button></div><Button variant="primary">Other</Button></>);
    await settle();
    expect(warn).not.toHaveBeenCalled();
    expect(visibleSolidButtons()).toHaveLength(2);
  });
});
