// 0.7.0 UX pass — minimal helper to trigger a browser file download
// from a Blob received via fetch. The browser doesn't expose a single
// API for this; we have to fabricate an `<a download>` and click it.
//
// Caller pattern :
//   const { filename, blob } = await api.exportWorkflow(id);
//   triggerDownload(filename, blob);

export function triggerDownload(filename: string, blob: Blob): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = plainFilename(filename, 'download');
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  // Free the blob URL on the next tick — `click()` is sync but the
  // browser still needs the URL alive for the download to start.
  setTimeout(() => URL.revokeObjectURL(url), 0);
}

/** KT-2329 — the file name a `Content-Disposition` gives. `filename*` (RFC 6266)
 *  carries a non-ASCII name percent-encoded; read raw, the `filename` bytes of
 *  « Prévenir » came out as « PrÃ©venir ». */
export function dispositionFilename(disposition: string | null | undefined, fallback: string): string {
  const header = disposition ?? '';
  const extended = header.match(/filename\*\s*=\s*UTF-8''([^;\s]+)/i);
  if (extended) {
    try {
      const name = plainName(decodeURIComponent(extended[1]));
      if (name) return name;
    } catch {
      // A malformed escape: the plain name below.
    }
  }
  return plainFilename(header.match(/filename="([^"]+)"/)?.[1] ?? '', fallback);
}

/** KT-2329 — `name` as one file of the download folder, as the server writes it
 *  (api/attachment.rs): a separator becomes `-`, a control or format character
 *  goes (a bidi control or an invisible one can disguise the name), but for a
 *  ZWNJ or ZWJ between two characters it joins; a run of dots is one dot (`..`
 *  names the parent), leading or trailing dots and spaces go (a hidden file).
 *  Nothing left: `fallback`, read the same way. */
export function plainFilename(name: string, fallback: string): string {
  return plainName(name) || plainName(fallback) || 'download';
}

const JOINER = /^[\u200C\u200D]$/u;
/** What a joiner joins: an ASCII letter or digit, or any other character beyond
 *  ASCII that is not a space (a letter, a mark, an emoji). */
const JOINED = /^(?:[A-Za-z0-9]|[^\p{ASCII}\s\u200C\u200D])$/u;

function plainName(name: string): string {
  const shown = Array.from(name).filter(c => JOINER.test(c) || !/[\p{Cc}\p{Cf}]/u.test(c));
  const joins = (c: string | undefined) => c !== undefined && JOINED.test(c);
  return shown
    .filter((c, at) => !JOINER.test(c) || (joins(shown[at - 1]) && joins(shown[at + 1])))
    .join('')
    .replace(/[/\\]/g, '-')
    .replace(/\.{2,}/g, '.')
    .replace(/^[\s.]+|[\s.]+$/g, '');
}
