import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { DetailHeader } from './DetailHeader';
import { StatusBadge } from './StatusBadge';
import { describeHeaderContract } from '../../test/headerContract';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

describeHeaderContract('DetailHeader', DetailHeader, 'detail');

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const css = readFileSync(join(SRC, 'components', 'ui', 'DetailHeader.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');

/** The body of the `@media` block whose condition is `query`. */
function mediaBlock(text: string, query: string): string {
  const start = text.indexOf(`@media ${query}`);
  if (start < 0) return '';
  let depth = 0;
  for (let i = text.indexOf('{', start); i < text.length; i += 1) {
    if (text[i] === '{') depth += 1;
    if (text[i] === '}' && --depth === 0) return text.slice(start, i);
  }
  return '';
}

describe('DetailHeaderShell — removed, every detail is on DetailHeader (KT-1898)', () => {
  const sources = (dir: string): string[] => readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === 'node_modules' ? [] : sources(path);
    return /\.(ts|tsx|js|jsx|mjs)$/.test(name) ? [path] : [];
  });
  const IMPORT = /(?:\bfrom\s*|\bimport\s*\(\s*|\bimport\s+|\bvi\.mock\(\s*)['"][^'"]*\/DetailHeaderShell(?:\.tsx?)?['"]/;

  it('is gone, and nothing imports it', () => {
    expect(existsSync(join(SRC, 'components', 'DetailHeaderShell.tsx'))).toBe(false);
    expect(sources(SRC).filter(path => IMPORT.test(readFileSync(path, 'utf8')))).toEqual([]);
  });
});

describe('DetailHeader', () => {
  it('names the object (the page h1) with its id and state on the title line', () => {
    render(
      <DetailHeader
        title="Nightly digest"
        idChip={<code>wf-42</code>}
        status={<StatusBadge tone="success">Active</StatusBadge>}
        description="Cron · every night"
        primaryAction={<button type="button">Run now</button>}
      />,
    );
    const heading = screen.getByRole('heading', { level: 1 });
    expect(heading).toHaveTextContent('Nightly digest');
    // The id and the state sit beside the heading, not inside its name.
    expect(heading).not.toHaveTextContent('wf-42');
    const row = heading.parentElement!;
    expect(row).toHaveTextContent('wf-42');
    expect(row).toHaveTextContent('Active');
  });

  it('keeps a long title on one line on a wide screen so the actions stay on screen', () => {
    const long = 'A very long discussion title '.repeat(10);
    render(<DetailHeader title={long} primaryAction={<button type="button">Run now</button>} />);
    expect(screen.getByRole('heading', { level: 1 })).toHaveClass('ui-header-title');
    expect(screen.getByRole('button', { name: 'Run now' }).closest('.ui-header-actions')).toBeTruthy();
  });

  it('puts the slots in order: icon, title, favourite, id, status; primary, secondary, Details, menu', () => {
    const { container } = render(
      <DetailHeader
        icon={<span data-testid="icon">i</span>}
        title="Nightly digest"
        favorite={<button type="button">Pin</button>}
        idChip={<button type="button">#wf-42</button>}
        status={<StatusBadge tone="success">Active</StatusBadge>}
        primaryAction={<button type="button">Run</button>}
        secondaryActions={[<button key="e" type="button">Edit</button>, <button key="x" type="button">Export</button>]}
        details={{ onToggle: () => {}, expanded: false, controls: 'panel' }}
        menu={{ items: [], destructiveItem: { id: 'delete', label: 'Delete…', onSelect: () => {} } }}
      />,
    );
    expect(container.querySelector('.ui-header-leading')).toContainElement(screen.getByTestId('icon'));
    const meta = container.querySelector('.ui-header-meta')!;
    expect([...meta.querySelectorAll('button')].map(b => b.textContent)).toEqual(['Pin', '#wf-42']);
    const actions = container.querySelector('.ui-header-actions')!;
    expect([...actions.querySelectorAll('button')].map(b => b.textContent || b.getAttribute('aria-label')))
      .toEqual(['Run', 'Edit', 'Export', 'ui.detail.details', 'ui.detail.more']);
    expect(screen.getByRole('button', { name: 'ui.detail.details' })).toHaveAttribute('aria-controls', 'panel');
  });

  it('ends the "…" menu with Delete, in the danger style, after a separator', async () => {
    const onDelete = vi.fn();
    render(
      <DetailHeader
        title="Nightly digest"
        menu={{
          items: [{ id: 'export', label: 'Export', onSelect: () => {} }],
          destructiveItem: { id: 'delete', label: 'Delete…', onSelect: onDelete },
        }}
      />,
    );
    await userEvent.click(screen.getByRole('button', { name: 'ui.detail.more' }));
    const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
    expect(items.map(item => item.textContent)).toEqual(['Export', 'Delete…']);
    expect(items[items.length - 1]).toHaveAttribute('data-destructive', 'true');
    await userEvent.click(items[1]);
    expect(onDelete).toHaveBeenCalledOnce();
  });

  it('leaves the detail on Escape, but not from a field or with a menu open', async () => {
    const onClose = vi.fn();
    render(
      <DetailHeader
        title="Nightly digest"
        description={<input aria-label="Name" />}
        menu={{ items: [{ id: 'a', label: 'Export', onSelect: () => {} }], destructiveItem: { id: 'd', label: 'Delete', onSelect: () => {} } }}
        onClose={onClose}
      />,
    );
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Name' }), { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();
    const trigger = screen.getByRole('button', { name: 'ui.detail.more' });
    await userEvent.click(trigger);
    await userEvent.keyboard('{Escape}');
    expect(onClose).not.toHaveBeenCalled();
    // The trigger's hover tooltip owns the next Escape; away from it, Escape leaves.
    await userEvent.unhover(trigger);
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('draws no cross: closing is Escape or the back arrow', () => {
    const onBack = vi.fn();
    render(<DetailHeader title="Nightly digest" onBack={onBack} onClose={() => {}} />);
    expect(screen.queryByRole('button', { name: /close/i })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'ui.detail.back' }));
    expect(onBack).toHaveBeenCalledOnce();
  });

  it('shows the back arrow under the first breakpoint only', () => {
    expect(css).toMatch(/^\.ui-detail-header \.ui-detail-header-back\s*\{\s*display:\s*none/m);
    expect(mediaBlock(css, '(max-width: 639px)')).toMatch(/\.ui-detail-header-back\s*\{\s*display:\s*inline-flex/);
  });

  // Variant A (owner): at 400 px nothing is clipped, the full title shows.
  it('wraps under 640 px: the full title on its own line, then the identity, then the actions', () => {
    const narrow = mediaBlock(css, '(max-width: 639px)');
    expect(narrow).toMatch(/\.ui-detail-header\s*\{[^}]*flex-wrap:\s*wrap/);
    expect(narrow).toMatch(/\.ui-detail-header \.ui-header-title\s*\{[^}]*flex:\s*1 1 100%[^}]*white-space:\s*normal/);
    expect(narrow).toMatch(/\.ui-detail-header \.ui-header-title-row\s*\{[^}]*flex-wrap:\s*wrap/);
    expect(narrow).toMatch(/\.ui-detail-header \.ui-header-actions\s*\{[^}]*flex:\s*1 1 100%[^}]*flex-wrap:\s*wrap/);
    expect(narrow).not.toMatch(/text-overflow|overflow:\s*hidden/);
  });

  // Lot 3 review — with the side panel open the title shrank to « ac… » and
  // the Artifact's chips ran under « Open in new tab ». At every width the
  // identity keeps room for its title, then the actions wrap under it.
  it('wraps the actions under the identity when the title would lose its minimum', () => {
    const wide = css.slice(0, css.indexOf('@media'));
    expect(wide).toMatch(/\.ui-detail-header\s*\{[^}]*flex-wrap:\s*wrap/);
    expect(wide).toMatch(/\.ui-detail-header \.ui-header-identity\s*\{[^}]*min-width:\s*min\(16rem, 100%\)/);
    expect(wide).toMatch(/\.ui-detail-header \.ui-header-title-row\s*\{[^}]*flex-wrap:\s*wrap/);
    expect(wide).toMatch(/\.ui-detail-header \.ui-header-actions\s*\{[^}]*flex-wrap:\s*wrap/);
    // A chip never wraps inside its pill; its row wraps instead.
    for (const slot of ['meta', 'status', 'description']) {
      expect(wide).toMatch(new RegExp(`\\.ui-detail-header \\.ui-header-${slot} > \\*[^{]*\\{[^}]*white-space:\\s*nowrap`));
    }
  });
});
