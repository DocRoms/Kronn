import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { I18nProvider, useT } from '../I18nContext';
import { __setLocaleLoadersForTests, loadLocale, type TranslationDict } from '../i18n';

// Test component that displays locale and a translation
function TestConsumer() {
  const { locale, setLocale, t } = useT();
  return (
    <div>
      <span data-testid="locale">{locale}</span>
      <span data-testid="translation">{t('nav.projects')}</span>
      <button data-testid="switch-en" onClick={() => setLocale('en')}>EN</button>
      <button data-testid="switch-es" onClick={() => setLocale('es')}>ES</button>
    </div>
  );
}

describe('I18nContext', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('provides default French locale', () => {
    render(
      <I18nProvider>
        <TestConsumer />
      </I18nProvider>
    );

    expect(screen.getByTestId('locale')).toHaveTextContent('fr');
    expect(screen.getByTestId('translation')).toHaveTextContent('Projets');
  });

  it('switches locale and updates translations', async () => {
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <TestConsumer />
      </I18nProvider>
    );

    await user.click(screen.getByTestId('switch-en'));

    expect(screen.getByTestId('locale')).toHaveTextContent('en');
    expect(screen.getByTestId('translation')).toHaveTextContent('Projects');
  });

  it('persists locale to localStorage', async () => {
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <TestConsumer />
      </I18nProvider>
    );

    await user.click(screen.getByTestId('switch-es'));

    expect(localStorage.getItem('kronn:ui-locale')).toBe('es');
    expect(screen.getByTestId('translation')).toHaveTextContent('Proyectos');
  });

  it('restores locale from localStorage', () => {
    localStorage.setItem('kronn:ui-locale', 'en');

    render(
      <I18nProvider>
        <TestConsumer />
      </I18nProvider>
    );

    expect(screen.getByTestId('locale')).toHaveTextContent('en');
    expect(screen.getByTestId('translation')).toHaveTextContent('Projects');
  });

  it('keeps the last requested locale when lazy chunks resolve out of order', async () => {
    let resolveEn!: (module: { default: TranslationDict }) => void;
    let resolveEs!: (module: { default: TranslationDict }) => void;
    const restore = __setLocaleLoadersForTests({
      fr: async () => ({ default: { 'nav.projects': 'Projets' } }),
      en: () => new Promise(done => { resolveEn = done; }),
      es: () => new Promise(done => { resolveEs = done; }),
      zh: async () => ({ default: { 'nav.projects': '项目' } }),
    });
    try {
      const user = userEvent.setup();
      render(
        <I18nProvider>
          <TestConsumer />
        </I18nProvider>
      );

      await user.click(screen.getByTestId('switch-en'));
      await user.click(screen.getByTestId('switch-es'));
      await act(async () => resolveEs({ default: { 'nav.projects': 'Proyectos' } }));
      await waitFor(() => expect(screen.getByTestId('locale')).toHaveTextContent('es'));

      await act(async () => resolveEn({ default: { 'nav.projects': 'Projects' } }));
      expect(screen.getByTestId('locale')).toHaveTextContent('es');
      expect(localStorage.getItem('kronn:ui-locale')).toBe('es');
    } finally {
      restore();
      await Promise.all([loadLocale('fr'), loadLocale('en'), loadLocale('es'), loadLocale('zh')]);
    }
  });
});

describe('I18nContext — desktop tray language (KT-2241)', () => {
  beforeEach(() => { localStorage.clear(); });
  afterEach(() => { delete window.__TAURI__; });

  it('tells the Tauri side the language at start-up and on every change', async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    window.__TAURI__ = { core: { invoke } };
    const user = userEvent.setup();
    render(<I18nProvider><TestConsumer /></I18nProvider>);

    expect(invoke).toHaveBeenCalledWith('set_tray_language', { language: 'fr' });
    await user.click(screen.getByTestId('switch-en'));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('set_tray_language', { language: 'en' }));
  });
});
