import { describe, expect, it } from 'vitest';
import { requireAt } from './requireAt';

describe('requireAt', () => {
  it('accepts falsy values and offsets from the end', () => {
    expect(requireAt([0, 1], 0)).toBe(0);
    expect(requireAt([true, false], -1)).toBe(false);
  });

  it('fails on an absent entry before a negative assertion can pass', () => {
    expect(() => requireAt([], 0)).toThrow('index 0');
    expect(() => requireAt(new Array<string>(2), 1)).toThrow('index 1');
  });
});
