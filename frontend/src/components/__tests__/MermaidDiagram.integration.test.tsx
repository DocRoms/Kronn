// MermaidDiagram with the real Mermaid (no mock): the 13.x rewrite renders
// without a DOM shim, so the labels, an inert output for a `javascript:` link,
// the theme switch and a failure kept to its own block are checked on its SVG.
import { afterEach, describe, expect, it } from 'vitest';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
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

  it('redraws for a dark theme', async () => {
    const { container } = render(<I18nProvider><MermaidDiagram source={FLOW} /></I18nProvider>);
    await waitFor(() => expect(svgOf(container)).not.toBeNull(), { timeout: 15000 });
    const light = svgOf(container)!.outerHTML;
    act(() => document.documentElement.setAttribute('data-theme', 'dark'));
    await waitFor(() => expect(svgOf(container)!.outerHTML).not.toBe(light), { timeout: 15000 });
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
