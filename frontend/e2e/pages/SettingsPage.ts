import type { Page, Locator } from '@playwright/test';

/**
 * Config / Settings page (`Config` tab). Skills + Directives are inside
 * collapsible accordions (`#settings-skills` / `#settings-directives`).
 * Tests must `openSkillsAccordion()` / `openDirectivesAccordion()` before
 * interacting with cards.
 *
 * Both skills and directives use the same CSS class `.set-item-card`.
 * To disambiguate we scope locators inside the accordion's `id` parent.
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

  // ─── Accordion toggles ──────────────────────────────────────────────
  get skillsAccordionHeader(): Locator {
    return this.page.locator('#settings-skills .set-accordion-header');
  }
  get directivesAccordionHeader(): Locator {
    return this.page.locator('#settings-directives .set-accordion-header');
  }

  /** Click to expand the Skills accordion if collapsed. Idempotent.
   *  Scrolls into view first because the accordion sits low on the page
   *  (Settings has many sections above it). */
  async openSkillsAccordion() {
    const header = this.skillsAccordionHeader;
    await header.scrollIntoViewIfNeeded();
    if ((await header.getAttribute('aria-expanded')) !== 'true') {
      await header.click();
    }
    // Wait for the body to actually render (the accordion is conditional —
    // not just a CSS toggle).
    await this.page.locator('#settings-skills .set-item-card').first().waitFor({ state: 'visible' });
  }

  async openDirectivesAccordion() {
    const header = this.directivesAccordionHeader;
    await header.scrollIntoViewIfNeeded();
    if ((await header.getAttribute('aria-expanded')) !== 'true') {
      await header.click();
    }
    await this.page.locator('#settings-directives .set-item-card').first().waitFor({ state: 'visible' });
  }

  // ─── Card locators (scoped to their accordion) ─────────────────────
  /** Skill card by its exact name. Match goes through the card's heading
   *  title (`.set-capability-card-title`) which holds the skill icon + name.
   *  Without this
   *  exact-match strategy a substring like "test-driven-development" also
   *  matches `testing` and `systematic-debugging` cards. */
  skillCard(name: string): Locator {
    return this.page
      .locator('#settings-skills .set-item-card')
      .filter({
        has: this.page.locator('.set-capability-card-title').getByText(name, { exact: true }),
      });
  }

  /** Directive card — same exact-match logic. The directive heading
   *  contains "{icon} {name}" so we match the trailing name; an exact
   *  match wouldn't include the leading icon glyph. */
  directiveCard(nameRe: RegExp | string): Locator {
    return this.page
      .locator('#settings-directives .set-item-card')
      .filter({ hasText: nameRe });
  }

  // ─── Card-level locators (used by specs) ────────────────────────────
  /** "🔗 External" badge on a skill card. Only present when skill.external === true. */
  externalBadge(card: Locator): Locator {
    return card.getByText(/🔗 External/);
  }

  /** "Source" link (anchor) — clickable, opens upstream URL in a new tab. */
  sourceLink(card: Locator): Locator {
    return card.getByRole('link', { name: /Source/i });
  }

  /** "See more" / "See less" toggle button on the card body. By role and
   *  name (KT-1925: it is a ghost Button now, no own class), and the name
   *  matches both labels so the locator survives the flip. */
  seeMoreButton(card: Locator): Locator {
    return card.getByRole('button', { name: /^(Voir plus|Voir moins|See more|See less)$/i });
  }

  /** Italic attribution text rendered by AttributedDescription helper. Matches
   *  the canonical "Adapted from <url> (<license>)." suffix. */
  attributionLine(card: Locator): Locator {
    return card.locator('div').filter({ hasText: /Adapted from .+ \(.+\)\./ }).first();
  }
}
