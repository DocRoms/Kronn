import { requireAt } from '../../test/requireAt';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { renderHook, act } from '@testing-library/react';
import { base64Url, resetWebSocketForTests, useWebSocket } from '../useWebSocket';

// Mock API runtime configuration
import { getApiBase, getAuthToken } from '../../lib/api';
vi.mock('../../lib/api', () => ({
  getAuthToken: vi.fn(() => null),
  getApiBase: vi.fn(() => ''),
}));

// ─── Mock WebSocket ──────────────────────────────────────────────────────

class MockWebSocket {
  static instances: MockWebSocket[] = [];
  url: string;
  protocols: string[] | undefined;
  readyState = 0; // CONNECTING
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  sent: string[] = [];

  constructor(url: string, protocols?: string[]) {
    this.url = url;
    this.protocols = protocols;
    MockWebSocket.instances.push(this);
  }

  send(data: string) {
    this.sent.push(data);
  }

  close() {
    this.readyState = 3; // CLOSED
    this.onclose?.();
  }

  // Test helpers
  simulateOpen() {
    this.readyState = 1; // OPEN
    this.onopen?.();
  }

  simulateMessage(data: string) {
    this.onmessage?.({ data });
  }

  static readonly OPEN = 1;
}

describe('useWebSocket', () => {
  let originalWebSocket: typeof WebSocket;

  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllTimers();
    MockWebSocket.instances = [];
    // The connection is process-wide: what an earlier spec left must not show here.
    resetWebSocketForTests();
    originalWebSocket = globalThis.WebSocket;
    (globalThis as any).WebSocket = MockWebSocket;
    vi.mocked(getApiBase).mockReturnValue('');
  });

  afterEach(() => {
    // Tear the connection down while the fake timers and the mock socket are
    // still installed, so the last spec of the file leaves nothing behind.
    resetWebSocketForTests();
    vi.clearAllTimers();
    vi.useRealTimers();
    globalThis.WebSocket = originalWebSocket;
  });

  it('connects on mount and reports connected status', () => {
    const handler = vi.fn();
    const { result } = renderHook(() => useWebSocket(handler));

    expect(result.current.connected).toBe(false);
    expect(result.current.connectionState).toBe('connecting');
    expect(MockWebSocket.instances).toHaveLength(1);

    // Simulate open
    act(() => {
      requireAt(MockWebSocket.instances, 0).simulateOpen();
    });

    expect(result.current.connected).toBe(true);
    expect(result.current.connectionState).toBe('connected');
  });

  it('uses the configured desktop backend for WebSocket traffic', () => {
    vi.mocked(getApiBase).mockReturnValue('http://127.0.0.1:43140');
    renderHook(() => useWebSocket(vi.fn()));

    expect(requireAt(MockWebSocket.instances, 0).url).toBe('ws://127.0.0.1:43140/api/ws');
  });

  it('calls onConnect on the first connect AND on every reconnect (re-sync hook)', () => {
    const handler = vi.fn();
    const onConnect = vi.fn();
    renderHook(() => useWebSocket(handler, onConnect));

    // First connect → re-sync once.
    act(() => { requireAt(MockWebSocket.instances, 0).simulateOpen(); });
    expect(onConnect).toHaveBeenCalledTimes(1);

    // Drop the socket → backoff (1s) → a new socket → re-sync AGAIN (this is
    // what catches messages/presence missed during a backend rebuild).
    act(() => { requireAt(MockWebSocket.instances, 0).close(); });
    act(() => { vi.advanceTimersByTime(1000); });
    expect(MockWebSocket.instances).toHaveLength(2);
    act(() => { requireAt(MockWebSocket.instances, 1).simulateOpen(); });
    expect(onConnect).toHaveBeenCalledTimes(2);
  });

  it('dispatches parsed WsMessage to handler', () => {
    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());

    const presenceMsg = JSON.stringify({
      type: 'presence',
      from_pseudo: 'PeerAlpha',
      from_invite_code: 'kronn:PeerAlpha@100.64.1.5:3456',
      online: true,
    });

    act(() => ws.simulateMessage(presenceMsg));

    expect(handler).toHaveBeenCalledWith({
      type: 'presence',
      from_pseudo: 'PeerAlpha',
      from_invite_code: 'kronn:PeerAlpha@100.64.1.5:3456',
      online: true,
    });
  });

  it('uses the latest handlers without reconnecting the socket', () => {
    const firstMessage = vi.fn();
    const secondMessage = vi.fn();
    const firstConnect = vi.fn();
    const secondConnect = vi.fn();
    const { rerender } = renderHook(
      ({ onMessage, onConnect }) => useWebSocket(onMessage, onConnect),
      { initialProps: { onMessage: firstMessage, onConnect: firstConnect } },
    );
    const socket = requireAt(MockWebSocket.instances, 0);

    rerender({ onMessage: secondMessage, onConnect: secondConnect });
    act(() => socket.simulateOpen());
    act(() => socket.simulateMessage(JSON.stringify({ type: 'pong', timestamp: 42 })));

    expect(MockWebSocket.instances).toHaveLength(1);
    expect(firstConnect).not.toHaveBeenCalled();
    expect(secondConnect).toHaveBeenCalledTimes(1);
    expect(firstMessage).not.toHaveBeenCalled();
    expect(secondMessage).toHaveBeenCalledWith({ type: 'pong', timestamp: 42 });
  });

  it('ignores non-JSON messages', () => {
    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());
    act(() => ws.simulateMessage('not json'));

    expect(handler).not.toHaveBeenCalled();
  });

  it('builds correct WS URL without auth token', () => {
    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    // Default JSDOM location is http://localhost:3000
    expect(ws.url).toContain('/api/ws');
    expect(ws.url).not.toContain('token=');
  });

  it('reconnects with backoff on close', () => {
    const handler = vi.fn();
    const { result } = renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());
    expect(result.current.connected).toBe(true);

    // Simulate disconnect
    act(() => ws.close());
    expect(result.current.connected).toBe(false);
    expect(result.current.connectionState).toBe('reconnecting');

    // After 1s backoff, should try to reconnect
    act(() => { vi.advanceTimersByTime(1100); });
    expect(MockWebSocket.instances).toHaveLength(2);
  });

  it('cleans up on unmount', () => {
    const handler = vi.fn();
    const { unmount } = renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());

    unmount();

    // WebSocket should be closed
    expect(ws.readyState).toBe(3); // CLOSED
    act(() => { vi.advanceTimersByTime(120_000); });
    expect(MockWebSocket.instances).toHaveLength(1);
  });

  it('offers the auth token as a subprotocol, never in the URL', () => {
    vi.mocked(getAuthToken).mockReturnValueOnce('my-secret-token');

    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    expect(ws.url).not.toContain('token');
    expect(ws.url).not.toContain('my-secret-token');
    expect(ws.protocols).toEqual(['kronn', `kronn.auth.${base64Url('my-secret-token')}`]);
    expect(base64Url('my-secret-token')).toBe('bXktc2VjcmV0LXRva2Vu');
    expect(base64Url('a?b>')).toMatch(/^[A-Za-z0-9_-]+$/);
  });

  it('sends Presence as the very first frame on open', () => {
    // TD-20260507-ws-no-presence-on-open — backend's verification gate
    // requires Presence; without it the local connection stays
    // verified=false forever (mitigated by Phase-2 backend tolerance
    // for pre-Presence Pings, but still required for any local→server
    // broadcast in multi-user mode).
    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());

    expect(ws.sent).toHaveLength(1);
    const parsed = JSON.parse(requireAt(ws.sent, 0));
    expect(parsed.type).toBe('presence');
    expect(parsed.from_invite_code).toBe('');
    expect(parsed.online).toBe(true);
  });

  it('sends heartbeat ping every 30s after the initial Presence', () => {
    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());

    // After open: Presence already sent (test above).
    expect(ws.sent).toHaveLength(1);

    // Advance 30s — should send ping next.
    act(() => { vi.advanceTimersByTime(30000); });
    expect(ws.sent).toHaveLength(2);

    const parsed = JSON.parse(requireAt(ws.sent, 1));
    expect(parsed.type).toBe('ping');
    expect(typeof parsed.timestamp).toBe('number');
  });

  it('closes a half-open socket when its heartbeat is not acknowledged', () => {
    renderHook(() => useWebSocket(vi.fn()));
    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());

    act(() => { vi.advanceTimersByTime(30_000); });
    expect(ws.readyState).toBe(MockWebSocket.OPEN);

    act(() => { vi.advanceTimersByTime(10_000); });
    expect(ws.readyState).toBe(3);
    act(() => { vi.advanceTimersByTime(1_000); });
    expect(MockWebSocket.instances).toHaveLength(2);
  });

  it('keeps the socket open when the matching heartbeat receives a pong', () => {
    renderHook(() => useWebSocket(vi.fn()));
    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());
    act(() => { vi.advanceTimersByTime(30_000); });
    const ping = JSON.parse(ws.sent.at(-1) ?? '{}') as { timestamp?: number };

    act(() => ws.simulateMessage(JSON.stringify({
      type: 'pong',
      timestamp: ping.timestamp,
    })));
    act(() => { vi.advanceTimersByTime(10_000); });

    expect(ws.readyState).toBe(MockWebSocket.OPEN);
    expect(MockWebSocket.instances).toHaveLength(1);
  });

  it('ignores a stale close callback after a replacement socket exists', () => {
    renderHook(() => useWebSocket(vi.fn()));
    const stale = requireAt(MockWebSocket.instances, 0);
    act(() => stale.simulateOpen());
    act(() => stale.close());
    act(() => { vi.advanceTimersByTime(1_000); });
    const current = requireAt(MockWebSocket.instances, 1);
    act(() => current.simulateOpen());

    act(() => stale.close());
    act(() => { vi.advanceTimersByTime(1_100); });

    expect(MockWebSocket.instances).toHaveLength(1 + 1);
    expect(current.readyState).toBe(MockWebSocket.OPEN);
  });

  it('backoff doubles after each disconnect', () => {
    const handler = vi.fn();
    const { unmount } = renderHook(() => useWebSocket(handler));

    // WS[0] created on mount
    const ws0 = requireAt(MockWebSocket.instances, 0);
    act(() => ws0.simulateOpen());

    // First disconnect — backoff starts at 1s
    act(() => ws0.close());
    const countBefore = MockWebSocket.instances.length;

    // After 500ms → no reconnect yet
    act(() => { vi.advanceTimersByTime(500); });
    expect(MockWebSocket.instances.length).toBe(countBefore);

    // After 600ms more (total 1100ms) → reconnect fires
    act(() => { vi.advanceTimersByTime(600); });
    expect(MockWebSocket.instances.length).toBe(countBefore + 1);

    unmount();
  });

  it('resets backoff on successful connection', () => {
    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    // Connect, disconnect, wait for reconnect
    act(() => requireAt(MockWebSocket.instances, 0).simulateOpen());
    act(() => requireAt(MockWebSocket.instances, 0).close());
    act(() => { vi.advanceTimersByTime(1100); });
    expect(MockWebSocket.instances).toHaveLength(2);

    // Successful reconnect — backoff should reset
    act(() => requireAt(MockWebSocket.instances, 1).simulateOpen());
    act(() => requireAt(MockWebSocket.instances, 1).close());

    // Should reconnect after 1s again (not 2s), because backoff was reset
    act(() => { vi.advanceTimersByTime(1100); });
    expect(MockWebSocket.instances).toHaveLength(3);
  });

  it('dispatches multiple message types correctly', () => {
    const handler = vi.fn();
    renderHook(() => useWebSocket(handler));

    const ws = requireAt(MockWebSocket.instances, 0);
    act(() => ws.simulateOpen());

    // Presence message
    act(() => ws.simulateMessage(JSON.stringify({
      type: 'presence', from_pseudo: 'PeerAlpha',
      from_invite_code: 'kronn:PeerAlpha@10.0.0.1:3456', online: true,
    })));

    // Pong message
    act(() => ws.simulateMessage(JSON.stringify({
      type: 'pong', timestamp: 1711000000,
    })));

    expect(handler).toHaveBeenCalledTimes(2);
    expect(requireAt(handler.mock.calls, 0)[0].type).toBe('presence');
    expect(requireAt(handler.mock.calls, 1)[0].type).toBe('pong');
  });
});
