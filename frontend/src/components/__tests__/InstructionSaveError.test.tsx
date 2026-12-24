import { afterEach, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { getUILocale, loadLocale, setUILocale, t } from '../../lib/i18n';
import { ApiRequestError } from '../../lib/apiRequestError';
import { config } from '../../lib/api';
import { DirectiveForm, ProfileForm } from '../AgentInstructionSheets';
import { SkillForm } from '../workflows/SkillForm';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

const previous = getUILocale();
afterEach(() => {
  cleanup();
  setUILocale(previous);
});

// KT-2377 — the item can disappear in a second window while the draft is open.
for (const family of ['directives', 'profiles', 'skills'] as const) {
  it.each(['fr', 'en', 'es', 'zh'] as const)(`${family} keeps the draft and explains save errors in %s`, async locale => {
    await loadLocale(locale);
    setUILocale(locale);
    vi.mocked(config.getUiLanguage).mockResolvedValueOnce(locale);
    const raw = 'Technical reason from the server';
    const onSave = vi.fn().mockRejectedValueOnce(new ApiRequestError(raw, 'instruction_missing', {
      success: false, error: raw, error_code: 'instruction_missing',
    })).mockResolvedValueOnce(undefined);
    const props = { onSave, onCancel: vi.fn() };
    const item = { id: 'custom-review', name: 'Review', icon: '📋', description: 'Review changes',
      content: 'Check the tests.', is_builtin: false, token_estimate: 4 };
    render(<I18nProvider>
      {family === 'directives' && <DirectiveForm {...props} editDirective={{ ...item, category: 'Output' }} />}
      {family === 'profiles' && <ProfileForm {...props} editProfile={{ ...item, category: 'Technical',
        avatar: '📝', role: 'Reviewer', persona_name: 'Julie', persona_prompt: item.content, color: '#b1a3ff' }} />}
      {family === 'skills' && <SkillForm {...props} projects={[]} editSkill={{ ...item, category: 'Domain' }} />}
    </I18nProvider>);
    const name = screen.getByDisplayValue(item.name);
    fireEvent.change(name, { target: { value: 'New draft' } });
    const save = screen.getByRole('button', { name: t(locale, 'skills.saveChanges') });
    fireEvent.click(save);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(t(locale, 'refusal.instructionMissing'));
    const details = alert.querySelector('details');
    expect(details).not.toHaveAttribute('open');
    expect(details).toHaveTextContent(raw);
    expect(name).toHaveValue('New draft');
    fireEvent.click(save);
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(2));
    expect(screen.queryByRole('alert')).toBeNull();
  });
}
