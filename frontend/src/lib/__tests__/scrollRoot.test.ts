import { afterEach, describe, expect, it } from 'vitest';
import { scrollRoot } from '../scrollRoot';

describe('scrollRoot', () => {
  afterEach(() => { document.body.innerHTML = ''; });

  it('is the nearest box that scrolls, not a clipped one', () => {
    document.body.innerHTML =
      '<div id="far" style="overflow-y:auto"><div id="near" style="overflow-y:scroll"><div style="overflow-y:hidden"><i></i></div></div></div>';
    expect(scrollRoot(document.querySelector('i')!)?.id).toBe('near');
  });

  it('is the window when nothing scrolls around it', () => {
    document.body.innerHTML = '<div><i></i></div>';
    expect(scrollRoot(document.querySelector('i')!)).toBeNull();
  });
});
