import { test, expect } from '../fixtures/kronn-fixture';

test('a dense project keeps each warning readable at standard and narrow sidebar widths', async ({ page }) => {
  const project = {
    id: 'dense', name: 'Documentation service with a very long repository name',
    path: '/tmp/workspaces/projects/services/documentation-service', path_exists: true,
    audit_status: 'Validated', tech_debt_count: 83, ai_config: { detected: false, configs: [] },
    default_skill_ids: [], created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
  };
  const drift = {
    stale_sections: Array.from({ length: 12 }, (_, i) => ({ section: String(i) })),
    placeholder_docs: Array.from({ length: 7 }, (_, i) => ({ path: 'docs/' + i + '.md', step: null })),
  };
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.routeWebSocket(/\/api\/ws/, () => {});
  const boot = new Set(['/api/setup/status', '/api/config/ui-language', '/api/version/check', '/api/ui-preferences', '/api/health']);
  await page.route('**/api/**', route => {
    const path = new URL(route.request().url()).pathname;
    if (boot.has(path)) return route.fallback();
    const data = path === '/api/projects' ? [project] : path === '/api/projects/dense/drift' ? drift : null;
    return route.fulfill({ json: { success: data !== null, data, error: data ? null : 'stubbed' } });
  });

  await page.goto('/projects');
  const sidebar = page.locator('.collection-shell-sidebar');
  const row = sidebar.locator('[data-row-id="dense"]').first();
  const labels = row.locator('.collection-row-alerts .ui-status-badge');
  await expect(labels).toHaveText(['83 dettes', '12 docs obsolètes', '7 docs à compléter']);
  await expect(row.getByTitle(project.path)).toBeVisible();

  for (const width of [360, 265]) {
    await sidebar.evaluate((el, w) => {
      for (const prop of ['min-width', 'max-width', 'width', 'flex-basis']) {
        el.style.setProperty(prop, w + 'px', 'important');
      }
    }, width);
    await expect.poll(() => row.evaluate(el => {
      const rowBox = el.getBoundingClientRect();
      const title = el.querySelector('.collection-row-title-text')?.getBoundingClientRect();
      const badges = [...el.querySelectorAll('.ui-status-badge')];
      return (title?.width ?? 0) >= 60 && badges.length === 4 && badges.every(badge => {
        const rect = badge.getBoundingClientRect();
        return rect.left >= rowBox.left && rect.right <= rowBox.right && rect.bottom <= rowBox.bottom
          && badge.scrollWidth <= badge.clientWidth + 1 && badge.scrollHeight <= badge.clientHeight + 1;
      });
    })).toBe(true);
  }
});
