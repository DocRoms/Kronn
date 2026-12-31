import { FileText, Folder, Images, ListTodo, MessageSquare, Puzzle, Settings, Workflow, type LucideIcon } from 'lucide-react';
import { useSyncExternalStore } from 'react';
import type { DashboardPage } from './routes';
import { safeGetItem, safeSetItem } from './safeStorage';

export interface MenuPage { id: DashboardPage; icon: LucideIcon; label: string }

/** The buttons of the menu, in order. Settings, the last one, is always shown. */
export const MENU_PAGES: readonly MenuPage[] = [
  { id: 'projects', icon: Folder, label: 'nav.projects' },
  { id: 'discussions', icon: MessageSquare, label: 'nav.discussions' },
  { id: 'planning', icon: ListTodo, label: 'nav.planning' },
  { id: 'workflows', icon: Workflow, label: 'nav.workflows' },
  { id: 'pages', icon: FileText, label: 'nav.pages' },
  { id: 'library', icon: Images, label: 'nav.library' },
  { id: 'mcps', icon: Puzzle, label: 'nav.mcps' },
  { id: 'settings', icon: Settings, label: 'nav.config' },
];

/** Synced with the server preferences (`lib/uiPreferences.ts`). */
export const MENU_HIDDEN_KEY = 'kronn:menuHidden';
/** What a new installation starts without. */
const HIDDEN_AT_FIRST: readonly DashboardPage[] = ['planning', 'library'];

const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  // Another tab changed it.
  window.addEventListener('storage', listener);
  return () => {
    listeners.delete(listener);
    window.removeEventListener('storage', listener);
  };
}

function parse(raw: string | null): DashboardPage[] {
  try {
    const saved: unknown = JSON.parse(raw ?? '[]');
    if (!Array.isArray(saved)) return [];
    return MENU_PAGES.map(page => page.id).filter(id => id !== 'settings' && saved.includes(id));
  } catch {
    return [];
  }
}

function save(hidden: readonly DashboardPage[]): void {
  safeSetItem(MENU_HIDDEN_KEY, JSON.stringify(hidden));
  for (const listener of listeners) listener();
}

/** KT-2767 — the pages left out of the menu. Their address keeps working. */
export function useHiddenPages(): readonly DashboardPage[] {
  return parse(useSyncExternalStore(subscribe, () => safeGetItem(MENU_HIDDEN_KEY)));
}

export function showInMenu(page: DashboardPage, shown: boolean): void {
  const others = parse(safeGetItem(MENU_HIDDEN_KEY)).filter(id => id !== page);
  save(shown || page === 'settings' ? others : [...others, page]);
}

/** Called when the first installation ends: a choice already made stays. */
export function startWithShortMenu(): void {
  if (safeGetItem(MENU_HIDDEN_KEY) === null) save(HIDDEN_AT_FIRST);
}
