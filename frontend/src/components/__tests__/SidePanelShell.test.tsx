import { afterEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, within } from '@testing-library/react';
import { useState } from 'react';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { SidePanelShell } from '../SidePanelShell';
import { SidePanelHeaderSlot } from '../SidePanelHeaderSlot';
import { cssText, maxWidthBlock } from '../../test/cssBlocks';
import { BREAKPOINTS } from '../../styles/designTokens';

function Harness({ onDelete = vi.fn(), onClose = vi.fn() }: { onDelete?: () => void; onClose?: () => void }) {
  const [active, setActive] = useState('settings');
  return (
    <SidePanelShell
      testId="shell"
      title="My discussion"
      railLabel="Discussion panels"
      activeId={active}
      onSelect={setActive}
      onClose={onClose}
      closeLabel="Close"
      menuLabel="More actions"
      menuActions={[
        { id: 'export', label: 'Export', icon: null, onSelect: vi.fn() },
        { id: 'delete', label: 'Delete', icon: null, danger: true, onSelect: onDelete },
      ]}
      items={[
        { id: 'settings', label: 'Settings', description: 'Discussion settings', icon: null },
        { id: 'plan', label: 'Plan', icon: null, badge: 3 },
        { id: 'git', label: 'Git', icon: null },
      ]}
    >
      <p>body of {active}</p>
    </SidePanelShell>
  );
}

describe('SidePanelShell', () => {
  it('renders a vertical tablist named by the visible labels, with the title in the header', () => {
    render(<Harness />);
    expect(screen.getByRole('heading', { name: 'My discussion' })).toBeInTheDocument();
    const rail = screen.getByRole('tablist', { name: 'Discussion panels' });
    expect(rail).toHaveAttribute('aria-orientation', 'vertical');
    const settings = screen.getByRole('tab', { name: 'Settings' });
    expect(settings).toHaveAttribute('aria-selected', 'true');
    expect(settings).toHaveAttribute('title', 'Discussion settings');
    expect(screen.getByRole('tabpanel')).toHaveTextContent('body of settings');
    expect(screen.getByRole('tab', { name: /Plan/ })).toHaveTextContent('3');
  });

  it('shows a badge only on the tab that has one, and carries no badge otherwise', () => {
    render(<Harness />);
    const badges = document.querySelectorAll('.side-panel-shell-badge');
    expect(badges).toHaveLength(1);
    expect(screen.getByRole('tab', { name: /Plan/ }).querySelector('.side-panel-shell-badge')?.textContent).toBe('3');
    expect(screen.getByRole('tab', { name: 'Git' }).querySelector('.side-panel-shell-badge')).toBeNull();
  });

  it('moves between tabs with the arrow keys, Home and End', () => {
    render(<Harness />);
    const rail = screen.getByRole('tablist');
    fireEvent.keyDown(rail, { key: 'ArrowDown' });
    expect(screen.getByRole('tab', { name: /Plan/ })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tab', { name: /Plan/ })).toHaveFocus();
    fireEvent.keyDown(rail, { key: 'End' });
    expect(screen.getByRole('tab', { name: 'Git' })).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(rail, { key: 'ArrowDown' });
    expect(screen.getByRole('tab', { name: 'Settings' })).toHaveAttribute('aria-selected', 'true');
    fireEvent.keyDown(rail, { key: 'ArrowUp' });
    expect(screen.getByRole('tab', { name: 'Git' })).toHaveAttribute('aria-selected', 'true');
  });

  it('runs actions from the « ⋯ » menu and closes from the header', () => {
    const onDelete = vi.fn();
    const onClose = vi.fn();
    render(<Harness onDelete={onDelete} onClose={onClose} />);
    expect(screen.queryByRole('menu')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
    expect(onDelete).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('menu')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Close' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('closes the menu on Escape without letting the key reach the page', () => {
    const pageEscape = vi.fn();
    window.addEventListener('keydown', pageEscape);
    render(<Harness />);
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    fireEvent.keyDown(screen.getByRole('menuitem', { name: 'Export' }), { key: 'Escape' });
    expect(screen.queryByRole('menu')).toBeNull();
    expect(pageEscape).not.toHaveBeenCalled();
    window.removeEventListener('keydown', pageEscape);
  });
});

/** A view as the six discussion panels are: its own header when it stands
 *  alone, its meta and actions handed to the shell inside it. */
function View({ name, count, onRefresh }: { name: string; count?: number; onRefresh?: () => void }) {
  return (
    <aside aria-label={name}>
      <SidePanelHeaderSlot
        meta={count != null ? <span>{count} items</span> : undefined}
        actions={onRefresh ? <button type="button" onClick={onRefresh}>Refresh</button> : undefined}
        standalone={<header className="view-own-header"><h2>{name}</h2></header>}
      />
      <p>content of {name}</p>
    </aside>
  );
}

function ViewsHarness({ onRefresh }: { onRefresh: () => void }) {
  const [active, setActive] = useState('files');
  return (
    <SidePanelShell
      testId="shell"
      title="My discussion"
      railLabel="Discussion panels"
      activeId={active}
      onSelect={setActive}
      onClose={vi.fn()}
      closeLabel="Close"
      closeTestId="shell-close"
      menuLabel="More actions"
      menuActions={[
        { id: 'export', label: 'Export', icon: null, onSelect: vi.fn() },
        { id: 'copy-id', label: 'Copy the id', icon: null, onSelect: vi.fn() },
        { id: 'delete', label: 'Delete', icon: null, danger: true, onSelect: vi.fn() },
      ]}
      items={[
        { id: 'files', label: 'Files', icon: null },
        { id: 'git', label: 'Git', icon: null },
        { id: 'settings', label: 'Settings', icon: null },
      ]}
    >
      {active === 'files' && <View name="Files" count={3} />}
      {active === 'git' && <View name="Git" onRefresh={onRefresh} />}
      {active === 'settings' && <View name="Settings" />}
    </SidePanelShell>
  );
}

describe('SidePanelShell — one header above its tabs (KT-1884)', () => {
  it('shows one header, whatever the view: its title, the view name and meta, the view actions', () => {
    const onRefresh = vi.fn();
    render(<ViewsHarness onRefresh={onRefresh} />);
    const shell = screen.getByTestId('shell');
    for (const tab of within(shell).getAllByRole('tab')) {
      fireEvent.click(tab);
      expect(within(shell).getAllByRole('heading'), `${tab.textContent}: one heading`).toHaveLength(1);
      expect(within(shell).getByRole('heading', { level: 2 })).toHaveTextContent('My discussion');
      expect(shell.querySelector('.view-own-header'), `${tab.textContent}: no header of its own`).toBeNull();
      expect(shell.querySelectorAll('.ui-header')).toHaveLength(1);
      expect(shell.querySelector('.side-panel-shell-view')).toHaveTextContent(tab.textContent!);
    }

    // The header sits above the rail and the view, never inside them.
    const header = shell.querySelector('.ui-drawer-header')!;
    expect(header.nextElementSibling).toHaveClass('side-panel-shell-main');

    fireEvent.click(within(shell).getByRole('tab', { name: 'Files' }));
    expect(shell.querySelector('.side-panel-shell-meta')).toHaveTextContent('3 items');
    fireEvent.click(within(shell).getByRole('tab', { name: 'Git' }));
    expect(shell.querySelector('.side-panel-shell-meta')).toBeEmptyDOMElement();
    const refresh = within(header as HTMLElement).getByRole('button', { name: 'Refresh' });
    fireEvent.click(refresh);
    expect(onRefresh).toHaveBeenCalledTimes(1);
    // The view's actions, then the menu, then the close button, last.
    const buttons = within(header as HTMLElement).getAllByRole('button');
    expect(buttons.map(b => b.getAttribute('aria-label') ?? b.textContent)).toEqual(['Refresh', 'More actions', 'Close']);
  });

  it('draws the view\'s own header when the view stands alone', () => {
    render(<View name="Files" count={3} />);
    expect(screen.getByRole('heading', { name: 'Files' })).toBeInTheDocument();
  });

  it('opens the menu in <body>, out of the panel, so no view header can sit over its entries', () => {
    render(<ViewsHarness onRefresh={vi.fn()} />);
    const shell = screen.getByTestId('shell');
    fireEvent.click(screen.getByTestId('side-panel-menu-btn'));
    const menu = screen.getByRole('menu');
    expect(shell).not.toContainElement(menu);
    expect(menu.parentElement).toBe(document.body);
    // Delete is the one destructive entry: last, after a separator.
    expect(within(menu).getAllByRole('menuitem').map(i => i.textContent)).toEqual(['Export', 'Copy the id', 'Delete']);
    expect(within(menu).getByRole('menuitem', { name: 'Delete' })).toHaveAttribute('data-destructive', 'true');
  });
});

// ── Reachability at every width (KT-1884) ─────────────────────────────────────
// happy-dom computes no layout, so the rule is read from the stylesheets: the
// shell's body is a positioned, isolated box, and the shell's rule on a view
// wins over every rule a view's root has for its own placement.

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const SHELL_CSS = join(SRC, 'components', 'SidePanelShell.css');
/** The root classes of the six views of the discussion side panel. */
const VIEW_ROOTS = [
  'disc-tool-panel', 'disc-settings-panel', 'plan-panel', 'git-panel', 'terminal-panel',
  'disc-assets-panel', 'disc-notes-panel',
];

function cssFiles(dir: string): string[] {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === 'node_modules' ? [] : cssFiles(path);
    return name.endsWith('.css') ? [path] : [];
  });
}

function rulesOf(text: string): { selector: string; body: string }[] {
  return [...text.matchAll(/([^{}]+)\{([^{}]*)\}/g)].flatMap(([, sel, body]) =>
    sel.replace(/@media[^{]*$/, '').split(',').map(s => s.trim()).filter(Boolean).map(selector => ({ selector, body })));
}

/** [ids, classes + attributes + pseudo-classes, elements]. */
function specificity(selector: string): [number, number, number] {
  const ids = (selector.match(/#[\w-]+/g) ?? []).length;
  const classes = (selector.match(/\.[\w-]+|\[[^\]]*\]|:(?!:)[\w-]+/g) ?? []).length;
  const elements = (selector.replace(/\[[^\]]*\]|[.#:][\w-]+/g, ' ').match(/(^|[\s>+~])[a-z][\w-]*/gi) ?? []).length;
  return [ids, classes, elements];
}

const greater = (a: number[], b: number[]) => a[0] !== b[0] ? a[0] > b[0] : a[1] !== b[1] ? a[1] > b[1] : a[2] > b[2];

describe('SidePanelShell — the rail, the header and the menu stay reachable (KT-1884)', () => {
  const shell = cssText(SHELL_CSS);
  const SHELL_VIEW = '.side-panel-shell .side-panel-shell-body > *';
  const shellView = rulesOf(shell).filter(r => r.selector === SHELL_VIEW).map(r => r.body).join(';');

  it('keeps each view inside the body: a positioned, isolated box', () => {
    const body = rulesOf(shell).filter(r => r.selector === '.side-panel-shell-body').map(r => r.body).join(';');
    expect(body).toMatch(/position:\s*relative/);
    expect(body).toMatch(/isolation:\s*isolate/);
    expect(body).toMatch(/overflow:\s*hidden/);
    expect(shellView).toMatch(/position:\s*relative/);
    expect(shellView).toMatch(/inset:\s*auto/);
    expect(shellView).toMatch(/z-index:\s*auto/);
  });

  it('wins over every placement a view root takes for itself, at every width (the Files view under 768px)', () => {
    const placing = /(?:^|;)\s*(position|z-index|inset|top|left|right|bottom)\s*:/;
    const offenders = cssFiles(SRC).filter(file => file !== SHELL_CSS).flatMap(file =>
      rulesOf(cssText(file))
        .filter(({ selector, body }) => {
          const last = selector.split(/[\s>+~]+/).pop() ?? '';
          return VIEW_ROOTS.some(root => new RegExp(`\\.${root}(?![\\w-])`).test(last)) && placing.test(body);
        })
        .map(({ selector }) => ({ file: file.slice(SRC.length + 1), selector })));
    // The Files view's own full-screen rule is among them: the check is not vacuous.
    expect(offenders.map(o => o.selector)).toContain('.disc-assets-panel');
    for (const { file, selector } of offenders) {
      expect(greater(specificity(SHELL_VIEW), specificity(selector)), `${file}: ${selector}`).toBe(true);
    }
  });

  it('lets the view shrink to the window under 768px', () => {
    const narrow = shell.slice(shell.indexOf('@media (max-width: 767px)'));
    expect(narrow).toMatch(/\.side-panel-shell \.side-panel-shell-body > \*\s*\{[^}]*min-width:\s*0/);
  });
});

// ── The view's line: name, then meta, cut with « … » (KT-1884) ────────────────
// happy-dom computes no layout either: the DOM is checked by render, the
// one-line ellipsis by the rules that make it.

describe('SidePanelShell — the view name and its meta on one line that ellipsizes (KT-1884)', () => {
  const shell = cssText(SHELL_CSS);
  const frame = cssText(join(SRC, 'components', 'ui', 'headerFrame.css'));
  const body = (text: string, selector: string) =>
    rulesOf(text).filter(r => r.selector === selector).map(r => r.body).join(';');
  const META_CHILD = '.side-panel-shell-header .side-panel-shell-meta > *';
  /** What the six views hand to the meta (Plan, Git diff, Files and Notes hand a span). */
  const VIEW_META_CLASSES = ['plan-panel-meta', 'plan-panel-progress', 'git-header-path'];

  it('puts a long meta in the compact description, as inline text after the view name', () => {
    const long = 'Fifty-seven assets shared or generated, in a locale that says it at much greater length';
    function LongMeta() {
      return (
        <SidePanelShell
          title="My discussion"
          railLabel="Panels"
          items={[{ id: 'files', label: 'A rather long view name', icon: null }]}
          activeId="files"
          onSelect={vi.fn()}
          onClose={vi.fn()}
          closeLabel="Close"
        >
          <SidePanelHeaderSlot meta={<span className="plan-panel-progress">{long}</span>} standalone={null} />
        </SidePanelShell>
      );
    }
    render(<LongMeta />);
    const header = document.querySelector('.ui-drawer-header')!;
    expect(header).toHaveAttribute('data-compact');
    const description = header.querySelector('.ui-header-description')!;
    expect([...description.children].map(child => child.className))
      .toEqual(['side-panel-shell-view', 'side-panel-shell-meta']);
    expect(description.querySelector('.side-panel-shell-meta')).toHaveTextContent(long);
  });

  it('ends the line with an ellipsis: a block line in the frame, inline text in the shell', () => {
    const line = body(frame, '.ui-header[data-compact] .ui-header-description');
    expect(line).toMatch(/display:\s*block/);
    expect(line).toMatch(/text-overflow:\s*ellipsis/);
    expect(line).toMatch(/white-space:\s*nowrap/);
    expect(line).toMatch(/overflow:\s*hidden/);
    // A box inside the line would be clipped, not cut with « … »: the view
    // name, the meta and what a view hands to it are all inline.
    expect(body(shell, '.side-panel-shell-view')).toMatch(/display:\s*inline\s*(;|$)/);
    expect(body(shell, '.side-panel-shell-meta')).toMatch(/display:\s*inline\s*(;|$)/);
    expect(body(shell, META_CHILD)).toMatch(/display:\s*inline\s*(;|$)/);
  });

  it('sets every view\'s meta on the view name\'s line and in its size, whatever the view\'s own rules', () => {
    const reset = body(shell, META_CHILD);
    expect(reset).toMatch(/margin:\s*0/);
    expect(reset).toMatch(/font-size:\s*inherit/);
    expect(reset).toMatch(/line-height:\s*inherit/);
    const moving = /(?:^|;)\s*(display|margin[\w-]*|font-size|line-height)\s*:/;
    const rivals = cssFiles(SRC).filter(file => file !== SHELL_CSS).flatMap(file =>
      rulesOf(cssText(file))
        .filter(({ selector, body: rules }) => {
          const last = selector.split(/[\s>+~]+/).pop() ?? '';
          return VIEW_META_CLASSES.some(name => new RegExp(`\\.${name}(?![\\w-])`).test(last)) && moving.test(rules);
        })
        .map(({ selector }) => ({ file: file.slice(SRC.length + 1), selector })));
    // The Plan's standalone progress (smaller, 3px lower) is among them: not vacuous.
    expect(rivals.map(r => r.selector)).toContain('.plan-panel-progress');
    for (const { file, selector } of rivals) {
      expect(greater(specificity(META_CHILD), specificity(selector)), `${file}: ${selector}`).toBe(true);
    }
  });

  it('leaves the leading zone empty and without a box when the view hands no way back', () => {
    render(<ViewsHarness onRefresh={vi.fn()} />);
    const header = screen.getByTestId('shell').querySelector('.ui-drawer-header')!;
    expect(header.querySelector('.side-panel-shell-view-leading')).toBeEmptyDOMElement();
    expect(body(shell, '.side-panel-shell-header .ui-header-leading')).toMatch(/display:\s*contents/);
    expect(body(shell, '.side-panel-shell-view-leading:empty')).toMatch(/display:\s*none/);
  });
});

// ── On the shared Drawer (KT-1900) ────────────────────────────────────────────
// Beside the page above the first breakpoint (no scrim, not aria-modal), full
// screen and modal under it. happy-dom lays nothing out: the widths are read
// from the stylesheets, the modality from a matchMedia stub.

function narrow(matches: boolean) {
  Object.defineProperty(window, 'matchMedia', {
    writable: true,
    configurable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: matches && query.includes(`${BREAKPOINTS.sm - 1}px`),
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  });
}

function Opener({ onClose = vi.fn(), single = false }: { onClose?: () => void; single?: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <main>
      <button type="button" onClick={() => setOpen(true)}>Details</button>
      <button type="button">In the page</button>
      {open && (
        <SidePanelShell
          testId="shell"
          title="My discussion"
          railLabel="Panels"
          items={single
            ? [{ id: 'notes', label: 'Notes', icon: null }]
            : [{ id: 'settings', label: 'Settings', icon: null }, { id: 'notes', label: 'Notes', icon: null }]}
          activeId="notes"
          onSelect={vi.fn()}
          onClose={() => { onClose(); setOpen(false); }}
          closeLabel="Close the panels"
        >
          <textarea aria-label="Draft" />
        </SidePanelShell>
      )}
    </main>
  );
}

describe('SidePanelShell — the shared Drawer (KT-1900)', () => {
  const original = window.matchMedia;
  afterEach(() => {
    Object.defineProperty(window, 'matchMedia', { writable: true, configurable: true, value: original });
  });

  it('sits beside the page above 640 px: a dialog named by its title, not modal, without a scrim', () => {
    narrow(false);
    render(<Opener />);
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    const panel = screen.getByRole('dialog', { name: 'My discussion' });
    expect(panel).toHaveClass('ui-drawer', 'side-panel-shell');
    expect(panel).not.toHaveAttribute('aria-modal');
    expect(document.querySelector('.ui-overlay-scrim')).toBeNull();
    expect(panel.closest('.ui-overlay')).toHaveAttribute('data-modal', 'false');
    expect(panel.closest('main')).toBeNull();
  });

  it('is modal under 640 px, where it fills the screen', () => {
    narrow(true);
    render(<Opener />);
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    const panel = screen.getByRole('dialog', { name: 'My discussion' });
    expect(panel).toHaveAttribute('aria-modal', 'true');
    expect(document.querySelector('.ui-overlay-scrim')).not.toBeNull();
  });

  it('puts the focus on the active tab, and gives it back to the opener on close', () => {
    narrow(false);
    render(<Opener />);
    const opener = screen.getByRole('button', { name: 'Details' });
    opener.focus();
    fireEvent.click(opener);
    expect(screen.getByRole('tab', { name: 'Notes' })).toHaveFocus();
    fireEvent.click(screen.getByRole('button', { name: 'Close the panels' }));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(opener).toHaveFocus();
  });

  it('closes with Escape, pressed in a field of the panel or in the page', () => {
    narrow(false);
    const onClose = vi.fn();
    render(<Opener onClose={onClose} />);
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Draft' }), { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('dialog')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    fireEvent.keyDown(screen.getByRole('button', { name: 'In the page' }), { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('is at least the small drawer width beside the page, the whole window under 640 px', () => {
    const shell = cssText(SHELL_CSS);
    const wide = rulesOf(shell.slice(0, shell.indexOf('@media')))
      .filter(r => r.selector === '.ui-drawer.side-panel-shell').map(r => r.body).join(';');
    expect(wide).toMatch(/min-width:\s*var\(--kr-overlay-w-sm\)/);
    const phone = maxWidthBlock(shell, BREAKPOINTS.sm - 1);
    expect(phone).toMatch(/\.ui-drawer\.side-panel-shell\s*\{[^}]*width:\s*100%/);
    expect(phone).toMatch(/\.ui-drawer\.side-panel-shell\s*\{[^}]*min-width:\s*0/);
    const drawer = maxWidthBlock(cssText(join(SRC, 'components', 'ui', 'Drawer.css')), BREAKPOINTS.sm - 1);
    expect(drawer).toMatch(/border-radius:\s*0/);
    // Beside the page, the empty part of the layer lets the page be used.
    const overlay = cssText(join(SRC, 'components', 'ui', 'overlay.css'));
    expect(overlay).toMatch(/\.ui-overlay\[data-modal="false"\]\s*\{[^}]*pointer-events:\s*none/);
    expect(overlay).toMatch(/\.ui-overlay\[data-modal="false"\] > \.ui-overlay-panel\s*\{[^}]*pointer-events:\s*auto/);
  });

  // Lot 3 review — the panel lay over the page's right part (header actions,
  // banners, forms): beside the page it now takes its own column.
  it('takes its own column beside the page: the app shell gives up its width, and gets it back on close', () => {
    narrow(false);
    const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return { width: this.classList.contains('side-panel-shell') ? 491 : 0, height: 0, top: 0, left: 0, right: 0, bottom: 0, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
    });
    const root = document.documentElement;
    render(<Opener />);
    expect(root.style.getPropertyValue('--side-panel-docked-w')).toBe('');
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    expect(root.style.getPropertyValue('--side-panel-docked-w')).toBe('491px');
    fireEvent.click(screen.getByRole('button', { name: 'Close the panels' }));
    expect(root.style.getPropertyValue('--side-panel-docked-w')).toBe('');
    rect.mockRestore();
    // The app shell reads it (Dashboard.css): the whole app ends where the panel starts.
    const dashboard = cssText(join(SRC, 'pages', 'Dashboard.css'));
    expect(dashboard).toMatch(/\.dash-app\s*\{[^}]*padding-inline-end:\s*var\(--side-panel-docked-w, 0\)/);
    // The old spacer, which sat in a different row on each page, is gone.
    expect(readFileSync(join(SRC, 'components', 'SidePanelShell.tsx'), 'utf8')).not.toContain('side-panel-shell-spacer');
  });

  // KT-2247 — « Détails » and « Activité » share one slot at the end edge.
  it('closes the panel already open when another one opens, and keeps the newer one\'s column', () => {
    narrow(false);
    const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return { width: this.classList.contains('side-panel-shell') ? 480 : 0, height: 0, top: 0, left: 0, right: 0, bottom: 0, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
    });
    function Two() {
      const [open, setOpen] = useState<Record<'a' | 'b', boolean>>({ a: true, b: false });
      const shell = (id: 'a' | 'b') => (
        <SidePanelShell
          testId={`shell-${id}`} title={id} railLabel="Views" closeLabel="Close" items={[]} activeId=""
          onSelect={() => {}} onClose={() => setOpen(current => ({ ...current, [id]: false }))}
        >
          <p>{id}</p>
        </SidePanelShell>
      );
      return (
        <>
          <button type="button" onClick={() => setOpen(current => ({ ...current, b: true }))}>Open b</button>
          {open.a && shell('a')}
          {open.b && shell('b')}
        </>
      );
    }
    render(<Two />);
    expect(screen.getByTestId('shell-a')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Open b' }));
    expect(screen.queryByTestId('shell-a')).toBeNull();
    expect(screen.getByTestId('shell-b')).toBeInTheDocument();
    expect(document.documentElement.style.getPropertyValue('--side-panel-docked-w')).toBe('480px');
    rect.mockRestore();
  });

  it('reserves nothing under 640 px, where it is modal over the page', () => {
    narrow(true);
    render(<Opener />);
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    expect(document.documentElement.style.getPropertyValue('--side-panel-docked-w')).toBe('');
  });

  it('draws no rail for a single view: the header names it, the focus goes to the panel', () => {
    narrow(false);
    render(<Opener single />);
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    const panel = screen.getByRole('dialog', { name: 'My discussion' });
    expect(within(panel).queryByRole('tablist')).toBeNull();
    expect(within(panel).queryByRole('tabpanel')).toBeNull();
    expect(panel.querySelector('.side-panel-shell-view')).toHaveTextContent('Notes');
    expect(panel.querySelector('.side-panel-shell-main')).toHaveAttribute('data-rail', 'false');
    expect(panel.contains(document.activeElement)).toBe(true);
    // Its width goes back to the view.
    expect(cssText(SHELL_CSS)).toMatch(/\.side-panel-shell-main\[data-rail='false'\]\s*\{[^}]*--side-panel-rail-w:\s*0px/);
  });
});

// KT-2327 — a side panel covered the app's navigation, and a view without a
// width of its own (the Artifact's « Synchroniser ») widened the drawer.
describe('SidePanelShell — under the app\'s top bar, at the shell\'s width (KT-2327)', () => {
  const body = (text: string, selector: string) =>
    rulesOf(text).filter(r => r.selector === selector).map(r => r.body).join(';');
  const shell = cssText(SHELL_CSS);

  it('starts every side panel under the top bar the app publishes', () => {
    expect(body(shell, '.ui-overlay:has(> .side-panel-shell)')).toMatch(/top:\s*var\(--app-bar-h, 0px\)/);
  });

  it('keeps the top bar the whole window wide while a panel is docked beside the page', () => {
    const dashboard = cssText(join(SRC, 'pages', 'Dashboard.css'));
    expect(body(dashboard, '.dash-nav')).toMatch(/margin-inline-end:\s*calc\(-1 \* var\(--side-panel-docked-w, 0px\)\)/);
  });

  it('sets the view\'s width once, so a long unbroken line wraps instead of widening the drawer', () => {
    // A definite width: the drawer sizes from it, not from what the view holds.
    expect(body(shell, '.side-panel-shell-body')).toMatch(/(?:^|;)\s*width:\s*var\(--side-panel-view-w, var\(--kr-panel-w\)\)/);
    const view = body(shell, '.side-panel-shell .side-panel-shell-body > *');
    expect(view).toMatch(/(?:^|;)\s*width:\s*auto/);
    expect(view).toMatch(/overflow-wrap:\s*anywhere/);
  });

  it('lets a view ask for more room only through the shell\'s variable, on the body', () => {
    const askers = cssFiles(SRC).flatMap(file => rulesOf(cssText(file))
      .filter(({ body: text }) => /--side-panel-view-w\s*:/.test(text))
      .map(({ selector }) => selector));
    // The Git view, expanded, is the one that does today.
    expect(askers).toEqual(['.side-panel-shell-body:has(> .git-panel[data-expanded="true"])']);
  });
});
