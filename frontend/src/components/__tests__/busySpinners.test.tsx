/**
 * KT-1873 — a busy spinner that does not turn reads as a frozen screen.
 */
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ContextFile } from '../../types/generated';

vi.mock('../../lib/api', () => ({
  discussions: { contextFileBlob: () => new Promise<Blob>(() => {}) },
}));

import { CopyAssetButton } from '../CopyAssetButton';

const SRC = 'src';
const UTILITIES_CSS = readFileSync('src/styles/utilities.css', 'utf8');
const RESET_CSS = readFileSync('src/styles/reset.css', 'utf8');

// Animated by a parent rule (`.plan-task-progress svg`), not by its own class.
const PARENT_ANIMATED = new Set(['components/DiscussionPlanPanel.tsx:.plan-task-progress']);

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === '__tests__' ? [] : sourceFiles(path);
    return /\.tsx$/.test(name) && !/\.test\.tsx$/.test(name) ? [path] : [];
  });
}

afterEach(() => {
  document.head.querySelectorAll('style[data-busy-spinner-test]').forEach(node => node.remove());
});

describe('busy spinners', () => {
  it('turns the copy spinner while an asset is being copied', async () => {
    const style = document.createElement('style');
    style.dataset['busySpinnerTest'] = '';
    style.textContent = UTILITIES_CSS;
    document.head.appendChild(style);
    const file = { id: 'f1', discussion_id: 'd1', mime_type: 'text/plain' } as ContextFile;
    const env = { secure: true, clipboard: { writeText: vi.fn(), write: vi.fn() }, toPng: vi.fn() };
    render(<CopyAssetButton file={file} kind="text" t={key => key} env={env} />);
    await act(async () => { fireEvent.click(screen.getByTestId('attachment-copy')); });
    const svg = screen.getByTestId('attachment-copy').querySelector('svg') as SVGElement;
    expect(getComputedStyle(svg).getPropertyValue('animation')).toMatch(/^spin .*infinite$/);
  });

  it('stills every animation under prefers-reduced-motion', () => {
    const reduced = RESET_CSS.match(/@media \(prefers-reduced-motion: reduce\) \{[\s\S]*?\n\}/)?.[0] ?? '';
    expect(reduced).toMatch(/animation-iteration-count: 1 !important/);
  });

  it('never draws a Loader2 without an animation (WorkflowWizard Save, WorkflowDetail Launch, …)', () => {
    const still: string[] = [];
    for (const file of sourceFiles(SRC)) {
      const source = readFileSync(file, 'utf8');
      for (const match of source.matchAll(/<Loader2\b[^>]*?\/>/g)) {
        const tag = match[0];
        if (/className=|animation:/.test(tag)) continue;
        const rel = relative(SRC, file);
        const before = source.slice(Math.max(0, match.index - 400), match.index);
        if ([...PARENT_ANIMATED].some(entry => {
          const [path, parent] = entry.split(':');
          return path === rel && before.includes(parent.slice(1));
        })) continue;
        still.push(`${rel}:${source.slice(0, match.index).split('\n').length}`);
      }
    }
    expect(still).toEqual([]);
  });
});
