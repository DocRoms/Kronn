import type { Page, Locator } from '@playwright/test';

/**
 * Config / Settings page. KT-1924: skills, profiles and directives are no
 * longer edited here but in Automation › « Consignes des agents »
 * (`WorkflowsPage.openInstruction`); Settings only links there.
 */
export class SettingsPage {
  constructor(private readonly page: Page) {}

  modelPreset(agentType: string, tier: string): Locator {
    return this.page.locator(`[data-model-tier-agent="${agentType}"][data-model-tier="${tier}"]`);
  }

  effortPreset(agentType: string, tier: string): Locator {
    return this.page.locator(`[data-model-tier-effort-agent="${agentType}"][data-model-tier-effort="${tier}"]`);
  }

  /** Agent settings live in a folded card; opening it never changes access. */
  async openAgentConfiguration(agentType: string): Promise<Locator> {
    const toggle = this.page.getByTestId(`agent-configure-${agentType}`);
    const menu = this.page.getByTestId(`agent-menu-${agentType}`);
    await toggle.or(menu).first().waitFor({ state: 'visible' });
    // KT-1925 (owner) — Configure is the header's action of an installed agent;
    // on one runnable through npx only, Install is, and Configure is in « … ».
    if (!(await toggle.isVisible())) await menu.click();
    await toggle.waitFor({ state: 'visible' });
    if ((await toggle.getAttribute('aria-expanded')) !== 'true') {
      await toggle.click();
    }
    const body = this.page.locator(`[id="agent-config-${agentType}"]`);
    await body.waitFor({ state: 'visible' });
    return body;
  }
}
