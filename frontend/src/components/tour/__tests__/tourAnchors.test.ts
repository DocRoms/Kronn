import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { TOUR_STEPS } from '../tourSteps';

/**
 * KT-117 — a tour step is a contract with the UI, and nothing enforced it.
 * `usage-header` was renamed to `settings-usage` and the step kept pointing at
 * the old name: the step went silently dead, and until the overlay fix a dead
 * step froze the app behind an invisible backdrop.
 *
 * This walks the real source instead of a hand-maintained list, so renaming an
 * anchor without updating the tour fails here rather than in a user's browser.
 */
const SRC = join(__dirname, '..', '..', '..');

function collectSources(dir: string, out: string[] = []): string[] {
  for (const entry of readdirSync(dir)) {
    if (entry === 'node_modules' || entry.startsWith('.')) continue;
    const full = join(dir, entry);
    if (statSync(full).isDirectory()) collectSources(full, out);
    else if (/\.tsx?$/.test(entry) && !/\.test\.tsx?$/.test(entry)) out.push(full);
  }
  return out;
}

const sources = collectSources(SRC)
  .filter(path => !path.includes(join('components', 'tour')))
  .map(path => readFileSync(path, 'utf8'));

/** Anchors built by template literal, e.g. ``data-tour-id={`nav-${id}`}``. */
function hasDynamicAnchor(id: string): boolean {
  return sources.some(source =>
    [...source.matchAll(/data-tour-id=\{`([^`$]*)\$\{/g)]
      .some(match => id.startsWith(match[1]) && match[1].length > 0),
  );
}

describe('tour anchors exist in the app', () => {
  const anchored = TOUR_STEPS
    .flatMap(step => [
      { id: step.id, selector: step.selector },
      ...(step.secondarySelectors ?? []).map((selector, index) => ({
        id: `${step.id} (secondary ${index + 1})`,
        selector,
      })),
    ])
    .filter((step): step is { id: string; selector: string } => !!step.selector);

  it('every data-tour-id a step targets is present in the source', () => {
    const missing = anchored
      .map(step => ({ step, tourId: /\[data-tour-id="([^"]+)"\]/.exec(step.selector)?.[1] }))
      .filter((entry): entry is { step: { id: string; selector: string }; tourId: string } =>
        !!entry.tourId)
      .filter(({ tourId }) =>
        !sources.some(source => source.includes(`data-tour-id="${tourId}"`))
        && !sources.some(source => source.includes(`'data-tour-id': '${tourId}'`))
        // KT-1892 — a page hands the shell its list-bar anchors as data.
        && !sources.some(source => source.includes(`tourId: '${tourId}'`))
        && !hasDynamicAnchor(tourId))
      .map(({ step, tourId }) => `${step.id} → ${tourId}`);

    expect(missing, 'tour steps pointing at an anchor no longer in the UI').toEqual([]);
  });

  it('every class or id selector a step targets is present in the source', () => {
    const missing = anchored
      .filter(step => !step.selector.startsWith('[data-tour-id'))
      .filter(step => {
        // `.foo` → `className="… foo …"`; `#foo` → `id="foo"`.
        const token = step.selector.replace(/^[.#]/, '').split(/[\s>:[]/)[0];
        return !sources.some(source => source.includes(token));
      })
      .map(step => `${step.id} → ${step.selector}`);

    expect(missing, 'tour steps pointing at a class/id no longer in the UI').toEqual([]);
  });

  it('no step depends on data a brand-new user does not have yet', () => {
    // The profiles CHIP only carries its anchor on the first item of a list, so
    // a user with zero profiles — the tour's only audience — had no target.
    // Anchor such steps on the durable container instead.
    const conditional = TOUR_STEPS
      .filter(step => step.selector?.includes('profile-chip'))
      .map(step => step.id);
    expect(conditional, 'anchor on the container, not on a list row').toEqual([]);
  });

  it('anchors the copyable-ID step on the id next to the title, without opening any panel', () => {
    const step = TOUR_STEPS.find(candidate => candidate.id === 'copyable-ids');
    expect(step?.optionalWhenMissing).not.toBe(true);
    expect(step?.selector).toBe('[data-tour-id="discussion-id-pill"]');

    document.body.innerHTML = [
      '<button data-testid="disc-header-details-btn" aria-expanded="false"></button>',
      '<button data-tour-id="discussion-id-pill"></button>',
      '<button data-tour-id="message-id-pill"></button>',
    ].join('');
    const details = document.querySelector<HTMLElement>('[data-testid="disc-header-details-btn"]')!;
    const onClick = vi.fn();
    details.addEventListener('click', onClick);

    step?.beforeStep?.();

    expect(onClick).not.toHaveBeenCalled();
    expect(details).toHaveAttribute('aria-expanded', 'false');
    expect(document.querySelector('[data-tour-current-message-id="true"]')).not.toBeNull();
  });

  it('closes the new-discussion form in any UI language', () => {
    // The close button's accessible name is translated ("Fermer"): the tour
    // clicks it through a stable anchor, which the form must keep.
    expect(sources.some(source => source.includes('data-tour-id="new-discussion-close"'))).toBe(true);
    document.body.innerHTML = '<div class="disc-new-card"><button data-tour-id="new-discussion-close" aria-label="Fermer"></button></div>';
    const onClick = vi.fn();
    document.querySelector('button')!.addEventListener('click', onClick);

    TOUR_STEPS.find(step => step.id === 'disc-form')?.afterStep?.();

    expect(onClick).toHaveBeenCalledTimes(1);
    document.body.innerHTML = '';
  });

  it('teaches every Automation category in the same order as the sidebar', () => {
    const automationSteps = TOUR_STEPS
      .filter(step => step.id.startsWith('automation-'))
      .map(step => step.id);

    expect(automationSteps).toEqual([
      'automation-library',
      'automation-workflow',
      'automation-quick-api',
      'automation-quick-prompt',
      'automation-quick-exec',
      'automation-actions',
      'automation-ai',
    ]);
  });

  it('points the four Automation type steps at the Type choice of the Filter popover (KT-916, KT-1894)', async () => {
    const kinds = ['workflows', 'quickApis', 'quickPrompts', 'quickExecs'];
    const steps = ['automation-workflow', 'automation-quick-api', 'automation-quick-prompt', 'automation-quick-exec']
      .map(id => TOUR_STEPS.find(step => step.id === id));
    expect(steps.map(step => step?.selector)).toEqual(kinds.map(() => '[data-tour-id="automation-filter-type"]'));

    // The popover is open and its select reads "All": each step picks its type
    // as a person would, through the change event React listens to.
    const picked: string[] = [];
    document.body.innerHTML = `<select data-tour-id="automation-filter-type">${['', ...kinds]
      .map(kind => `<option value="${kind}"></option>`).join('')}</select>`;
    const select = document.querySelector<HTMLSelectElement>('[data-tour-id="automation-filter-type"]')!;
    select.addEventListener('change', () => picked.push(select.value));

    for (const step of steps) await step?.beforeStep?.();
    expect(picked).toEqual(kinds);
    // A step whose type is already chosen leaves the select alone.
    await steps[3]?.beforeStep?.();
    expect(picked).toEqual(kinds);
    document.body.innerHTML = '';
  });

  it('opens the closed Filter popover before picking a type (KT-1893, KT-1894)', async () => {
    // The select lives in the popover, closed at first: the step presses the
    // Filter button, then finds the select React drew after it.
    const picked: string[] = [];
    document.body.innerHTML = '<button data-tour-id="automation-filters" aria-expanded="false"></button>';
    const filters = document.querySelector<HTMLElement>('[data-tour-id="automation-filters"]')!;
    filters.addEventListener('click', () => {
      filters.setAttribute('aria-expanded', 'true');
      setTimeout(() => {
        document.body.insertAdjacentHTML('beforeend', '<select data-tour-id="automation-filter-type"><option value=""></option><option value="quickApis"></option></select>');
        const select = document.querySelector<HTMLSelectElement>('[data-tour-id="automation-filter-type"]')!;
        select.addEventListener('change', () => picked.push(select.value));
      }, 0);
    });

    await TOUR_STEPS.find(step => step.id === 'automation-quick-api')?.beforeStep?.();
    expect(filters).toHaveAttribute('aria-expanded', 'true');
    expect(picked).toEqual(['quickApis']);
    document.body.innerHTML = '';
  });
});
