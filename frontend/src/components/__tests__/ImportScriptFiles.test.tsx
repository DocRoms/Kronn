import { render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const status = vi.hoisted(() => vi.fn());
vi.mock('../../lib/api', () => ({ workflows: { execScriptStatus: status } }));
vi.mock('../../lib/I18nContext', () => ({ useT: () => ({ t: (key: string) => key }) }));

import { ImportScriptFiles } from '../ImportScriptFiles';
import { pinnedScriptFiles } from '../../lib/exportFiles';

const file = (path: string, sha256 = 'abc') => ({ path, sha256 });
const workflow = (...files: unknown[]) => ({ steps: [{ name: 'run', exec_script_files: files }] });
const content = JSON.stringify({
  workflow: workflow(file('tools/b.py'), file('tools/a.py')),
  referenced_workflows: [workflow(file('tools/a.py'), file('tools/a.py', 'other'))],
});

describe('ImportScriptFiles', () => {
  beforeEach(() => { status.mockReset(); });

  it('reads each file once, of every workflow of the export', () => {
    expect(pinnedScriptFiles(content)).toEqual([file('tools/a.py'), file('tools/a.py', 'other'), file('tools/b.py')]);
    expect(pinnedScriptFiles('{"workflow":{}}')).toEqual([]);
    expect(pinnedScriptFiles('"exec_script_files" not json')).toEqual([]);
  });

  it('says which files the project lacks or holds with another content', async () => {
    status.mockResolvedValue([
      { path: 'tools/a.py', state: 'approved' }, { path: 'tools/a.py', state: 'changed' },
      { path: 'tools/b.py', state: 'invalid', error: 'missing' },
    ]);
    render(<ImportScriptFiles content={content} projectId="p1" />);
    expect(await screen.findByText(/imp\.scripts\.changed/)).toBeInTheDocument();
    const rows = screen.getAllByRole('listitem');
    expect(rows.map(row => row.getAttribute('data-state'))).toEqual(['approved', 'changed', 'invalid']);
    expect(rows[2]).toHaveTextContent('tools/b.py · imp.scripts.invalid');
  });

  it('checks a long list in parts and keeps the order', async () => {
    status.mockImplementation(async ({ files }: { files: { path: string }[] }) => files.map(({ path }) => ({ path, state: 'approved' })));
    const many = Array.from({ length: 70 }, (_, at) => file(`s/${String(at).padStart(2, '0')}.py`));
    render(<ImportScriptFiles content={JSON.stringify(workflow(...many))} projectId="p1" />);
    await waitFor(() => expect(screen.getAllByText(/imp\.scripts\.approved/)).toHaveLength(70));
    expect(status.mock.calls.map(([request]) => request.files.length)).toEqual([64, 6]);
  });

  it('asks for a project first, and shows nothing for an export without such files', () => {
    const { container, rerender } = render(<ImportScriptFiles content={content} projectId="" />);
    expect(screen.getByText('imp.scripts.noProject')).toBeInTheDocument();
    expect(status).not.toHaveBeenCalled();
    rerender(<ImportScriptFiles content="{}" projectId="" />);
    expect(container).toBeEmptyDOMElement();
  });

  it('says it when the files cannot be checked', async () => {
    status.mockRejectedValue(new Error('down'));
    render(<ImportScriptFiles content={content} projectId="p1" />);
    expect(await screen.findByRole('alert')).toHaveTextContent('imp.scripts.unchecked');
  });
});
