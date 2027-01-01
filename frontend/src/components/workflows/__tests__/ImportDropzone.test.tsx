import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ApiRequestError } from '../../../lib/apiRequestError';

const mocks = vi.hoisted(() => ({ open: vi.fn(), noop: vi.fn() }));
vi.mock('../../../lib/api', () => ({
  exportsApi: { open: mocks.open },
  pages: {}, config: { getEmbedOrigins: async () => [] }, projects: { list: async () => [] },
}));
vi.mock('../../../lib/I18nContext', () => ({ useT: () => ({
  locale: 'fr',
  t: (key: string, ...args: unknown[]) => (args.length ? `${key}:${args.join(',')}` : key),
  tp: (key: string) => key,
}) }));

import { ArtifactImportDialog } from '../../ArtifactImportDialog';
import { ImportDropzone } from '../ImportDropzone';

/** Longer than what `userError` keeps of a server text, and with "at " in it. */
const PATH = `'${'team/what is at stake/'.repeat(12)}README.md': the lines are missing`;
const zip = new File(['PK'], 'export.zip', { type: 'application/zip' });

describe.each([
  ['the dropzone', () => <ImportDropzone onFile={mocks.noop} />],
  ['the Artifact import', () => <ArtifactImportDialog onClose={mocks.noop} onImported={mocks.noop} />],
])('%s, when a zip is refused', (_, element) => {
  afterEach(() => { cleanup(); mocks.open.mockReset(); });
  const give = (code: string, error: string, params = {}) => {
    mocks.open.mockRejectedValue(new ApiRequestError(error, code, { success: false, data: null, error, error_code: code, error_params: params }));
    const { container } = render(element());
    const input = container.querySelector('input[type="file"]');
    if (!input) throw new Error('no file input');
    fireEvent.change(input, { target: { files: [zip] } });
  };

  it('words the version it needs in the language of the interface', async () => {
    give('export_needs_kronn', 'This export needs Kronn 99.0.0 or later', { version: '99.0.0' });
    expect(await screen.findByText('refusal.exportNeedsKronn:99.0.0')).toBeInTheDocument();
  });

  it('keeps the whole path of a file it cannot read', async () => {
    give('export_folder', PATH);
    expect(await screen.findByText(/README\.md': the lines are missing/)).toHaveTextContent(`refusal.exportFolder ${PATH}`);
  });
});
