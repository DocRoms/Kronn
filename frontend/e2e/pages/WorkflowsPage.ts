import type { Page, Locator } from '@playwright/test';

/** The automation types of the list's Type filter, as the options of its
 *  select spell them (`AUTOMATION_KIND_FILTERS` in the app). `all` stands for
 *  the empty "All" option, the select's resting value. */
export type AutomationKind = 'workflows' | 'quickPrompts' | 'quickApis' | 'quickExecs' | 'skills' | 'profiles' | 'directives';
export type AutomationKindFilter = AutomationKind | 'all';

/**
 * Automation page (= "Workflows" page in the codebase). The resource types are
 * picked in the Type select of the list's Filter popover (KT-1894; opened by
 * the Filter button, "All" until one is chosen) and creation goes through the
 * shared "Create or import" dialog opened by the green + button.
 */
export class WorkflowsPage {
  constructor(private readonly page: Page) {}

  // ─── Filter popover ─────────────────────────────────────────────────
  /** Filter button beside the list's search. `data-active` is `true` while
   *  a filter is set. */
  get filterButton(): Locator {
    return this.page.locator('[data-tour-id="automation-filters"]');
  }
  /** Type select of the Filter popover. Its value is the chosen type, or ''
   *  for "All". */
  get kindSelect(): Locator {
    return this.page.locator('select[data-tour-id="automation-filter-type"]');
  }

  // ─── Unified creation dialog ──────────────────────────────────
  /** Green + button in the collection sidebar header. */
  get creationMenuButton(): Locator {
    return this.page.locator('[data-tour-id="automation-actions"]');
  }

  /** Accessible chooser opened by the sidebar + button. */
  get creationDialog(): Locator {
    return this.page.getByRole('dialog', {
      name: /Créer ou importer|Create or import|Crear o importar|创建或导入/i,
    });
  }

  // ─── Creation choices ──────────────────────────────────────
  /** "Nouveau workflow" / "New workflow" choice in the creation dialog. */
  get newWorkflowButton(): Locator {
    return this.creationDialog.getByRole('button', {
      name: /Nouveau workflow|New workflow|Nuevo workflow/i,
    });
  }
  /** "Nouveau Quick Prompt" / "New Quick Prompt" choice in the creation dialog. */
  get newPromptButton(): Locator {
    return this.creationDialog.getByRole('button', {
      name: /Nouveau Quick Prompt|New Quick Prompt|Nuevo Quick Prompt/i,
    });
  }
  /** "Nouvelle action rapide API" choice; without an API plugin it leads to the plugin set-up. */
  get newQuickApiButton(): Locator {
    return this.creationDialog.getByRole('button', {
      name: /Nouvelle action rapide API|New API quick action|Nueva acción rápida API/i,
    });
  }
  /** Import choice, always present in the creation dialog. */
  get importButton(): Locator {
    return this.creationDialog.getByRole('button', {
      name: /Importer|Import|Importar/i,
    });
  }

  // ─── « Consignes des agents » (KT-1924) ────────────────────────────
  /** The three tabs (Skills, Profiles, Directives) over the detail pane. */
  get instructionTabs(): Locator {
    return this.page.getByTestId('instruction-tabs');
  }

  /** Open a skill, a profile or a directive from the list, by its name. A
   *  skill no project uses waits behind « Voir les skills disponibles ». */
  async openInstruction(kind: 'skills' | 'profiles' | 'directives', name: string | RegExp) {
    await this.page.goto(`/workflows/${kind}`);
    const label = typeof name === 'string' ? new RegExp(`^(Ouvrir|Open) ${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`) : name;
    const row = this.page.getByRole('button', { name: label }).first();
    const fold = this.page.getByRole('button', { name: /^(Voir les skills disponibles|Show available skills)/ }).first();
    await row.or(fold).first().waitFor({ state: 'visible' });
    if (!(await row.isVisible()) && (await fold.isVisible())) {
      if ((await fold.getAttribute('aria-expanded')) !== 'true') await fold.click();
    }
    await row.click();
  }

  // ─── Actions ────────────────────────────────────────────────────────
  /** Open the Filter popover (no-op when it already is). */
  async openFilters() {
    await this.filterButton.waitFor({ state: 'visible' });
    if (await this.filterButton.getAttribute('aria-expanded') !== 'true') await this.filterButton.click();
    await this.kindSelect.waitFor({ state: 'visible' });
  }

  /** Choose a type: the sidebar then lists that type only. The popover is
   *  closed again (Escape), so it does not cover the rows. */
  async selectKind(kind: AutomationKindFilter) {
    await this.openFilters();
    await this.kindSelect.selectOption(kind === 'all' ? '' : kind);
    await this.page.keyboard.press('Escape');
    await this.kindSelect.waitFor({ state: 'hidden' });
  }

  /** Open the shared automation creation chooser. */
  async openCreationDialog() {
    await this.creationMenuButton.click();
    await this.creationDialog.waitFor({ state: 'visible' });
  }

  /** Open the workflow creation wizard. */
  async openNewWorkflowWizard() {
    await this.openCreationDialog();
    await this.newWorkflowButton.click();
  }

  /** Open the Quick Prompt creation form. */
  async openNewQuickPromptForm() {
    await this.openCreationDialog();
    await this.newPromptButton.click();
  }
}
