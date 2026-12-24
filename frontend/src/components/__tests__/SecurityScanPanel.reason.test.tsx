// KT-2333 — a reason Kronn sends as a stable code reads in the UI language.
import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { SecurityScanPanel } from '../security/SecurityScanPanel';

afterEach(cleanup);

describe('SecurityScanPanel — what was not scanned', () => {
  it('translates the tools-not-read code and keeps any other reason as sent', () => {
    render(
      <I18nProvider>
        <SecurityScanPanel
          report={{ state: 'unscanned', findings: [], complete: false, incomplete_reasons: ['tools_not_read', 'a reason from elsewhere'] }}
          scope="MCP"
        />
      </I18nProvider>,
    );
    const reasons = screen.getByTestId('scan-incomplete');
    expect(reasons).toHaveTextContent('La liste des outils (tools/list) n’a pas encore été lue : testez la connexion pour que Kronn la lise et l’épingle.');
    expect(reasons).not.toHaveTextContent('tools_not_read');
    expect(reasons).toHaveTextContent('a reason from elsewhere');
  });
});

// KT-2340 — every reason Kronn writes carries a code: the panel words it, and the
// place it names (the subject's own text) stays outside the sentence.
describe('SecurityScanPanel — coded reasons', () => {
  it('words each code in the interface language and shows the place as written', () => {
    render(
      <I18nProvider>
        <SecurityScanPanel
          report={{
            state: 'unscanned', findings: [], complete: false,
            incomplete_reasons: ['big {0}.txt: larger than 1048576 bytes, only the beginning was scanned', 'tools/list was not read completely: no answer in time'],
            incomplete_codes: [
              { code: 'input_truncated', params: { location: 'big {0}.txt', max: '1048576' } },
              { code: 'tools_list_incomplete', params: { detail: 'no answer in time' } },
            ],
          }}
          scope="MCP"
        />
      </I18nProvider>,
    );
    const [truncated, listing] = screen.getAllByTestId('scan-incomplete-reason');
    // N2 — a size reads in the locale's units, not as a raw byte count.
    expect(truncated).toHaveTextContent('big {0}.txt — Plus de 1 Mo : seul le début a été analysé.');
    expect(truncated.querySelector('code')).toHaveTextContent('big {0}.txt');
    expect(listing).toHaveTextContent('La liste des outils (tools/list) n’a pas été lue en entier. Testez de nouveau la connexion.');
    const detail = within(listing).getByText('no answer in time');
    expect(detail).not.toBeVisible();
    fireEvent.click(within(listing).getByText('Détails techniques'));
    expect(detail).toBeVisible();
    expect(screen.getByTestId('scan-incomplete')).not.toHaveTextContent('only the beginning was scanned');
  });

  it('groups a count in the locale', () => {
    render(
      <I18nProvider>
        <SecurityScanPanel
          report={{
            state: 'unscanned', findings: [], complete: false, incomplete_reasons: ['too many addresses'],
            incomplete_codes: [{ code: 'too_many_addresses', params: { max: '2000' } }],
          }}
          scope="MCP"
        />
      </I18nProvider>,
    );
    expect(screen.getByTestId('scan-incomplete-reason').textContent).toMatch(/^Plus de 2\s000 adresses/);
  });

  it('keeps the English reasons of a report stored before the codes', () => {
    render(
      <I18nProvider>
        <SecurityScanPanel
          report={{ state: 'unscanned', findings: [], complete: false, incomplete_reasons: ['an older reason'] }}
          scope="MCP"
        />
      </I18nProvider>,
    );
    expect(screen.getByTestId('scan-incomplete')).toHaveTextContent('an older reason');
  });
});

describe('scan reason sentences', () => {
  it('exist in the four locales for every code', async () => {
    const { SCAN_REASON_KEY } = await import('../security/scanReasons');
    const { dictionaries } = await import('../../lib/i18n/testing');
    for (const locale of ['fr', 'en', 'es', 'zh'] as const) {
      for (const key of Object.values(SCAN_REASON_KEY)) {
        expect(dictionaries[locale][key], `${locale} ${key}`).toBeTruthy();
      }
    }
  });
});
