import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { buildApiMock } from '../../../test/apiMock';
import type { GraphDetail, GraphInput, GraphSummary, SavedGraph } from '../../../types/generated';

const api = vi.hoisted(() => ({
  list: vi.fn(), get: vi.fn(), save: vi.fn(), approve: vi.fn(), remove: vi.fn(), inspect: vi.fn(), history: vi.fn(),
}));
vi.mock('../../../lib/api', () => buildApiMock({ mediaWorkflows: api as never }));
import { MediaWorkflows } from '../MediaWorkflows';

const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join(',')}` : key);
const graph = {
  1: { class_type: 'LoadImage', inputs: { image: 'a.png' } },
  2: { class_type: 'Mesh', _meta: { title: 'Sampler' }, inputs: { image: ['1', 0], seed: 14, steps: 8 } },
  3: { class_type: 'SaveGLB', inputs: { mesh: ['2', 0] } },
};
const inputs: GraphInput[] = [
  { name: 'image', label: '', kind: 'image', targets: [{ node: '1', field: 'image' }] },
  { name: 'seed', label: '', kind: 'seed', targets: [{ node: '2', field: 'seed' }] },
];
const outputs = [{ name: 'result', node: '3', kind: 'file' as const, default: true }];
const version: SavedGraph = {
  name: 'Mesh', description: 'A 3D model', needs: '',
  definition: { graph, inputs, outputs, timeout_secs: 3600 },
};
const summary = (patch: Partial<GraphSummary> = {}): GraphSummary => ({
  id: 'mesh', model: 'workflow:mesh', name: 'Mesh', description: 'A 3D model', needs: '', state: 'ready', has_draft: false,
  address: 'http://127.0.0.1:8188', inputs, outputs, updated_at: '', ...patch,
});
const detail = (patch: Partial<GraphDetail> = {}): GraphDetail => ({
  summary: summary({ state: 'draft', has_draft: true }), approved: null, draft: version, draft_by: 'Codex', digest: 'd1', ...patch,
});
const checked = { graph, address: 'http://127.0.0.1:8188', inputs, outputs, missing: [], unreachable: null };

beforeEach(() => {
  Object.values(api).forEach(mock => mock.mockReset());
  api.list.mockResolvedValue([]);
  api.history.mockResolvedValue([]);
  api.inspect.mockResolvedValue(checked);
  api.save.mockResolvedValue(detail({ digest: 'd2' }));
  api.approve.mockResolvedValue(detail());
});
afterEach(cleanup);

describe('MediaWorkflows (KT-2729)', () => {
  it('says which ones wait for a person', async () => {
    api.list.mockResolvedValue([summary(), summary({ id: 'b', name: 'B', state: 'draft', has_draft: true }), summary({ id: 'c', name: 'C', has_draft: true })]);
    render(<MediaWorkflows t={t} />);
    const row = async (id: string) => within(await screen.findByTestId(`media-workflow-${id}`));
    expect((await row('mesh')).getByText('comfyui.workflows.state.ready')).toBeTruthy();
    expect((await row('b')).getByText('comfyui.workflows.state.draft')).toBeTruthy();
    expect((await row('c')).getByText('comfyui.workflows.state.changed')).toBeTruthy();
    expect((await row('b')).getByRole('button', { name: 'comfyui.workflows.review' })).toBeTruthy();
  });

  it('imports a file, corrects it and confirms the version it saved', async () => {
    render(<MediaWorkflows t={t} />);
    fireEvent.click(screen.getByRole('button', { name: 'comfyui.workflows.add' }));
    const file = new File([JSON.stringify(graph)], 'My mesh.json', { type: 'application/json' });
    fireEvent.change(await screen.findByLabelText('comfyui.workflows.file'), { target: { files: [file] } });
    const name = await screen.findByLabelText(/comfyui.workflows.name/);
    expect((name as HTMLInputElement).value).toBe('My mesh');
    expect(api.inspect).toHaveBeenCalledWith({ graph: JSON.parse(JSON.stringify(graph)) });

    // A setting of the graph becomes something a launch can change.
    const add = screen.getByLabelText('comfyui.workflows.addInput');
    expect(within(add).getByText('Sampler · steps (8)')).toBeTruthy();
    fireEvent.change(add, { target: { value: '0' } });
    fireEvent.click(screen.getByRole('button', { name: 'comfyui.workflows.confirm' }));
    await waitFor(() => expect(api.approve).toHaveBeenCalledWith('mesh', 'd2'));
    const sent = api.save.mock.calls[0]![0];
    expect(sent.id).toBeUndefined();
    expect(sent.inputs.at(-1)).toEqual({ name: 'steps', label: '', kind: 'integer', default: 8, targets: [{ node: '2', field: 'steps' }] });
    await waitFor(() => expect(screen.queryByTestId('media-workflow-dialog')).toBeNull());
  });

  it('shows who prepared a draft and what is missing, and can keep it unconfirmed', async () => {
    api.list.mockResolvedValue([summary({ state: 'draft', has_draft: true })]);
    api.get.mockResolvedValue(detail());
    api.inspect.mockResolvedValue({ ...checked, missing: [
      { node: '2', class_type: 'Mesh' }, { node: '2', class_type: 'Mesh', field: 'model', value: 'mesh.safetensors' },
    ] });
    render(<MediaWorkflows t={t} />);
    fireEvent.click(await screen.findByRole('button', { name: 'comfyui.workflows.review' }));
    expect(await screen.findByText('comfyui.workflows.preparedBy:Codex')).toBeTruthy();
    expect(await screen.findByText('comfyui.workflows.missingNode:Mesh')).toBeTruthy();
    expect(screen.getByText('comfyui.workflows.missingFile:mesh.safetensors,Mesh')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'comfyui.workflows.saveDraft' }));
    await waitFor(() => expect(api.save).toHaveBeenCalled());
    expect(api.approve).not.toHaveBeenCalled();
  });

  it('says that a content is not JSON', async () => {
    render(<MediaWorkflows t={t} />);
    fireEvent.click(screen.getByRole('button', { name: 'comfyui.workflows.add' }));
    fireEvent.change(await screen.findByLabelText(/comfyui.workflows.pasted/), { target: { value: '{' } });
    fireEvent.click(screen.getByRole('button', { name: 'comfyui.workflows.read' }));
    expect(await screen.findByText('comfyui.workflows.notJson')).toBeTruthy();
    expect(api.inspect).not.toHaveBeenCalled();
  });

  it('deletes one only after a confirmation', async () => {
    api.list.mockResolvedValue([summary()]);
    render(<MediaWorkflows t={t} />);
    fireEvent.click(await screen.findByRole('button', { name: 'comfyui.workflows.deleteOne:Mesh' }));
    expect(api.remove).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: 'comfyui.workflows.delete' }));
    await waitFor(() => expect(api.remove).toHaveBeenCalledWith('mesh'));
  });
});
