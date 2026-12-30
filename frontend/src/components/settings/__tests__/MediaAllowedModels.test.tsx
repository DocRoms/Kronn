import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { buildApiMock } from '../../../test/apiMock';
import { MediaAllowedModels } from '../MediaAllowedModels';

const api = vi.hoisted(() => ({ usableModels: vi.fn(), setAllowedModels: vi.fn() }));
vi.mock('../../../lib/api', () => buildApiMock({ media: api as never }));
const t = (key: string, ...args: (string | number)[]) => `${key}${args.length ? `:${args.join(',')}` : ''}`;

beforeEach(() => vi.resetAllMocks());
afterEach(cleanup);

it('lists the allowed models without the slot one, and saves the whole list', async () => {
  api.usableModels.mockResolvedValue({ configured: 'slot', models: ['slot', 'a'] });
  api.setAllowedModels.mockResolvedValue({ configured: 'slot', models: ['slot'] });
  render(<MediaAllowedModels connectionId="c" model="slot" modality="image" options={[{ value: 'b', label: 'b' }]} t={t} />);
  expect(api.usableModels).not.toHaveBeenCalled();
  const details = screen.getByText('media.allowed.title:comfyui.slot.image').closest('details')!;
  details.open = true;
  fireEvent(details, new Event('toggle'));
  await screen.findByText('a');
  expect(screen.queryByText('slot')).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: 'media.allowed.remove:a' }));
  await waitFor(() => expect(api.setAllowedModels).toHaveBeenCalledWith({ connection_id: 'c', modality: 'image', models: [] }));
  await screen.findByText('media.allowed.none');
});
