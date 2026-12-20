import { createHmac } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Page } from '@playwright/test';
import { test, expect } from '../fixtures/kronn-fixture';
// KT-1923 — the sub-page address of a section (`/config/security#settings-trust`).
import { settingsSectionPath } from '../../src/lib/routes';

// KT-1492, KT-2314 — Settings › Accès par défaut drives the real trust API: a
// raise opens the raise confirmation (what the level changes and its risks, what
// stays reachable, what the OS sandbox keeps closed, what no level approves) and
// needs a code from the authenticator enrolled in the same screen; choosing
// Standard lowers the level at once. Run against a backend with an isolated
// KRONN_DATA_DIR: this spec enrols an authenticator, changes the instance's trust
// level, and puts both back. A host whose OS cannot sandbox what a level
// approves (no bubblewrap) still allows a level: the dialog then names the
// missing vault protection, shows no closed list, and its confirmation
// acknowledges the gap.
// The first enrolment is authorised by the admin secret (the human-admin-secret
// file of the data directory): the spec reads it from KRONN_SANDBOX_DIR or
// KRONN_DATA_DIR and skips when neither is set.

const BASE32 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';

/** RFC 6238, SHA-1, 6 digits, 30 s: what any authenticator app shows. */
function totp(secret: string, stepOffset = 0): string {
  let bits = '';
  for (const char of secret.replace(/\s+/g, '').toUpperCase()) bits += BASE32.indexOf(char).toString(2).padStart(5, '0');
  const key = Buffer.from((bits.match(/.{8}/g) ?? []).map(byte => parseInt(byte, 2)));
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000) + stepOffset));
  const mac = createHmac('sha1', key).update(counter).digest();
  const offset = mac[19] & 0x0f;
  const value = ((mac[offset] & 0x7f) << 24) | (mac[offset + 1] << 16) | (mac[offset + 2] << 8) | mac[offset + 3];
  return String(value % 1_000_000).padStart(6, '0');
}

/** The bootstrap secret, read where the backend delivered it. */
function adminSecret(): string | null {
  const dir = process.env.KRONN_SANDBOX_DIR ?? process.env.KRONN_DATA_DIR;
  if (!dir) return null;
  try {
    return readFileSync(join(dir, 'human-admin-secret'), 'utf8').trim();
  } catch {
    return null;
  }
}

// No retry: a second attempt starts from what the first left, and an enrolled
// authenticator makes it skip, so a failure could read as skipped.
test.describe.configure({ mode: 'serial', retries: 0 });

test.describe('trust levels (KT-1492)', () => {
  let recovery: string[] = [];
  let used = 0;
  /** Every proof is a recovery code: a code is accepted once, and the authenticator's own
   *  next code is 30 s away. */
  const nextProof = () => recovery[used++];
  /** The Kronn vault is not protected on this host (no sandbox, or the setting is off). */
  let unprotected = false;

  test.beforeAll(async ({ request }) => {
    const overview = await request.get('/api/trust');
    const data = (await overview.json()).data;
    unprotected = !data.sandbox.protected;
    test.skip(data.proof.enrolled, 'an authenticator is already enrolled on this instance');
    test.skip(adminSecret() === null, 'the admin secret is not readable: set KRONN_SANDBOX_DIR or KRONN_DATA_DIR');
  });

  test.afterAll(async ({ request }) => {
    await request.put('/api/trust/instance', { data: { level: 'standard', acknowledged_risks: false } });
    if (recovery[used]) {
      await request.post('/api/trust/proof/disable', { data: { proof: recovery[used] } });
    }
  });

  test('enrols an authenticator: QR, manual key, first code, recovery codes shown once', async ({ page }) => {
    await page.goto(settingsSectionPath('settings-authenticator'));
    const section = page.getByTestId('trust-proof-section');
    await expect(section.getByTestId('trust-proof-status')).toBeVisible();

    await section.getByTestId('trust-proof-admin-secret').fill(adminSecret() ?? '');
    await section.getByTestId('trust-proof-begin').click();
    await expect(section.getByTestId('trust-proof-qr')).toBeVisible();
    const secret = (await section.getByTestId('trust-proof-secret').innerText()).trim();
    expect(secret.replace(/\s+/g, '')).toMatch(/^[A-Z2-7]{32}$/);
    // The first code is typed next: its field has the focus.
    await expect(section.getByTestId('trust-proof-code')).toBeFocused();

    await section.getByTestId('trust-proof-code').fill(totp(secret));
    await section.getByTestId('trust-proof-confirm').click();

    const codes = section.getByTestId('trust-proof-recovery').locator('li');
    await expect(codes).toHaveCount(10);
    recovery = await codes.allInnerTexts();
    await section.getByTestId('trust-proof-saved').click();
    await expect(section.getByTestId('trust-proof-recovery')).toBeHidden();
  });

  /** Chooses a level in the instance's access control (Settings › Accès par défaut). */
  const choose = (page: Page, level: 'standard' | 'trusted' | 'full') => page.getByTestId('settings-trust')
    .getByTestId('access-control-instance').getByTestId('access-level-select').selectOption(level);
  const levelNow = async (page: Page) => (await (await page.request.get('/api/trust/instance')).json()).data.effective.level;
  /** The answer to the confirmed write, so a refusal is read once it came. */
  const confirmedWrite = (page: Page) => page.waitForResponse(response =>
    response.url().endsWith('/api/trust/instance') && response.request().method() === 'PUT'
    && (response.request().postDataJSON() as { acknowledged_risks?: boolean } | null)?.acknowledged_risks === true);
  const CANCEL = /^(Annuler|Cancel)$/;

  test('Trusted needs the raise confirmation and a code, and Standard lowers it at once', async ({ page }) => {
    await page.goto(settingsSectionPath('settings-trust'));
    await expect(page.getByTestId('settings-trust').getByTestId('access-control-instance')).toBeVisible();

    await choose(page, 'trusted');
    const dialog = page.getByRole('alertdialog');
    await expect(dialog.getByTestId('access-raise')).toHaveAttribute('data-level', 'trusted');
    // The code is what the owner types next: its field has the focus.
    await expect(dialog.getByTestId('access-proof-input')).toBeFocused();
    // The concrete effects, each with its risk, not a generic warning.
    const effects = dialog.getByTestId('access-raise-effects');
    await expect(effects.locator('[data-approval="quick_exec_line"] .access-raise-risk')).toBeVisible();
    await expect(effects.locator('[data-approval="validations_docker"]')).toBeVisible();
    await expect(effects.locator('[data-approval="validations_unconfined"]')).toHaveCount(0);
    // What stays reachable, what the OS sandbox closes (Kronn's data and the
    // container runtimes), what no level approves; without a sandbox nothing is
    // closed and the warning says what opens.
    await expect(dialog.getByTestId('access-raise-reachable').locator('li')).toHaveCount(5);
    if (unprotected) {
      await expect(dialog.getByTestId('access-raise-vault-gap')).toBeVisible();
      await expect(dialog.getByTestId('access-raise-closed')).toHaveCount(0);
      await expect(dialog.getByTestId('access-raise-never').locator('li')).toHaveCount(2);
    } else {
      await expect(dialog.getByTestId('access-raise-closed').locator('li')).toHaveCount(2);
      await expect(dialog.getByTestId('access-raise-never').locator('li')).toHaveCount(4);
    }
    // Each list is folded under its title and opens on it.
    const never = dialog.getByTestId('access-raise-never');
    await expect(never.locator('li').first()).toBeHidden();
    await never.locator('summary').click();
    await expect(never.locator('li').first()).toBeVisible();

    // Nothing is saved without the code.
    const confirm = dialog.getByRole('button', { name: /^(Activer Confiance|Enable Trusted)$/ });
    await confirm.click();
    await expect(dialog).toBeVisible();
    expect(await levelNow(page)).toBe('standard');
    await expect(dialog.getByTestId('access-proof-input')).toBeFocused();

    await dialog.getByTestId('access-proof-input').fill(nextProof());
    await confirm.click();
    await expect(dialog).toBeHidden();
    expect(await levelNow(page)).toBe('trusted');

    // Lowering asks nothing.
    await choose(page, 'standard');
    await expect.poll(() => levelNow(page)).toBe('standard');
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
  });

  test('a wrong code keeps the dialog open and the level unchanged', async ({ page }) => {
    await page.goto(settingsSectionPath('settings-trust'));
    await choose(page, 'full');
    const dialog = page.getByRole('alertdialog');
    await dialog.getByTestId('access-proof-input').fill('000000');
    const answer = confirmedWrite(page);
    await dialog.getByRole('button', { name: /^(Activer Accès complet|Enable Full access)$/ }).click();
    expect((await answer).ok()).toBe(false);
    await expect(dialog).toBeVisible();
    expect(await levelNow(page)).toBe('standard');
    await dialog.getByRole('button', { name: CANCEL }).click();
    await expect(dialog).toBeHidden();
  });

  test('Full access lists what Trusted does and more, and flags the effect with no gate yet', async ({ page }) => {
    await page.goto(settingsSectionPath('settings-trust'));
    await choose(page, 'full');
    const dialog = page.getByRole('alertdialog');
    const effects = dialog.getByTestId('access-raise-effects');
    for (const approval of ['quick_exec_line', 'validations_docker', 'validations_unconfined', 'code_write_other_project']) {
      await expect(effects.locator(`[data-approval="${approval}"]`)).toBeVisible();
    }
    // host_access has no gate yet (`enforced: false`): the dialog says so.
    const host = effects.locator('[data-approval="host_access"]');
    await expect(host).toHaveAttribute('data-enforced', 'false');
    await expect(host.locator('.ui-status-badge')).toBeVisible();
    await dialog.getByRole('button', { name: CANCEL }).click();
    await expect(dialog).toBeHidden();
    expect(await levelNow(page)).toBe('standard');
  });

  test('the server refuses a level above Standard without the confirmation or without a proof', async ({ request }) => {
    const noPanel = await request.put('/api/trust/instance', {
      data: { level: 'full', acknowledged_risks: false, proof: nextProof() },
    });
    expect(noPanel.status()).toBe(400);
    // A request from this very machine, with the panel's confirmation but no code,
    // is what a command an agent approved could send: it changes nothing. It also
    // acknowledges a missing vault sandbox (a CI container has none), so it reaches
    // the proof gate on every host instead of stopping at that acknowledgement.
    for (const proof of [undefined, '000000']) {
      const noProof = await request.put('/api/trust/instance', {
        data: { level: 'full', acknowledged_risks: true, acknowledged_vault_unprotected: true, proof },
      });
      expect(noProof.status()).toBe(403);
    }
    const level = await request.get('/api/trust/instance');
    expect((await level.json()).data.effective.level).toBe('standard');
  });

  test('the code is the proof whatever the channel: the X-Kronn-Confirm header works once', async ({ request }) => {
    const code = nextProof();
    const raised = await request.put('/api/trust/instance', {
      headers: { 'X-Kronn-Confirm': code },
      data: { level: 'trusted', acknowledged_risks: true, acknowledged_vault_unprotected: true },
    });
    expect(raised.status()).toBe(200);
    // Spent: the same code is a replay.
    const replay = await request.put('/api/trust/instance', {
      headers: { 'X-Kronn-Confirm': code },
      data: { level: 'full', acknowledged_risks: true, acknowledged_vault_unprotected: true },
    });
    expect(replay.status()).toBe(403);
    // The journal names the channel.
    const audit = (await (await request.get('/api/trust/audit')).json()).data as { event: string; detail: string }[];
    expect(audit.some(line => line.event === 'proof' && line.detail.includes('http channel'))).toBe(true);
    await request.put('/api/trust/instance', { data: { level: 'standard', acknowledged_risks: false } });
  });
});
