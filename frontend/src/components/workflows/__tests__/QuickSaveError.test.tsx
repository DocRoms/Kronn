import { afterEach, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../../lib/I18nContext';
import { getUILocale, loadLocale, setUILocale, t } from '../../../lib/i18n';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { config } from '../../../lib/api';
import { QuickPromptForm } from '../QuickPromptForm';
import { QuickExecForm } from '../QuickExecForm';

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});

const previous = getUILocale();
afterEach(() => {
  cleanup();
  setUILocale(previous);
});

// KT-2377 — the UI counts Unicode code points like Rust, even for an emoji.
// The server can still refuse a valid-length submission. Keep the draft for retry.
for (const family of ['qp', 'qe'] as const) {
  it.each(['fr', 'en', 'es', 'zh'] as const)(`${family} explains a refusal in %s and lets the user retry`, async locale => {
    await loadLocale(locale);
    setUILocale(locale);
    vi.mocked(config.getUiLanguage).mockResolvedValueOnce(locale);
    const code = family === 'qp' ? 'quick_connection_invalid' : 'quick_exec_command_invalid';
    const raw = 'Technical reason from the server';
    const onSave = vi.fn().mockRejectedValueOnce(new ApiRequestError(raw, code, {
      success: false, error: raw, error_code: code,
    })).mockRejectedValueOnce(new ApiRequestError(raw, 'quick_save_failed', {
      success: false, error: raw, error_code: 'quick_save_failed',
    })).mockResolvedValueOnce(undefined);
    const Form = family === 'qp' ? QuickPromptForm : QuickExecForm;
    const { container } = render(<I18nProvider><Form projects={[]} onSave={onSave} onCancel={vi.fn()} /></I18nProvider>);
    const name = family === 'qp' ? screen.getByPlaceholderText(t(locale, 'qp.namePlaceholder'))
      : screen.getByLabelText(t(locale, 'qe.name') + ' *');
    const valid = 'é漢😀a'.repeat(50);
    fireEvent.change(name, { target: { value: valid + 'b' } });
    if (family === 'qp') {
      fireEvent.change(container.querySelector('textarea')!, { target: { value: 'Review' } });
    } else {
      fireEvent.change(screen.getByLabelText(t(locale, 'qe.command') + ' *'), { target: { value: 'echo' } });
    }
    const save = screen.getByRole('button', { name: t(locale, family + '.save') });
    expect(save).toBeDisabled();
    expect(screen.getByRole('alert')).toHaveTextContent(t(locale, 'refusal.quickNameInvalid', 200));
    expect(name).toHaveValue(valid + 'b');
    fireEvent.change(name, { target: { value: valid } });
    expect(save).toBeEnabled();
    fireEvent.click(save);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(t(locale, family === 'qp' ? 'refusal.quickConnectionInvalid' : 'refusal.quickExecCommandInvalid'));
    const details = alert.querySelector('details');
    expect(details).not.toHaveAttribute('open');
    expect(details).toHaveTextContent(raw);
    expect(name).toHaveValue(valid);
    fireEvent.click(save);
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent(t(locale, 'refusal.quickSaveFailed')));
    expect(name).toHaveValue(valid);
    fireEvent.click(save);
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(3));
    expect(screen.queryByRole('alert')).toBeNull();
  });
}
