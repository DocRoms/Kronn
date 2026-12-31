import { describe, expect, it, vi } from 'vitest';
import { assemblePage, MAX_STYLE_ASSETS, pageFilePath, PageFiles, usesPageFiles } from '../live-page-files';
import type { LivePageFile } from '../../types/generated';

const file = (path: string, size_bytes = 1): LivePageFile => ({ path, size_bytes, media_type: 'text/plain', sha256: path });

function source(contents: Record<string, string | Blob>, sizes: Record<string, number> = {}) {
  const read = vi.fn((path: string) => {
    const content = contents[path];
    return content === undefined ? Promise.reject(new Error('gone'))
      : Promise.resolve(content instanceof Blob ? content : new Blob([content], { type: 'text/plain' }));
  });
  const files = new PageFiles(Object.keys(contents).map(path => file(path, sizes[path])), read);
  return { files, read };
}

describe('pageFilePath', () => {
  it.each([
    ['img/a.png', '', 'img/a.png', ''],
    ['./img//a.png', '', 'img/a.png', ''],
    ['../img/a.png', 'css/main.css', 'img/a.png', ''],
    ['a.svg#icon', 'css/main.css', 'css/a.svg', '#icon'],
    ['/img/a.png?v=2#x', 'css/main.css', 'img/a.png', '#x'],
    ['img/mon%20image.png', '', 'img/mon image.png', ''],
    ['img/100%.png', '', 'img/100%.png', ''],
    ['KRONN-ASSET:abc', 'css/main.css', 'kronn-asset:abc', ''],
  ])('%s from « %s » is %s', (reference, from, path, suffix) => {
    expect(pageFilePath(reference, from)).toEqual({ path, suffix });
  });

  it.each(['', '#icon', 'https://a.test/b.png', '//a.test/b.png', 'data:image/png;base64,AA', 'blob:x', '../a.png', 'mailto:a'])(
    '« %s » is not a file of the page', reference => { expect(pageFilePath(reference)).toBeNull(); },
  );
});

describe('assemblePage', () => {
  it('leaves a page without files alone', () => {
    expect(usesPageFiles('<img src="data:image/png;base64,AA">', undefined)).toBe(false);
    expect(usesPageFiles('<img src="kronn-asset:1">', [])).toBe(true);
    expect(usesPageFiles('<p>', [file('a.css')])).toBe(true);
  });

  it('puts styles and scripts in the order of the HTML, deferred ones at the end', async () => {
    const { files } = source({ 'a.css': 'b{}', 'one.js': '1', 'two.js': '2', 'last.js': '3' });
    const html = await assemblePage('<!doctype html><head><link rel="stylesheet" media="print" href="a.css">'
      + '<script src="last.js" defer></script><script src="one.js" async></script></head><body><script src="two.js"></script><p>x</p></body>', files);
    expect(html).toMatch(/^<!doctype html><html><head><style media="print">b\{\}<\/style><script>1\n/);
    expect(html.indexOf('>1\n')).toBeLessThan(html.indexOf('>2\n'));
    expect(html.indexOf('<p>')).toBeLessThan(html.indexOf('>3\n'));
    expect(html).not.toMatch(/ (?:src|async|defer)=/);
    expect(files.problems).toEqual([]);
  });

  it('keeps a script that holds the end of its element exact', async () => {
    const { files } = source({ 'a.js': 'window.x="</script><!--"' });
    const html = await assemblePage('<script src="a.js"></script><p id="after"></p>', files);
    const page = new DOMParser().parseFromString(html, 'text/html');
    expect(page.querySelectorAll('script')).toHaveLength(1);
    expect(page.getElementById('after')).not.toBeNull();
  });

  it('puts the files of styles inside them, from the folder of each style', async () => {
    const { files, read } = source({
      'css/main.css': '@import url(parts/type.css) layer(base) screen;/* url(no.png) */ a{background:url(#g),url(../img/a.svg#i)} b{content:"url(no.png)"}',
      'css/parts/type.css': '@charset "utf-8";@font-face{src:url("../../f.woff2")} c{src:url(../../f.woff2)}',
      'img/a.svg': 'S', 'f.woff2': 'F',
    });
    const html = await assemblePage('<link rel="stylesheet" href="css/main.css">', files);
    expect(html).toContain('@layer base{@media screen{@font-face{src:url("data:text/plain;base64,Rg==")}');
    expect(html).toContain('url(#g),url("data:text/plain;base64,Uw==#i")');
    expect(html).toContain('/* url(no.png) */');
    expect(html).toContain('content:"url(no.png)"');
    expect(read.mock.calls.filter(([path]) => path === 'f.woff2')).toHaveLength(1);
    expect(files.problems).toEqual([]);
  });

  it('says which file a style names and does not have', async () => {
    const { files } = source({ 'a.css': '@import "gone.css";p{background:url(gone.png)}' });
    await assemblePage('<link rel="stylesheet" href="a.css">', files);
    expect(files.problems).toEqual([{ kind: 'missing', path: 'gone.css' }, { kind: 'missing', path: 'gone.png' }]);
  });

  it('makes a repeated picture once, and stops before the limit', async () => {
    const big = new Blob([new Uint8Array(2 * 1024 * 1024)], { type: 'image/png' });
    const { files } = source({ 'big.png': big }, { 'big.png': big.size });
    const made = vi.spyOn(FileReader.prototype, 'readAsDataURL');
    const html = await assemblePage(`<style>${'a{background:url(big.png)}'.repeat(100)}</style>`, files);
    expect(html.match(/url\("data:/g)).toHaveLength(2);
    expect(made).toHaveBeenCalledTimes(1);
    made.mockRestore();
  });

  it('bounds styles that import each other many times over', async () => {
    const level = (next: string) => `@import "${next}";`.repeat(20) + 'x'.repeat(100_000);
    const { files } = source({ '0.css': level('1.css'), '1.css': level('2.css'), '2.css': level('3.css'), '3.css': 'x'.repeat(100_000) });
    const html = await assemblePage('<link rel="stylesheet" href="0.css">', files);
    expect(html.length).toBeLessThan(MAX_STYLE_ASSETS + 200_000);
    expect(files.problems[0]?.kind).toBe('styles_too_large');
  });

  it('reads the candidates of a srcset, whatever touches the comma', async () => {
    const { files } = source({ 'a.png': 'A', 'a,b.png': 'B' });
    await assemblePage('<img srcset="a.png 1x,a,b.png 2x,c.png 3x, d.png">', files);
    expect(files.problems.map(problem => problem.path)).toEqual(['c.png', 'd.png']);
  });

  it('stops at an import that comes back to itself', async () => {
    const { files } = source({ 'a.css': '@import "b.css";a{}', 'b.css': '@import "a.css";b{}' });
    expect(await assemblePage('<link rel="stylesheet" href="a.css">', files)).toContain('b{}');
  });

  it('says which file of the styles goes over the limit, each use counted', async () => {
    const big = new Blob([new Uint8Array(MAX_STYLE_ASSETS / 2)], { type: 'font/woff2' });
    const { files } = source({ 'big.woff2': big }, { 'big.woff2': big.size });
    const html = await assemblePage('<style>a{src:url(big.woff2)} b{src:url(big.woff2)}</style>', files);
    expect(html.match(/url\("data:/g)).toHaveLength(1);
    expect(files.problems).toEqual([{ kind: 'styles_too_large', path: 'big.woff2', size: big.size }]);
  });

  it('sets pictures aside for the frame and names what is missing', async () => {
    const { files, read } = source({ 'a.png': 'A' });
    const html = await assemblePage('<img src="a.png"><img srcset="a.png 1x, b.png 2x"><img src="https://x.test/c.png">'
      + '<script src="gone.js"></script>', files);
    expect(html).toContain('<img data-kronn-src="a.png">');
    expect(html).toContain('<img data-kronn-srcset="a.png 1x, b.png 2x">');
    expect(html).toContain('<img src="https://x.test/c.png">');
    expect(read).not.toHaveBeenCalled();
    expect(files.problems.map(problem => problem.path).sort()).toEqual(['b.png', 'gone.js']);
  });

  it('shows the rest when one file cannot be read', async () => {
    const read = vi.fn(() => Promise.reject(new Error('offline')));
    const files = new PageFiles([file('a.css')], read);
    expect(await assemblePage('<link rel="stylesheet" href="a.css"><p>still here</p>', files)).toContain('still here');
    expect(files.problems).toEqual([{ kind: 'unreadable', path: 'a.css' }]);
  });
});
