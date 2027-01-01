import type { ExecScriptFile } from '../types/generated';
import { exportsApi } from './api';
import { triggerDownload } from './downloadBlob';

/** A file the user gave, by its path in the folder it came from. */
export interface GivenFile { path: string; file: File }

/** KT-2202 — what an import accepts in one file: a zip, or the JSON of before. */
export const EXPORT_ACCEPT = '.zip,.json,application/zip,application/json';

/** Downloads an export as the zip of its files. */
export async function downloadExport(exported: Blob): Promise<void> {
  const { filename, blob } = await exportsApi.folder(exported);
  triggerDownload(filename, blob);
}

/** The JSON of the export given as a zip, a folder, or that JSON itself. */
export async function readExport(given: GivenFile[]): Promise<string> {
  const [only] = given;
  if (given.length === 1 && only && !only.path.includes('/')) {
    return only.file.name.toLowerCase().endsWith('.json')
      ? only.file.text()
      : exportsApi.open([{ path: 'zip', file: only.file }]);
  }
  return exportsApi.open(given);
}

/** How what was given is named on screen: its file, or its folder. */
export function givenName(given: GivenFile[]): string {
  const path = given[0]?.path ?? '';
  return given.length === 1 && !path.includes('/') ? path : path.split('/')[0] ?? '';
}

export function pickedFiles(list: FileList | null): GivenFile[] {
  return Array.from(list ?? [], file => ({ path: file.webkitRelativePath || file.name, file }));
}

/** What was dropped; a folder gives every file under it. */
export async function droppedFiles(transfer: DataTransfer): Promise<GivenFile[]> {
  // Read before any await: the browser empties the list once the event ends.
  const entries = Array.from(transfer.items ?? [], item => item.webkitGetAsEntry?.() ?? null);
  const folders = entries.filter((entry): entry is FileSystemDirectoryEntry => !!entry?.isDirectory);
  if (folders.length === 0) return pickedFiles(transfer.files).slice(0, 1);
  return (await Promise.all(folders.map(folder => filesUnder(folder, folder.name)))).flat();
}

async function filesUnder(folder: FileSystemDirectoryEntry, at: string): Promise<GivenFile[]> {
  const reader = folder.createReader();
  const found: GivenFile[] = [];
  for (;;) {
    // A browser lists a folder by parts, until an empty one.
    const part = await new Promise<FileSystemEntry[]>((resolve, reject) => reader.readEntries(resolve, reject));
    if (part.length === 0) return found;
    for (const entry of part) {
      const path = `${at}/${entry.name}`;
      if (entry.isDirectory) found.push(...await filesUnder(entry as FileSystemDirectoryEntry, path));
      else found.push({ path, file: await new Promise<File>((resolve, reject) => (entry as FileSystemFileEntry).file(resolve, reject)) });
    }
  }
}

/** What people wrote around the block Kronn generates in the README, '' when nothing. */
export function ownReadmeText(content: string): string {
  // A large export is not parsed for nothing.
  if (!content.includes('"readme"')) return '';
  try {
    const { readme } = JSON.parse(content) as { readme?: { before?: unknown; after?: unknown } };
    return [readme?.before, readme?.after].filter(part => typeof part === 'string').join('\n').trim();
  } catch {
    return '';
  }
}

/** The repository files the Exec steps of an export run, each once: it names them with the hash
 *  of their content and does not hold them. */
export function pinnedScriptFiles(content: string): ExecScriptFile[] {
  if (!content.includes('"exec_script_files"')) return [];
  const found = new Map<string, ExecScriptFile>();
  const visit = (value: unknown): void => {
    if (value === null || typeof value !== 'object') return;
    for (const [key, inner] of Object.entries(value)) {
      if (key !== 'exec_script_files' || !Array.isArray(inner)) {
        visit(inner);
        continue;
      }
      for (const { path, sha256 } of inner as Array<Partial<ExecScriptFile>>) {
        if (typeof path !== 'string') continue;
        const hash = typeof sha256 === 'string' ? sha256 : '';
        found.set(`${path}\n${hash}`, { path, sha256: hash });
      }
    }
  };
  try {
    visit(JSON.parse(content));
  } catch {
    return [];
  }
  return [...found.values()].sort((a, b) => a.path.localeCompare(b.path));
}
