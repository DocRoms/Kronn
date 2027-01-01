// KT-2075 — a page made of files: its styles and scripts are placed in the document by the
// host, its pictures are asked for by the frame when they come near the screen.
import type { LivePageFile } from '../types/generated';

/** What styles may carry, once encoded: they are in the document before anything shows. */
export const MAX_STYLE_ASSETS = 8 * 1024 * 1024;
const LIBRARY = /^kronn-asset:/i;
const ELSEWHERE = /^(?:[a-z][a-z0-9+.-]*:|\/\/|#)/i;

export type PageFileProblem = { kind: 'missing' | 'styles_too_large' | 'unreadable'; path: string; size?: number };
export type ReadPageFile = (path: string) => Promise<Blob>;

/** The file a reference names, from the folder of the file that holds it. `null`: not a file of the page. */
export function pageFilePath(reference: string, from = ''): { path: string; suffix: string } | null {
  const text = reference.trim();
  if (!text || (ELSEWHERE.test(text) && !LIBRARY.test(text))) return null;
  const cut = text.search(/[?#]/);
  const bare = cut < 0 ? text : text.slice(0, cut);
  const hash = text.indexOf('#');
  const suffix = hash < 0 ? '' : text.slice(hash);
  if (LIBRARY.test(bare)) return { path: `kronn-asset:${bare.slice(bare.indexOf(':') + 1)}`, suffix };
  let name = bare;
  try { name = decodeURIComponent(bare); } catch { /* Written as it is on disk. */ }
  const parts = name.startsWith('/') ? [] : from.split('/').slice(0, -1);
  for (const part of name.split('/')) {
    if (part === '' || part === '.') continue;
    if (part !== '..') parts.push(part);
    else if (parts.pop() === undefined) return null;
  }
  return parts.length ? { path: parts.join('/').normalize('NFC'), suffix } : null;
}

/** Whether the HTML has something to be put in place. Any other page runs exactly as written. */
export function usesPageFiles(html: string, files: readonly LivePageFile[] | undefined): boolean {
  return Boolean(files?.length) || /kronn-asset:/i.test(html);
}

const QUOTED = String.raw`"(?:\\[\s\S]|[^"\\])*"|'(?:\\[\s\S]|[^'\\])*'`;
const CSS_PARTS = new RegExp(
  String.raw`\/\*[\s\S]*?\*\/|@import\s+(?:url\(\s*(${QUOTED}|[^)"'\s]+)\s*\)|(${QUOTED}))([^;]*)(?:;|$)|url\(\s*(${QUOTED}|[^)"'\s]*)\s*\)|${QUOTED}`,
  'gi',
);
const unquoted = (raw: string) => (/^["']/.test(raw) ? raw.slice(1, -1) : raw).replace(/\\([\s\S])/g, '$1');

export function dataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error ?? new Error('unreadable'));
    reader.readAsDataURL(blob);
  });
}

/** Reads each file once, and keeps count of what styles carry. */
export class PageFiles {
  readonly problems: PageFileProblem[] = [];
  private readonly known: Map<string, LivePageFile>;
  private readonly blobs = new Map<string, Promise<Blob>>();
  private readonly read: ReadPageFile;
  private readonly encoded = new Map<string, Promise<string>>();
  private styled = 0;

  constructor(files: readonly LivePageFile[], read: ReadPageFile) {
    this.read = read;
    this.known = new Map(files.map(file => [file.path, file]));
  }

  /** The file a reference names, when the page may have it. */
  find(reference: string, from = '') {
    const named = pageFilePath(reference, from);
    return named && (this.known.has(named.path) || named.path.startsWith('kronn-asset:')) ? named : null;
  }

  /** The same, saying which file of the page is not there. */
  named(reference: string, from = '') {
    const found = this.find(reference, from);
    const local = found ? null : pageFilePath(reference, from);
    if (local) this.problem({ kind: 'missing', path: local.path });
    return found;
  }

  problem(problem: PageFileProblem) {
    if (!this.problems.some(each => each.kind === problem.kind && each.path === problem.path)) this.problems.push(problem);
  }

  /** `null` once said: a page with a missing file still shows the rest. */
  async blob(path: string): Promise<Blob | null> {
    let blob = this.blobs.get(path);
    if (!blob) this.blobs.set(path, blob = this.read(path));
    try {
      return await blob;
    } catch {
      this.problem({ kind: 'unreadable', path });
      return null;
    }
  }

  async text(path: string): Promise<string | null> {
    return (await this.blob(path))?.text() ?? null;
  }

  /** Counts what a style is about to carry; over the limit it is said, and left out. */
  private room(path: string, encoded: number, size: number): boolean {
    if (this.styled + encoded > MAX_STYLE_ASSETS) {
      this.problem({ kind: 'styles_too_large', path, size });
      return false;
    }
    this.styled += encoded;
    return true;
  }

  private data(path: string, blob: Blob): Promise<string> {
    let encoded = this.encoded.get(path);
    if (!encoded) this.encoded.set(path, encoded = dataUrl(blob));
    return encoded;
  }

  /** A style with its own files inside it, each counted every time it appears, before it is made. */
  async style(css: string, from: string, within: readonly string[] = []): Promise<string> {
    let out = '';
    let at = 0;
    for (const part of css.matchAll(CSS_PARTS)) {
      const imported = part[1] ?? part[2];
      const reference = imported ?? part[4];
      if (reference === undefined) continue;
      const named = this.named(unquoted(reference), from);
      if (!named) continue;
      const text = imported === undefined
        ? await this.inStyle(named)
        : await this.importedText(named.path, part[3] ?? '', within);
      if (text === null) continue;
      out += css.slice(at, part.index) + text;
      at = part.index + part[0].length;
    }
    return out + css.slice(at);
  }

  private async importedText(path: string, condition: string, within: readonly string[]): Promise<string | null> {
    if (within.includes(path)) return null;
    const text = await this.text(path);
    if (text === null || !this.room(path, text.length, text.length)) return null;
    return importedStyle(await this.style(text, path, [...within, path]), condition);
  }

  private async inStyle({ path, suffix }: { path: string; suffix: string }): Promise<string | null> {
    const announced = this.known.get(path)?.size_bytes ?? 0;
    // Never read when its size alone is too much.
    if (announced > MAX_STYLE_ASSETS) this.problem({ kind: 'styles_too_large', path, size: announced });
    const blob = announced > MAX_STYLE_ASSETS ? null : await this.blob(path);
    if (!blob || !this.room(path, 4 * Math.ceil(blob.size / 3) + blob.type.length + 13, blob.size)) return null;
    return `url("${await this.data(path, blob)}${suffix.replace(/["\\\n]/g, '')}")`;
  }
}

/** The text of an `@import`, under the layer and the media it was asked for. */
function importedStyle(css: string, condition: string): string {
  let rest = condition.trim();
  let text = css.replace(/^\uFEFF?\s*@charset\s+[^;]*;/i, '');
  const layer = /^layer(?:\(\s*([^)]*)\s*\))?(?=\s|$)/i.exec(rest);
  if (layer) rest = rest.slice(layer[0].length).trim();
  const supports = /^supports\(((?:[^()]|\([^()]*\))*)\)/i.exec(rest);
  if (supports) rest = rest.slice(supports[0].length).trim();
  if (rest) text = `@media ${rest}{${text}\n}`;
  if (supports) text = `@supports (${supports[1]}){${text}\n}`;
  return layer ? `@layer ${layer[1] ?? ''}{${text}\n}` : text;
}

/** The text of a script, exact even when it holds what would end its element. */
function setScript(script: Element, text: string, path: string) {
  const runs = /^(?:|module|(?:text|application)\/(?:java|ecma)script)$/i.test((script.getAttribute('type') ?? '').trim());
  const source = runs ? `${text}\n//# sourceURL=${path.replace(/\s/g, '%20')}` : text;
  if (!/<\/script|<!--/i.test(source)) {
    script.textContent = source;
    return;
  }
  const type = script.getAttribute('type');
  script.removeAttribute('type');
  script.textContent = `(()=>{const s=document.createElement('script');${type ? `s.type=${JSON.stringify(type)};` : ''}s.textContent=${
    JSON.stringify(source).replaceAll('<', '\\u003c')};document.currentScript.after(s)})()`;
}

/** An address and its size: an address may hold a comma, a size may touch the next one. */
export const SRCSET_PARTS = String.raw`(\S*[^\s,])(?:\s+([^\s,]+))?\s*(?:,|$)`;

const XLINK = 'http://www.w3.org/1999/xlink';

/** Sets a picture aside for the frame, which asks for it when it is needed. */
function hold(element: Element, name: string, files: PageFiles) {
  const value = element.getAttribute(name);
  if (!value) return;
  const references = name === 'srcset' ? [...value.matchAll(new RegExp(SRCSET_PARTS, 'g'))].map(part => part[1] ?? '') : [value];
  if (!references.map(reference => files.named(reference)).some(Boolean)) return;
  element.setAttribute(`data-kronn-${name === 'xlink:href' ? 'href' : name}`, value);
  if (name === 'xlink:href') element.removeAttributeNS(XLINK, 'href');
  element.removeAttribute(name);
}

/** The document of a page with its styles and scripts in place, in the order of the HTML. */
export async function assemblePage(html: string, files: PageFiles, media = false): Promise<string> {
  const page = new DOMParser().parseFromString(html, 'text/html');
  const later: Element[] = [];
  const work: Promise<void>[] = [];
  const named = (element: Element, name: string) => files.named(element.getAttribute(name) ?? '');
  for (const script of page.querySelectorAll('script[src]')) {
    // `window.kronn` is the host's here, whatever file a folder came with.
    if (pageFilePath(script.getAttribute('src') ?? '')?.path.toLowerCase().startsWith('js/kronn/')) {
      script.remove();
      continue;
    }
    const file = named(script, 'src');
    if (!file) continue;
    const module = /^module$/i.test(script.getAttribute('type') ?? '');
    if (script.hasAttribute('defer') && !module) later.push(script);
    for (const name of ['src', 'defer', 'async', 'integrity', 'crossorigin']) script.removeAttribute(name);
    work.push(files.text(file.path).then(text => { if (text !== null) setScript(script, text, file.path); }));
  }
  for (const link of page.querySelectorAll('link[href]')) {
    if (!/(?:^|\s)stylesheet(?:\s|$)/i.test(link.getAttribute('rel') ?? '')) continue;
    const file = named(link, 'href');
    if (!file) continue;
    const style = page.createElement('style');
    const media = link.getAttribute('media');
    if (media) style.setAttribute('media', media);
    if (link.id) style.id = link.id;
    link.replaceWith(style);
    work.push(files.text(file.path)
      .then(text => (text === null ? '' : files.style(text, file.path, [file.path])))
      .then(text => { style.textContent = closedStyle(text); }));
  }
  for (const style of page.querySelectorAll('style')) {
    const css = style.textContent;
    if (/url\(|@import/i.test(css)) work.push(files.style(css, '').then(text => { style.textContent = closedStyle(text); }));
  }
  for (const element of page.querySelectorAll('[style*="url("]')) {
    work.push(files.style(element.getAttribute('style') ?? '', '').then(text => { element.setAttribute('style', text); }));
  }
  for (const element of page.querySelectorAll('img, source, video, audio')) {
    // A page that may not play keeps the address it wrote: its player says error, and does not wait.
    const played = element.closest('video, audio') !== null;
    for (const name of played && !media ? ['poster'] : ['src', 'srcset', 'poster']) hold(element, name, files);
  }
  for (const element of page.querySelectorAll('svg image')) {
    hold(element, element.hasAttribute('href') ? 'href' : 'xlink:href', files);
  }
  await Promise.all(work);
  // `defer`: once the page is read, in their order.
  page.body.append(...later);
  return `${page.doctype ? '<!doctype html>' : ''}${page.documentElement.outerHTML}`;
}

/** Nothing in a style may end its element. */
const closedStyle = (css: string) => css.replace(/<\/(?=style)/gi, '<\\/');

/** The files that differ between an older revision and the present one (KT-2521). */
export function filesDiffer(older: LivePageFile[] = [], now: LivePageFile[] = []) {
  const present = new Map(now.map(file => [file.path, file.sha256]));
  const before = new Map(older.map(file => [file.path, file.sha256]));
  return [...new Set([...before.keys(), ...present.keys()])].sort().flatMap(path => {
    if (before.get(path) === present.get(path)) return [];
    const state = !before.has(path) ? 'added' as const : present.has(path) ? 'changed' as const : 'removed' as const;
    return [{ path, state }];
  });
}
