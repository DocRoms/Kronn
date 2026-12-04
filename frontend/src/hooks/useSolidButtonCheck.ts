import { useEffect } from 'react';
import { solidButtonsByScope } from '../lib/solidButtons';

const label = (el: HTMLElement) => el.getAttribute('aria-label') || el.textContent?.trim() || el.outerHTML.slice(0, 80);

/** KT-1899 — dev only: warns when a screen (or a scope of it) shows more than
 *  one solid button. It re-counts once the DOM settles, and warns once per change. */
export function useSolidButtonCheck(enabled: boolean = import.meta.env.DEV) {
  useEffect(() => {
    if (!enabled || typeof MutationObserver === 'undefined') return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let lastWarned = '';
    const check = () => {
      const crowded = solidButtonsByScope().filter(group => group.length > 1).map(group => group.map(label));
      const key = JSON.stringify(crowded);
      if (crowded.length > 0 && key !== lastWarned) {
        for (const names of crowded) {
          console.warn(`[KT-1899] ${names.length} solid buttons on this screen, one expected:`, names);
        }
      }
      lastWarned = crowded.length > 0 ? key : '';
    };
    const schedule = () => {
      clearTimeout(timer);
      timer = setTimeout(check, 300);
    };
    const observer = new MutationObserver(schedule);
    observer.observe(document.body, {
      subtree: true, childList: true, attributes: true,
      attributeFilter: ['data-variant', 'hidden', 'inert', 'aria-hidden', 'aria-modal', 'open', 'class', 'style'],
    });
    schedule();
    return () => { observer.disconnect(); clearTimeout(timer); };
  }, [enabled]);
}
