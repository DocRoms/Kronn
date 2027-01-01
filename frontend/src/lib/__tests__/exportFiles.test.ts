import { beforeEach, describe, expect, it, vi } from 'vitest';

const open = vi.hoisted(() => vi.fn(async () => '{"kind":"kronn.workflow"}'));
vi.mock('../api', () => ({ exportsApi: { open, folder: vi.fn() } }));

import { droppedFiles, givenName, readExport } from '../exportFiles';

const file = (name: string, text = '') => new File([text], name);

/** A dropped entry; a folder lists its content in two parts, as Chrome does past 100 files. */
const entry = (name: string, content: unknown[] | null) => content
  ? { name, isDirectory: true, createReader: () => {
    const parts = [content.slice(0, 1), content.slice(1), []];
    return { readEntries: (done: (part: unknown[]) => void) => done(parts.shift() ?? []) };
  } }
  : { name, isDirectory: false, file: (done: (given: File) => void) => done(file(name)) };

describe('exportFiles (KT-2202)', () => {
  beforeEach(() => open.mockClear());

  it('reads an older JSON export as it is, and has a zip opened by the server', async () => {
    expect(await readExport([{ path: 'old.kronn-workflow.json', file: file('old.kronn-workflow.json', '{"a":1}') }])).toBe('{"a":1}');
    expect(open).not.toHaveBeenCalled();
    const zip = file('releve.zip');
    await readExport([{ path: 'releve.zip', file: zip }]);
    expect(open).toHaveBeenCalledWith([{ path: 'zip', file: zip }]);
  });

  it('sends every file of a dropped folder by its path', async () => {
    const tree = entry('releve', [entry('workflow.json', null), entry('scripts', [entry('1.sh', null), entry('2.sh', null)])]);
    const given = await droppedFiles({ items: [{ webkitGetAsEntry: () => tree }], files: [] } as unknown as DataTransfer);
    expect(given.map(({ path }) => path)).toEqual(['releve/workflow.json', 'releve/scripts/1.sh', 'releve/scripts/2.sh']);
    expect(givenName(given)).toBe('releve');
    await readExport(given);
    expect(open).toHaveBeenCalledWith(given);
  });

  it('takes the folder of a single file for a folder, not for that file', async () => {
    const given = [{ path: 'releve/export.json', file: file('export.json') }];
    await readExport(given);
    expect(open).toHaveBeenCalledWith(given);
    expect(givenName(given)).toBe('releve');
  });
});
