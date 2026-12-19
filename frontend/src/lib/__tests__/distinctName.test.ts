import { describe, expect, it } from 'vitest';
import { distinctName } from '../distinctName';

// KT-2329 — an import or a copy never lands under a name another item bears.
describe('distinctName', () => {
  it('keeps a free name', () => {
    expect(distinctName('Deploy', ['Build'])).toBe('Deploy');
  });

  it('numbers a taken name from 2, skipping the numbers already taken', () => {
    expect(distinctName('Deploy', ['Deploy'])).toBe('Deploy (2)');
    expect(distinctName('Deploy', ['Deploy', 'Deploy (2)', 'Deploy (3)'])).toBe('Deploy (4)');
  });
});
