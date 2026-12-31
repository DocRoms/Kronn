import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { LivePageDetail } from '../../types/generated';

const { file } = vi.hoisted(() => ({ file: vi.fn() }));
vi.mock('../../lib/api', () => ({ pages: { file } }));
import { useLivePageDocument } from '../useLivePageDocument';

const css = { path: 'a.css', media_type: 'text/css', size_bytes: 3, sha256: 'x' };
const detail = (revision: string, data = 1) => ({
  id: 'page', data_revision: data,
  revision: { id: revision, page_id: 'page', revision: 1, html: '<link rel="stylesheet" href="a.css">', files: [css] },
}) as unknown as LivePageDetail;

describe('useLivePageDocument', () => {
  const frame = { postMessage: vi.fn() };
  const ref = { current: { contentWindow: frame } as unknown as HTMLIFrameElement };
  const ask = (path: string, id = 'q', source: unknown = frame) => act(() => {
    const event = new MessageEvent('message', { data: { type: 'kronn:page-file-request', version: 1, channel_id: 'c', request_id: id, path } });
    Object.defineProperty(event, 'source', { value: source });
    window.dispatchEvent(event);
  });
  beforeEach(() => { file.mockReset(); frame.postMessage.mockReset(); });
  afterEach(() => vi.restoreAllMocks());

  it('makes a new document for a revision that changes a style only, not for new data', async () => {
    file.mockImplementation((_page: string, revision: string) => Promise.resolve(new Blob([`p{--r:${revision}}`])));
    const { result, rerender } = renderHook(({ shown }) => useLivePageDocument(ref, 'c', shown), { initialProps: { shown: detail('r1') } });
    expect(result.current).toMatchObject({ loading: true, document: '' });
    await waitFor(() => expect(result.current.document).toContain('--r:r1'));
    const first = result.current.document;
    rerender({ shown: detail('r1', 2) });
    expect(result.current.document).toBe(first);
    expect(file).toHaveBeenCalledTimes(1);
    rerender({ shown: detail('r2') });
    expect(result.current.document).toBe('');
    await waitFor(() => expect(result.current.document).toContain('--r:r2'));
  });

  it('never hands the next revision what was read for the last one', async () => {
    let late: (blob: Blob) => void = () => {};
    file.mockImplementation((_page: string, revision: string) => (
      revision === 'r1' ? new Promise(resolve => { late = resolve; }) : Promise.resolve(new Blob(['p{--r:two}']))
    ));
    const { result, rerender } = renderHook(({ shown }) => useLivePageDocument(ref, 'c', shown), { initialProps: { shown: detail('r1') } });
    ask('a.css');
    rerender({ shown: detail('r2') });
    await waitFor(() => expect(result.current.document).toContain('--r:two'));
    await act(async () => { late(new Blob(['p{--r:one}'])); await Promise.resolve(); });
    expect(frame.postMessage).not.toHaveBeenCalled();
    expect(result.current.document).toContain('--r:two');
  });

  it('answers its own frame, for files of the page, and tells a lost file from an absent one', async () => {
    file.mockImplementation((_page: string, _revision: string, path: string) => (
      path === 'a.css' ? Promise.reject(Object.assign(new Error('x'), { status: 404 })) : Promise.resolve(new Blob(['ok']))
    ));
    renderHook(() => useLivePageDocument(ref, 'c', detail('r1')));
    const last = () => frame.postMessage.mock.lastCall?.[0] as Record<string, unknown>;
    ask('../../etc/passwd', '1');
    expect(last()).toMatchObject({ request_id: '1', code: 'not_found' });
    ask('nope.png', '2');
    expect(last()).toMatchObject({ request_id: '2', code: 'not_found' });
    ask('a.css', '3');
    await waitFor(() => expect(last()).toMatchObject({ request_id: '3', code: 'unreadable' }));
    ask('kronn-asset:abc', '4');
    await waitFor(() => expect(last()['blob']).toBeInstanceOf(Blob));
    expect(file).toHaveBeenLastCalledWith('page', 'r1', 'kronn-asset:abc');
    const calls = frame.postMessage.mock.calls.length;
    ask('a.css', '5', window);
    expect(frame.postMessage.mock.calls).toHaveLength(calls);
  });
});
