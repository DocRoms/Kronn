import { describe, expect, it } from 'vitest';
import { firstFreeLabel, labelKey } from '../mcpPageHelpers';

describe('firstFreeLabel (KT-2333)', () => {
  it('keeps the name when no plugin holds it', () => {
    expect(firstFreeLabel('GitHub', ['Jira'])).toBe('GitHub');
  });

  it('takes the first free number, not the count plus one', () => {
    // Two GitHub plugins, « GitHub (2) » removed since: the count would say 3.
    expect(firstFreeLabel('GitHub', ['GitHub', 'GitHub (3)'])).toBe('GitHub (2)');
    expect(firstFreeLabel('GitHub', ['GitHub', 'GitHub (2)', 'GitHub (3)'])).toBe('GitHub (4)');
  });

  it('compares names as the server keys them', () => {
    expect(labelKey('My  Server!')).toBe('my-server');
    expect(firstFreeLabel('github', ['GitHub'])).toBe('github (2)');
    expect(firstFreeLabel('Données', ['données'])).toBe('Données (2)');
  });
});
