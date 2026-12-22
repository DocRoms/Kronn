// MermaidDiagram with the real Mermaid (no mock): the 13.x rewrite renders
// without a DOM shim, so the labels, an inert output for a `javascript:` link,
// the theme switch, the open fullscreen view and a failure kept to its own
// block are checked on its SVG.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { MermaidDiagram } from '../MermaidDiagram';

const FLOW = [
  'flowchart TD',
  '  Start[Ouvrir] --> Check{Plan prêt ?}',
  '  Check -->|oui| Run[Lancer]',
  '  Check -->|non| Fix[Compléter]',
  '  click Run "javascript:alert(1)"',
].join('\n');

const svgOf = (container: HTMLElement) => container.querySelector('.kronn-mermaid-svg svg');
const fullscreenSvg = () => document.body.querySelector('.kronn-mermaid-fullscreen-svg svg');

/** Luminance of the node fill, which Mermaid 13 writes as `--_mb` on the root SVG. */
function nodeFillLuminance(svg: Element | null | undefined): number {
  const hex = /--_mb:var\(--mermaid-mainBkg,#([0-9a-f]{6})\)/i.exec(svg?.getAttribute('style') ?? '')?.[1];
  if (!hex) return Number.NaN;
  const [r, g, b] = [0, 2, 4].map(i => parseInt(hex.slice(i, i + 2), 16) / 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

afterEach(() => {
  cleanup();
  document.documentElement.removeAttribute('data-theme');
});

describe('MermaidDiagram with the real Mermaid', () => {
  it('draws the labels and drops a javascript: link', async () => {
    const { container } = render(<I18nProvider><MermaidDiagram source={FLOW} /></I18nProvider>);
    await waitFor(() => expect(svgOf(container)).not.toBeNull(), { timeout: 15000 });
    const svg = svgOf(container)!;
    for (const label of ['Ouvrir', 'Plan prêt ?', 'Lancer', 'Compléter', 'oui', 'non']) {
      expect(svg.textContent).toContain(label);
    }
    expect(svg.outerHTML).not.toMatch(/javascript:|<script|\son[a-z]+=/i);
  });

  it('redraws with dark nodes for a dark theme', async () => {
    const { container } = render(<I18nProvider><MermaidDiagram source={FLOW} /></I18nProvider>);
    await waitFor(() => expect(svgOf(container)).not.toBeNull(), { timeout: 15000 });
    expect(nodeFillLuminance(svgOf(container))).toBeGreaterThan(0.6);
    act(() => document.documentElement.setAttribute('data-theme', 'dark'));
    await waitFor(() => expect(nodeFillLuminance(svgOf(container))).toBeLessThan(0.3), { timeout: 15000 });
  });

  // KT-2605: the open fullscreen view used to keep the SVG it was opened with.
  it('keeps an open fullscreen view on the latest source and theme', async () => {
    const ui = (source: string) => <I18nProvider><MermaidDiagram source={source} /></I18nProvider>;
    const { container, rerender } = render(ui(FLOW));
    await waitFor(() => expect(svgOf(container)).not.toBeNull(), { timeout: 15000 });
    fireEvent.click(screen.getByRole('button', { name: 'Plein écran' }));
    await waitFor(() => expect(fullscreenSvg()?.textContent).toContain('Ouvrir'));

    rerender(ui('flowchart TD\n  A[Nouvelle étape] --> B[Terminé]'));
    await waitFor(() => expect(fullscreenSvg()?.textContent).toContain('Nouvelle étape'), { timeout: 15000 });
    expect(nodeFillLuminance(fullscreenSvg())).toBeGreaterThan(0.6);

    act(() => document.documentElement.setAttribute('data-theme', 'dark'));
    await waitFor(() => expect(nodeFillLuminance(fullscreenSvg())).toBeLessThan(0.3), { timeout: 15000 });
    expect(fullscreenSvg()?.textContent).toContain('Nouvelle étape');
  });

  // KT-2606: the popup is white paper, whatever the app theme.
  it('prints a dark diagram in dark ink and leaves the screen as it was', async () => {
    document.documentElement.setAttribute('data-theme', 'dark');
    const { container } = render(<I18nProvider><MermaidDiagram source={FLOW} /></I18nProvider>);
    await waitFor(() => expect(svgOf(container)).not.toBeNull(), { timeout: 15000 });
    const onScreen = svgOf(container)!.outerHTML;
    const write = vi.fn();
    const open = vi.spyOn(window, 'open').mockReturnValue(
      { closed: false, close: vi.fn(), document: { write, close: vi.fn() } } as unknown as Window,
    );
    fireEvent.click(screen.getByRole('button', { name: 'Imprimer' }));
    await waitFor(() => expect(write).toHaveBeenCalledTimes(1), { timeout: 15000 });
    open.mockRestore();
    const printed = new DOMParser().parseFromString(String(write.mock.calls[0][0]), 'text/html').querySelector('svg');
    expect(printed?.textContent).toContain('Ouvrir');
    expect(nodeFillLuminance(printed)).toBeGreaterThan(0.6);
    expect(svgOf(container)!.outerHTML).toBe(onScreen);
    // The next drawing on screen still follows the app theme.
    expect(nodeFillLuminance(svgOf(container))).toBeLessThan(0.3);
  });

  it('keeps a broken diagram to its own block and still draws the next one', async () => {
    const { container } = render(
      <I18nProvider>
        <MermaidDiagram source={'flowchart TD\n  A --> (((('} />
        <MermaidDiagram source={'sequenceDiagram\n  Alice->>Bob: Bonjour'} />
      </I18nProvider>,
    );
    await waitFor(() => expect(screen.getByText('Bonjour')).toBeInTheDocument(), { timeout: 15000 });
    await waitFor(() => expect(container.querySelectorAll('.kronn-mermaid-svg svg')).toHaveLength(1));
    // Mermaid 13 codes it SYNTAX: the notice asks to check the syntax.
    expect(container.querySelector('.kronn-mermaid-error')).toHaveTextContent('vérifiez la syntaxe');
    expect(document.body.textContent).not.toMatch(/Syntax error in text|mermaid version/i);
  });
});
