/** KT-2448 — the avatar of a mounted component keeps its object URL, and an
 *  image that does not decode shows the fallback. */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';

const { contacts } = vi.hoisted(() => ({ contacts: { gravatar: vi.fn() } }));
vi.mock('../../lib/api', () => ({ contacts }));

// A fresh module each: the avatar cache is module state.
async function fresh() {
  vi.resetModules();
  const { GravatarAvatar } = await import('../GravatarAvatar');
  const { loadGravatar } = await import('../../lib/gravatar');
  return { GravatarAvatar, loadGravatar };
}

beforeEach(() => {
  contacts.gravatar.mockReset();
  contacts.gravatar.mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
  let n = 0;
  globalThis.URL.createObjectURL = vi.fn(() => `blob:avatar-${++n}`);
  globalThis.URL.revokeObjectURL = vi.fn();
});
afterEach(cleanup);

describe('GravatarAvatar', () => {
  it('keeps the URL of an avatar on screen while 128 others are loaded', async () => {
    const { GravatarAvatar, loadGravatar } = await fresh();
    render(<GravatarAvatar email="mounted@example.test" size={20} alt="avatar" fallback={<span>MO</span>} />);
    const img = await screen.findByRole('img');
    expect(img.getAttribute('src')).toBe('blob:avatar-1');
    for (let i = 0; i < 130; i++) await loadGravatar(`other-${i}@example.test`, 20);
    expect(URL.revokeObjectURL).not.toHaveBeenCalledWith('blob:avatar-1');
    expect(URL.revokeObjectURL).toHaveBeenCalledTimes(3);
  });

  it('shows the fallback when the image does not decode', async () => {
    const { GravatarAvatar } = await fresh();
    render(<GravatarAvatar email="corrupt@example.test" size={20} alt="avatar" fallback={<span>CO</span>} />);
    fireEvent.error(await screen.findByRole('img'));
    expect(screen.queryByRole('img')).toBeNull();
    expect(screen.getByText('CO')).toBeTruthy();
  });
});
