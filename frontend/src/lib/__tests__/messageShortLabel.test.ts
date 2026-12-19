// KT-2353 — the message id pill names the message, not the kind of id Kronn
// composed for it.
import { describe, expect, it } from 'vitest';
import { messageShortLabel } from '../discussionUiUtils';

describe('messageShortLabel', () => {
  it('keeps the head of a plain id', () => {
    expect(messageShortLabel('5d1e2f3a-0b4c-4d6e-8f70-9a1b2c3d4e5f')).toBe('#5d1e2f3a');
    expect(messageShortLabel('nul-error')).toBe('#nul-erro');
  });

  it('shows the last part of a composed id that tells two messages apart', () => {
    expect(messageShortLabel('kronn-publish:7c9e6679-7425-40de-944b-e07fc1f90ae7:3f2a9b0c41d7e8a5')).toBe('#3f2a9b0c');
    expect(messageShortLabel('kronn-published:0b8f2c1d-6a4e-4f3b-9c2d-1e0f9a8b7c6d')).toBe('#0b8f2c1d');
    expect(messageShortLabel('scope-grant:abcd1234-56')).toBe('#abcd1234');
    // An attempt number is too short to tell: the execution it belongs to does.
    expect(messageShortLabel('delivery-summary:9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b:2')).toBe('#9e8d7c6b');
  });

  it('skips a state word for the id before it', () => {
    expect(messageShortLabel('orch-principal-terminal:9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b:Cancelled')).toBe('#9e8d7c6b');
    expect(messageShortLabel('orch-campaign-gate:0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d:9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b:awaiting:1'))
      .toBe('#9e8d7c6b');
  });

  it('keeps the last long part when no part carries a digit', () => {
    expect(messageShortLabel('kronn-note:abcdefghij:short')).toBe('#abcdefgh');
    expect(messageShortLabel('kronn-note:ab')).toBe('#ab');
  });

  it('reads an all-letter fingerprint as the card\'s own part, not the room before it', () => {
    expect(messageShortLabel('kronn-publish:7c9e6679-7425-40de-944b-e07fc1f90ae7:abcdefabcdefabcd')).toBe('#abcdefab');
  });

  it('shows a composed id of short parts whole, not its last digit', () => {
    expect(messageShortLabel('delivery-summary:exec-1:0')).toBe('#exec-1:0');
  });
});
