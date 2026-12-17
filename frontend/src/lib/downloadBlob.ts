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
  a.download = filename;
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
      const name = decodeURIComponent(extended[1]);
      if (name) return name;
    } catch {
      // A malformed escape: the plain name below.
    }
  }
  return header.match(/filename="([^"]+)"/)?.[1] || fallback;
}
