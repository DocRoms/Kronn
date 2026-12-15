import { useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { SearchableSelect, type SearchableSelectOption } from '../SearchableSelect';

const baseProps = {
  label: 'Model',
  placeholder: 'Search models…',
  emptyLabel: 'No matching model',
  clearLabel: 'Automatic',
};

/** Sets the window's height for one test; the returned function puts the previous one back. */
function setInnerHeight(value: number): () => void {
  const saved = Object.getOwnPropertyDescriptor(window, 'innerHeight');
  Object.defineProperty(window, 'innerHeight', { configurable: true, value });
  return () => {
    if (saved) Object.defineProperty(window, 'innerHeight', saved);
    else Reflect.deleteProperty(window, 'innerHeight');
  };
}

describe('SearchableSelect', () => {
  it('filters a large model catalogue and selects the exact result', () => {
    const onChange = vi.fn();
    const options = Array.from({ length: 400 }, (_, index) => ({
      value: `provider/model-${index}`,
      label: `provider/model-${index}`,
    }));
    render(<SearchableSelect {...baseProps} value="" options={options} onChange={onChange} />);

    const input = screen.getByRole('combobox', { name: 'Model' });
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'model-396' } });

    expect(screen.getByRole('option', { name: 'provider/model-396' })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: 'provider/model-12' })).toBeNull();
    fireEvent.click(screen.getByRole('option', { name: 'provider/model-396' }));
    expect(onChange).toHaveBeenCalledWith('provider/model-396');
  });

  it('skips disabled options with the keyboard', () => {
    const onChange = vi.fn();
    const options: SearchableSelectOption[] = [
      { value: 'blocked', label: 'Blocked', disabled: true },
      { value: 'ready', label: 'Ready' },
    ];
    render(<SearchableSelect {...baseProps} value="" options={options} onChange={onChange} />);

    const input = screen.getByRole('combobox', { name: 'Model' });
    fireEvent.focus(input);
    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.keyDown(input, { key: 'Enter' });

    expect(onChange).toHaveBeenCalledWith('ready');
  });

  it('clears a controlled selection without leaving stale search text', () => {
    function Harness() {
      const [value, setValue] = useState('selected');
      return (
        <SearchableSelect
          {...baseProps}
          value={value}
          options={[{ value: 'selected', label: 'Selected' }]}
          onChange={setValue}
        />
      );
    }
    render(<Harness />);

    expect(screen.getByRole('combobox', { name: 'Model' })).toHaveValue('Selected');
    fireEvent.click(screen.getByRole('button', { name: 'Automatic' }));
    expect(screen.getByRole('combobox', { name: 'Model' })).toHaveValue('');
  });

  it('opens upward when there is not enough room below the control', () => {
    const rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
      top: 700,
      bottom: 735,
      left: 0,
      right: 300,
      width: 300,
      height: 35,
      x: 0,
      y: 700,
      toJSON: () => ({}),
    });
    const restoreHeight = setInnerHeight(800);
    try {
      render(
        <SearchableSelect
          {...baseProps}
          value=""
          options={[{ value: 'model', label: 'Model' }]}
          onChange={vi.fn()}
        />,
      );

      const input = screen.getByRole('combobox', { name: 'Model' });
      fireEvent.focus(input);
      expect(input.closest('.searchable-select')).toHaveAttribute('data-placement', 'top');
    } finally {
      restoreHeight();
      rectSpy.mockRestore();
    }
  });

  it('stops a menu flipped upward under the app bar, its list scrolling inside (KT-2394)', () => {
    // 767×480: the control sits low, the bar covers the window's top 65px.
    const rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
      top: 280, bottom: 316, left: 0, right: 300, width: 300, height: 36, x: 0, y: 280, toJSON: () => ({}),
    });
    const restoreHeight = setInnerHeight(480);
    const open = () => {
      const view = render(<SearchableSelect {...baseProps} value="" options={[{ value: 'model', label: 'Model' }]} onChange={vi.fn()} />);
      const input = screen.getByRole('combobox', { name: 'Model' });
      fireEvent.focus(input);
      const root = input.closest('.searchable-select');
      const placed = { placement: root?.getAttribute('data-placement'), maxHeight: screen.getByRole('listbox').style.maxHeight };
      view.unmount();
      return placed;
    };
    try {
      // Without a bar the menu may rise to the window's top (its cap: half the window).
      expect(open()).toEqual({ placement: 'top', maxHeight: '240px' });
      document.documentElement.style.setProperty('--app-bar-h', '65px');
      // Under a bar it ends 13px under it: 280 − 65 − 13.
      expect(open()).toEqual({ placement: 'top', maxHeight: '202px' });
    } finally {
      document.documentElement.style.removeProperty('--app-bar-h');
      restoreHeight();
      rectSpy.mockRestore();
    }
  });

  it('stops a menu opened downward above the actions a page pins at the bottom (KT-2394)', () => {
    // 480px high, a 65px bar: the control at 200-236, below it the most room.
    const rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
      top: 200, bottom: 236, left: 0, right: 300, width: 300, height: 36, x: 0, y: 200, toJSON: () => ({}),
    });
    const restoreHeight = setInnerHeight(480);
    const open = () => {
      const view = render(<SearchableSelect {...baseProps} value="" options={[{ value: 'model', label: 'Model' }]} onChange={vi.fn()} />);
      const input = screen.getByRole('combobox', { name: 'Model' });
      fireEvent.focus(input);
      const placed = { placement: input.closest('.searchable-select')?.getAttribute('data-placement'), maxHeight: screen.getByRole('listbox').style.maxHeight };
      view.unmount();
      return placed;
    };
    try {
      document.documentElement.style.setProperty('--app-bar-h', '65px');
      // 480 − 236 − 13.
      expect(open()).toEqual({ placement: 'bottom', maxHeight: '231px' });
      // The wizard pins its actions over the bottom 64px: 480 − 64 − 236 − 13.
      document.documentElement.style.scrollPaddingBottom = '64px';
      expect(open()).toEqual({ placement: 'bottom', maxHeight: '167px' });
    } finally {
      document.documentElement.style.removeProperty('scroll-padding-bottom');
      document.documentElement.style.removeProperty('--app-bar-h');
      restoreHeight();
      rectSpy.mockRestore();
    }
  });

  it('brings a control with too little room on either side to the top once per opening, then places the list (KT-2394)', () => {
    // 568×320 under a 65px bar: the control at 160-200 leaves 82px above, 107px below.
    let top = 160;
    const rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(() => ({
      top, bottom: top + 40, left: 0, right: 300, width: 300, height: 40, x: 0, y: top, toJSON: () => ({}),
    }));
    // The page's top scroll padding stops the control under the bar.
    const scrollIntoView = vi.fn(() => { top = 73; });
    const saved = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollIntoView');
    Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, value: scrollIntoView });
    const restoreHeight = setInnerHeight(320);
    document.documentElement.style.setProperty('--app-bar-h', '65px');
    // What the window shows at the control's top edge: the app bar once the scroll left it under it.
    const bar = document.body.appendChild(document.createElement('nav'));
    bar.className = 'dash-nav';
    const barTab = bar.appendChild(document.createElement('button'));
    const savedHit = Object.getOwnPropertyDescriptor(document, 'elementFromPoint');
    const elementFromPoint = vi.fn((_x: number, y: number) => (y < 65 ? barTab : null));
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: elementFromPoint });
    const scrollBy = vi.spyOn(window, 'scrollBy').mockImplementation(((_x: number, y: number) => { top -= y; }) as typeof window.scrollBy);
    try {
      render(
        <SearchableSelect
          {...baseProps}
          value=""
          options={[{ value: 'alpha', label: 'Alpha' }, { value: 'beta', label: 'Beta' }]}
          onChange={vi.fn()}
        />,
      );
      const input = screen.getByRole('combobox', { name: 'Model' });
      const root = input.closest('.searchable-select');
      fireEvent.focus(input);
      expect(scrollIntoView.mock.contexts).toEqual([root]);
      expect(scrollIntoView).toHaveBeenCalledWith({ block: 'start' });
      // Placed from where the scroll left it: below, capped at half the window (not 107px).
      expect(root).toHaveAttribute('data-placement', 'bottom');
      expect(screen.getByRole('listbox').style.maxHeight).toBe('160px');
      // The same opening re-places as the user types, without scrolling again.
      top = 160;
      fireEvent.change(input, { target: { value: 'al' } });
      fireEvent.scroll(window);
      expect(scrollIntoView).toHaveBeenCalledTimes(1);
      expect(screen.getByRole('listbox').style.maxHeight).toBe('107px');
      // A new opening may scroll once more.
      fireEvent.blur(input);
      fireEvent.focus(input);
      expect(scrollIntoView).toHaveBeenCalledTimes(2);
      // A list that fits as it is moves nothing: two 30px rows under the control.
      fireEvent.blur(input);
      top = 160;
      Object.defineProperty(HTMLElement.prototype, 'scrollHeight', { configurable: true, get: () => 60 });
      fireEvent.focus(input);
      expect(scrollIntoView).toHaveBeenCalledTimes(2);
      expect(root).toHaveAttribute('data-placement', 'bottom');
      Reflect.deleteProperty(HTMLElement.prototype, 'scrollHeight');
      // A page without a top scroll padding: the scroll leaves the control under the
      // bar, so the window steps back until it sits 13px below it.
      fireEvent.blur(input);
      scrollIntoView.mockImplementation(() => { top = 0; });
      fireEvent.focus(input);
      expect(elementFromPoint).toHaveBeenLastCalledWith(150, 1);
      expect(scrollBy).toHaveBeenCalledWith(0, -78);
      expect(top).toBe(78);
      expect(screen.getByRole('listbox').style.maxHeight).toBe('160px');
    } finally {
      scrollBy.mockRestore();
      Reflect.deleteProperty(HTMLElement.prototype, 'scrollHeight');
      if (saved) Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', saved);
      else delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView;
      if (savedHit) Object.defineProperty(document, 'elementFromPoint', savedHit);
      else Reflect.deleteProperty(document, 'elementFromPoint');
      bar.remove();
      document.documentElement.style.removeProperty('--app-bar-h');
      restoreHeight();
      rectSpy.mockRestore();
    }
  });

  it('leaves the page behind a dialog in place when its control reaches the top (KT-2394)', () => {
    // A dialog over the bar (TaskLaunchDialog's model picker): its own scroll brings the
    // control to the window's top, where the dialog, not the bar, is what shows.
    let top = 160;
    const rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(() => ({
      top, bottom: top + 40, left: 0, right: 300, width: 300, height: 40, x: 0, y: top, toJSON: () => ({}),
    }));
    const scrollIntoView = vi.fn(() => { top = 0; });
    const saved = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollIntoView');
    Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', { configurable: true, value: scrollIntoView });
    const restoreHeight = setInnerHeight(320);
    document.documentElement.style.setProperty('--app-bar-h', '65px');
    const bar = document.body.appendChild(document.createElement('nav'));
    bar.className = 'dash-nav';
    const savedHit = Object.getOwnPropertyDescriptor(document, 'elementFromPoint');
    const scrollBy = vi.spyOn(window, 'scrollBy').mockImplementation(() => {});
    try {
      render(
        <div role="dialog" aria-modal="true">
          <SearchableSelect {...baseProps} value="" options={[{ value: 'alpha', label: 'Alpha' }]} onChange={vi.fn()} />
        </div>,
      );
      const input = screen.getByRole('combobox', { name: 'Model' });
      Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: vi.fn(() => input) });
      fireEvent.focus(input);
      expect(scrollIntoView).toHaveBeenCalledWith({ block: 'start' });
      expect(scrollBy).not.toHaveBeenCalled();
      expect(input.closest('.searchable-select')).toHaveAttribute('data-placement', 'bottom');
    } finally {
      scrollBy.mockRestore();
      if (savedHit) Object.defineProperty(document, 'elementFromPoint', savedHit);
      else Reflect.deleteProperty(document, 'elementFromPoint');
      bar.remove();
      document.documentElement.style.removeProperty('--app-bar-h');
      restoreHeight();
      if (saved) Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', saved);
      else delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView;
      rectSpy.mockRestore();
    }
  });

  it('offers no free-text entry unless allowCustomValue is set (KT-531)', () => {
    const onChange = vi.fn();
    render(
      <SearchableSelect
        {...baseProps}
        value=""
        options={[{ value: 'known-model', label: 'Known model' }]}
        onChange={onChange}
      />,
    );

    const input = screen.getByRole('combobox', { name: 'Model' });
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'unlisted-model' } });

    expect(screen.queryByRole('option', { name: 'unlisted-model' })).toBeNull();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(onChange).not.toHaveBeenCalled();
  });

  it('lets a typed id that matches nothing be confirmed via Enter (KT-531 unknown modality)', () => {
    const onChange = vi.fn();
    render(
      <SearchableSelect
        {...baseProps}
        value=""
        options={[{ value: 'known-model', label: 'Known model' }]}
        onChange={onChange}
        allowCustomValue
        customValueHint="Not verified"
      />,
    );

    const input = screen.getByRole('combobox', { name: 'Model' });
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'nvidia/unlisted-model' } });

    const custom = screen.getByRole('option', { name: 'nvidia/unlisted-model — Not verified' });
    expect(custom).toHaveAttribute('data-custom', 'true');
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(onChange).toHaveBeenCalledWith('nvidia/unlisted-model');
  });

  it('lets a typed id that matches nothing be confirmed via click', () => {
    const onChange = vi.fn();
    render(
      <SearchableSelect
        {...baseProps}
        value=""
        options={[{ value: 'known-model', label: 'Known model' }]}
        onChange={onChange}
        allowCustomValue
      />,
    );

    const input = screen.getByRole('combobox', { name: 'Model' });
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'custom-id' } });
    fireEvent.click(screen.getByRole('option', { name: 'custom-id' }));

    expect(onChange).toHaveBeenCalledWith('custom-id');
  });

  it('does not duplicate an existing option as a free-text entry', () => {
    render(
      <SearchableSelect
        {...baseProps}
        value=""
        options={[{ value: 'known-model', label: 'Known model' }]}
        onChange={vi.fn()}
        allowCustomValue
      />,
    );

    const input = screen.getByRole('combobox', { name: 'Model' });
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'Known model' } });

    expect(screen.getAllByRole('option')).toHaveLength(1);
  });
});
