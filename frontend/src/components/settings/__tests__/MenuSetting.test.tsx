import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';
import { MENU_HIDDEN_KEY } from '../../../lib/menuPages';
import { MenuSetting } from '../MenuSetting';

describe('MenuSetting', () => {
  beforeEach(() => localStorage.clear());

  it('switches a button off and on, and leaves Settings alone', () => {
    render(<MenuSetting t={key => key} />);
    expect(screen.getAllByRole('switch')).toHaveLength(8);
    expect(screen.getByRole('switch', { name: 'nav.config' })).toBeDisabled();
    const planning = screen.getByRole('switch', { name: 'nav.planning' });
    fireEvent.click(planning);
    expect(planning).not.toBeChecked();
    expect(localStorage.getItem(MENU_HIDDEN_KEY)).toBe('["planning"]');
    fireEvent.click(planning);
    expect(planning).toBeChecked();
    expect(localStorage.getItem(MENU_HIDDEN_KEY)).toBe('[]');
  });
});
