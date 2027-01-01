import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';

vi.mock('../../lib/I18nContext', () => ({ useT: () => ({ t: (key: string) => key }) }));

import { ImportReadmeNote } from '../ImportReadmeNote';

describe('ImportReadmeNote', () => {
  afterEach(cleanup);

  it('shows the text people wrote as text, never as HTML', () => {
    const readme = { language: 'fr', before: '# Ours <img src=x>\r\n', after: 'end' };
    render(<ImportReadmeNote content={JSON.stringify({ kind: 'kronn.workflow', readme })} />);
    const note = screen.getByTestId('import-readme-note');
    expect(note).toHaveTextContent('# Ours <img src=x> end');
    expect(note.querySelector('img')).toBeNull();
  });

  it.each(['', '{', '{"kind":"kronn.workflow"}', '{"readme":{"language":"fr","before":"","after":"\\n"}}'])('says nothing for %s', content => {
    render(<ImportReadmeNote content={content} />);
    expect(screen.queryByTestId('import-readme-note')).toBeNull();
  });
});
