/**
 * 0.8.7 — P1-6 of the QA roadmap.
 *
 * IdentitySection ships pseudo / avatar email / bio / global-context to
 * the persisted server config. Pre-test it had ZERO coverage, so a
 * regression in the save-on-change behaviour (e.g. dropped `pseudo`
 * field in the payload) would silently lose the user's identity at
 * every page-load. Pins :
 *  - mount loads the existing config + global context + mode
 *  - typing in pseudo / email / bio fires `configApi.setServerConfig`
 *    with the right partial payload
 *  - gravatar preview appears once the email looks like an email, loaded
 *    through the backend, and the initials stay when it cannot load (KT-2448)
 *  - global-context save is deferred to `onBlur` and only fires when
 *    the field is dirty
 *  - global-context mode change persists immediately via `saveGlobalContextMode`
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, act, cleanup, waitFor } from '@testing-library/react';

const { config, contacts, setAuthToken } = vi.hoisted(() => ({
  config: {
    getServerConfig: vi.fn(),
    setServerConfig: vi.fn(),
    getGlobalContext: vi.fn(),
    saveGlobalContext: vi.fn(),
    getGlobalContextMode: vi.fn(),
    saveGlobalContextMode: vi.fn(),
    getNetworkExposure: vi.fn(),
    setNetworkExposure: vi.fn(),
    getDesktopPort: vi.fn(),
  },
  contacts: {
    networkInfo: vi.fn(),
    inviteCode: vi.fn(),
    pairingCode: vi.fn(),
    gravatar: vi.fn(),
  },
  setAuthToken: vi.fn(),
}));

vi.mock('../../../lib/api', () => ({ config, contacts, setAuthToken }));

const { flushUiPreferences } = vi.hoisted(() => ({ flushUiPreferences: vi.fn() }));
vi.mock('../../../lib/uiPreferences', () => ({ flushUiPreferences }));

import { IdentitySection } from '../IdentitySection';
import { StrongConfirmDeclined } from '../../../lib/strongConfirm';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { gravatarHash } from '../../../lib/gravatar';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join('|')})` : key;

beforeEach(() => {
  // A test that shows the declared proxy asks for the code on mount.
  contacts.inviteCode.mockReset().mockResolvedValue('kronn:me@192.168.1.10:3140');
  // Reasonable defaults — tests override per-case.
  config.getServerConfig.mockResolvedValue({
    domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
    pseudo: '', avatar_email: '', bio: '',
  });
  config.setServerConfig.mockResolvedValue(undefined);
  config.getGlobalContext.mockResolvedValue('');
  config.saveGlobalContext.mockResolvedValue(undefined);
  config.getGlobalContextMode.mockResolvedValue('always');
  config.saveGlobalContextMode.mockResolvedValue(undefined);
  config.getNetworkExposure.mockResolvedValue({ exposed: false, restart_required: false, port: 3140, reachable_ips: [], auth_token_set: false });
  config.getDesktopPort.mockResolvedValue({ saved: 47315, current: 47315, min: 1024, max: 65535 });
  config.setNetworkExposure.mockResolvedValue({ exposed: true, restart_required: true, port: 3140, reachable_ips: [], auth_token_set: true });
  contacts.networkInfo.mockResolvedValue({
    tailscale_ip: null, advertised_host: null, detected_ips: [],
  });
  contacts.gravatar.mockResolvedValue(null);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

async function mountIdentity(toast = vi.fn(), onExposureChange?: (exposure: unknown) => void) {
  let result: ReturnType<typeof render>;
  await act(async () => {
    result = render(
      <IdentitySection
        toast={toast}
        t={t}
        {...(onExposureChange === undefined ? {} : { onExposureChange })}
      />,
    );
  });
  // Let the mount effects settle (getServerConfig / getGlobalContext /
  // getGlobalContextMode / networkInfo all resolve in microtasks).
  await act(async () => { await new Promise(r => setTimeout(r, 0)); });
  return result!;
}

describe('IdentitySection — mount load', () => {
  it('hydrates pseudo / avatar_email / bio from the server config', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: 'kronn.local', port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'JohnDoe42', avatar_email: 'john@example.com', bio: 'Tester',
    });
    await mountIdentity();
    expect((screen.getByPlaceholderText('settings.pseudoPlaceholder') as HTMLInputElement).value).toBe('JohnDoe42');
    expect((screen.getByPlaceholderText('settings.avatarEmailPlaceholder') as HTMLInputElement).value).toBe('john@example.com');
    // bio uses the i18n placeholder key (identity translator → verbatim).
    expect((screen.getByPlaceholderText('settings.bioPlaceholder') as HTMLTextAreaElement).value).toBe('Tester');
  });

  it('loads global context body + mode on mount', async () => {
    config.getGlobalContext.mockResolvedValue('# My notes\n- foo');
    config.getGlobalContextMode.mockResolvedValue('no_project');
    await mountIdentity();
    expect(config.getGlobalContext).toHaveBeenCalled();
    expect(config.getGlobalContextMode).toHaveBeenCalled();
    expect((screen.getByPlaceholderText('settings.globalContextPlaceholder') as HTMLTextAreaElement).value)
      .toBe('# My notes\n- foo');
  });

  it('offers no empty field until the identity is read, on a failure and while it is read again (KT-1890)', async () => {
    config.getServerConfig.mockRejectedValueOnce(new Error('500'));
    contacts.networkInfo.mockRejectedValue(new Error('500'));
    await mountIdentity();
    expect(screen.getByRole('alert')).toHaveTextContent('common.loadFailed');
    expect(screen.queryByPlaceholderText('settings.pseudoPlaceholder')).toBeNull();
    let answer: (value: unknown) => void = () => {};
    config.getServerConfig.mockReturnValueOnce(new Promise(resolve => { answer = resolve; }));
    fireEvent.click(screen.getByRole('button', { name: 'disc.loadRetry' }));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByPlaceholderText('settings.pseudoPlaceholder')).toBeNull();
    await act(async () => { answer({ pseudo: 'Ada' }); });
    expect(screen.getByPlaceholderText('settings.pseudoPlaceholder')).toHaveValue('Ada');
  });

  it('separates profile, personal instructions and network sharing', async () => {
    await mountIdentity();
    expect(screen.getByText('settings.identityProfileTitle')).toBeInTheDocument();
    expect(screen.getByText('settings.identityContextTitle')).toBeInTheDocument();
    expect(screen.getByText('settings.identityNetworkTitle')).toBeInTheDocument();
    expect(document.querySelectorAll('.set-identity-panel')).toHaveLength(3);
  });

  it('keeps the connection guide collapsed until requested', async () => {
    await mountIdentity();
    expect(screen.queryByText('contacts.guideStep1')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /contacts\.guideTitle/ }));
    expect(screen.getByText('contacts.guideStep1')).toBeInTheDocument();
  });

  it('distinguishes discussion-launched agents from full CLI usage', async () => {
    await mountIdentity();
    fireEvent.click(screen.getByRole('button', { name: 'settings.bioInfoTitle' }));

    expect(screen.getByText('settings.bioInfoInjection')).toBeInTheDocument();
    expect(screen.getByText('settings.bioInfoCli')).toBeInTheDocument();
  });

  it('explains the exact scope of global context injection', async () => {
    await mountIdentity();
    fireEvent.click(screen.getByRole('button', { name: 'settings.globalContextInfoTitle' }));

    expect(screen.getByText('settings.globalContextInfoInjection')).toBeInTheDocument();
    expect(screen.getByText('settings.globalContextInfoCli')).toBeInTheDocument();
  });
});

// KT-2372 (D7) — with an authenticator every save of the server config asks
// for the code: a field is saved once, when it is left or on Enter, never on
// each keystroke, and closing the code dialog says so once, in the UI language.
describe('IdentitySection — save once, on leaving the field', () => {
  it('typing alone saves nothing; leaving the pseudo saves it once', async () => {
    const toast = vi.fn();
    await mountIdentity(toast);
    const input = screen.getByPlaceholderText('settings.pseudoPlaceholder') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'R' } });
    fireEvent.change(input, { target: { value: 'Romuald' } });
    expect(config.setServerConfig).not.toHaveBeenCalled();
    await act(async () => { fireEvent.blur(input); });
    await act(async () => { fireEvent.blur(input); });
    expect(config.setServerConfig).toHaveBeenCalledTimes(1);
    expect(config.setServerConfig).toHaveBeenCalledWith({ pseudo: 'Romuald' });
    expect(toast).toHaveBeenCalledWith('settings.identitySaved', 'success');
    expect(input.value).toBe('Romuald');
  });

  it('Enter saves the avatar email and keeps the focus in the field', async () => {
    await mountIdentity();
    const input = screen.getByPlaceholderText('settings.avatarEmailPlaceholder') as HTMLInputElement;
    input.focus();
    fireEvent.change(input, { target: { value: 'me@example.com' } });
    await act(async () => { fireEvent.keyDown(input, { key: 'Enter' }); });
    expect(config.setServerConfig).toHaveBeenCalledWith({ avatar_email: 'me@example.com' });
    expect(document.activeElement).toBe(input);
  });

  it('leaving the bio saves it; leaving it unchanged saves nothing', async () => {
    await mountIdentity();
    const ta = screen.getByPlaceholderText('settings.bioPlaceholder') as HTMLTextAreaElement;
    await act(async () => { fireEvent.blur(ta); });
    expect(config.setServerConfig).not.toHaveBeenCalled();
    fireEvent.change(ta, { target: { value: 'Eng @ Acme' } });
    await act(async () => { fireEvent.blur(ta); });
    expect(config.setServerConfig).toHaveBeenCalledTimes(1);
    expect(config.setServerConfig).toHaveBeenCalledWith({ bio: 'Eng @ Acme' });
  });

  it('closing the code dialog says once that nothing was saved', async () => {
    const toast = vi.fn();
    config.setServerConfig.mockRejectedValueOnce(new StrongConfirmDeclined(new ApiRequestError(
      'this action needs the strong confirmation', 'strong_confirmation_required',
    )));
    await mountIdentity(toast);
    const input = screen.getByPlaceholderText('settings.pseudoPlaceholder') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'Romuald' } });
    await act(async () => { fireEvent.blur(input); });
    expect(toast).toHaveBeenCalledTimes(1);
    expect(toast).toHaveBeenCalledWith('settings.identityNotSaved', 'info');
    expect(input.value).toBe('Romuald');
  });

  it('surfaces an identity save failure without discarding the typed value', async () => {
    const toast = vi.fn();
    config.setServerConfig.mockRejectedValueOnce(new Error('offline'));
    await mountIdentity(toast);
    const input = screen.getByPlaceholderText('settings.pseudoPlaceholder') as HTMLInputElement;

    fireEvent.change(input, { target: { value: 'Romuald' } });
    await act(async () => { fireEvent.blur(input); });

    expect(input.value).toBe('Romuald');
    await waitFor(() => expect(toast).toHaveBeenCalledWith(
      expect.stringContaining('offline'),
      'error',
    ));
  });
});

describe('IdentitySection — gravatar preview', () => {
  it('does NOT render the gravatar img when the email is empty', async () => {
    await mountIdentity();
    expect(document.querySelector('img.set-gravatar-img')).toBeNull();
  });

  it('does NOT render the gravatar img when the email lacks "@"', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: '', avatar_email: 'not-an-email', bio: '',
    });
    await mountIdentity();
    expect(document.querySelector('img.set-gravatar-img')).toBeNull();
  });

  // Each test its own address: loaded avatars are cached for the page.
  it('renders the avatar loaded through the backend once the email looks like an email', async () => {
    globalThis.URL.createObjectURL = vi.fn(() => 'blob:avatar-me');
    contacts.gravatar.mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: '', avatar_email: 'preview@example.test', bio: '',
    });
    await mountIdentity();
    await waitFor(() => expect(document.querySelector('img.set-gravatar-img')).not.toBeNull());
    const img = document.querySelector('img.set-gravatar-img') as HTMLImageElement;
    expect(img.getAttribute('src')).toBe('blob:avatar-me');
    expect(img.getAttribute('alt')).toBe('settings.identityAvatarAlt');
    // The browser only ever asks the backend, by SHA-256 hash and size.
    expect(contacts.gravatar).toHaveBeenCalledWith(expect.stringMatching(/^[0-9a-f]{64}$/), 96);
  });

  it('asks for the typed address once typing pauses, not for every keystroke', async () => {
    await mountIdentity();
    const input = screen.getByPlaceholderText('settings.avatarEmailPlaceholder');
    const typed = 'typed@example.test';
    for (let end = 1; end <= typed.length; end++) {
      fireEvent.change(input, { target: { value: typed.slice(0, end) } });
    }
    await waitFor(() => expect(contacts.gravatar).toHaveBeenCalled());
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });
    expect(contacts.gravatar).toHaveBeenCalledTimes(1);
    expect(contacts.gravatar).toHaveBeenCalledWith(gravatarHash(typed), 96);
  });

  it('keeps the initials, with no img, when Gravatar cannot be reached', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'Ada Lovelace', avatar_email: 'ada@example.test', bio: '',
    });
    await mountIdentity();
    await waitFor(() => expect(contacts.gravatar).toHaveBeenCalled());
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    expect(document.querySelector('img.set-gravatar-img')).toBeNull();
    expect(document.querySelector('.set-avatar-circle[data-variant="accent"]')?.textContent).toBe('AD');
  });
});

describe('IdentitySection — global context lifecycle', () => {
  it('global context body saves on blur ONLY when dirty (no save on initial blur)', async () => {
    await mountIdentity();
    const ta = screen.getByPlaceholderText('settings.globalContextPlaceholder') as HTMLTextAreaElement;
    fireEvent.blur(ta);
    expect(config.saveGlobalContext).not.toHaveBeenCalled();

    // Now mark dirty by typing.
    fireEvent.change(ta, { target: { value: '## Updated' } });
    expect(config.saveGlobalContext).not.toHaveBeenCalled(); // still deferred to blur
    expect(screen.getByRole('status')).toHaveTextContent('settings.globalContextPending');

    fireEvent.blur(ta);
    await waitFor(() => expect(config.saveGlobalContext).toHaveBeenCalledWith('## Updated'));
  });

  it('global context mode change persists immediately via saveGlobalContextMode, and says so', async () => {
    const toast = vi.fn();
    await mountIdentity(toast);
    // Dropdown exposes a stable testId. Open via click then pick option.
    const trigger = screen.getByTestId('settings-global-context-mode');
    fireEvent.click(trigger);
    // The option labels go through the identity translator, so option
    // texts equal the i18n key (e.g. 'settings.gcModeNever').
    const neverOption = await screen.findByText('settings.gcModeNever');
    fireEvent.click(neverOption);
    await waitFor(() => expect(config.saveGlobalContextMode).toHaveBeenCalledWith('never'));
    // KT-2335 — a select that saves on change confirms it, like the context beside it.
    await waitFor(() => expect(toast).toHaveBeenCalledWith('settings.globalContextModeSaved', 'success'));
  });
});

describe('IdentitySection — plain-HTTP exposure (KT-1596)', () => {
  const declared = { exposed: false, restart_required: false, in_docker: false, kronn_bind: null, port: 3140, reachable_ips: [], auth_token_set: true, tls_terminated_by_proxy: false, tls_declared_by_env: false, public_origin: null, plain_http_blocked: false };

  it('shows the backend refusal next to the toggle, which stays off', async () => {
    config.getNetworkExposure.mockResolvedValue(declared);
    config.setNetworkExposure.mockRejectedValue(new Error('Kronn cannot be exposed over plain HTTP: declare a TLS proxy first.'));
    await mountIdentity();
    const toggle = screen.getByTestId('expose-network-toggle');

    await act(async () => { fireEvent.click(toggle); });

    expect(await screen.findByTestId('expose-refusal')).toHaveTextContent('Kronn cannot be exposed over plain HTTP');
    expect(toggle).toHaveAttribute('aria-checked', 'false');
    expect(screen.queryByText('settings.exposeRestartRequired')).not.toBeInTheDocument();
  });

  it('explains why a stale exposed config started on loopback', async () => {
    config.getNetworkExposure.mockResolvedValue({ ...declared, exposed: true, plain_http_blocked: true });
    await mountIdentity();
    expect(screen.getByTestId('expose-plain-http-blocked')).toHaveTextContent('settings.exposePlainBlocked');
  });

  it('offers no plain invite and one consistent notice while exposure is blocked', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'me', avatar_email: '', bio: '',
    });
    config.getNetworkExposure.mockResolvedValue({ ...declared, exposed: true, plain_http_blocked: true });
    await mountIdentity();

    // One notice about the block: no "reachable from your network" note beside it,
    // and the state badge agrees (this boot serves nobody).
    expect(screen.getByTestId('expose-plain-http-blocked')).toBeInTheDocument();
    expect(screen.queryByText('settings.exposeSecurityNote')).not.toBeInTheDocument();
    expect(screen.getByText('settings.networkLocalOnly')).toBeInTheDocument();
    expect(screen.queryByText('settings.networkReachable')).not.toBeInTheDocument();
    // No plain kronn: invite is advertised, and no copy button for one.
    expect(screen.getByTestId('invite-blocked')).toHaveTextContent('settings.identityInviteBlocked');
    expect(screen.queryByText(/^kronn:me@/)).not.toBeInTheDocument();
  });

  it('keeps the invite and the exposure note when nothing is blocked', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'me', avatar_email: '', bio: '',
    });
    config.getNetworkExposure.mockResolvedValue({ ...declared, exposed: true, tls_terminated_by_proxy: true, public_origin: 'https://kronn.example.com' });
    contacts.inviteCode.mockResolvedValue('kronns:me@kronn.example.com:443');
    await mountIdentity();
    expect(screen.queryByTestId('invite-blocked')).not.toBeInTheDocument();
    expect(await screen.findByText('kronns:me@kronn.example.com:443')).toBeInTheDocument();
    expect(screen.getByText('settings.exposeSecurityNote')).toBeInTheDocument();
    expect(screen.getByText('settings.networkReachable')).toBeInTheDocument();
  });

  // KT-1650 — the invite code is only an address; a pairing code carries the
  // one-time secret that lets someone add this instance, and is generated on demand.
  it('generates a pairing code on demand and shows it', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'me', avatar_email: '', bio: '',
    });
    contacts.pairingCode.mockResolvedValue(`kronn:me@10.0.0.5:3140#${'ab'.repeat(32)}`);
    await mountIdentity();
    expect(screen.queryByTestId('pairing-code')).not.toBeInTheDocument();
    expect(contacts.pairingCode).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByTestId('pairing-code-generate')); });
    expect(contacts.pairingCode).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('pairing-code')).toHaveTextContent(`kronn:me@10.0.0.5:3140#${'ab'.repeat(32)}`);
  });

  // KT-2372 (D17, D20) — the bare address pairs nobody: it is shown, with no copy
  // button; the pairing code is the one to give, and its copy says « Copied ».
  it('offers the pairing code to copy, not the bare address', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'me', avatar_email: '', bio: '',
    });
    contacts.pairingCode.mockResolvedValue(`kronn:me@127.0.0.1:3140#${'cd'.repeat(32)}`);
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    const toast = vi.fn();
    await mountIdentity(toast);
    const address = screen.getByTestId('invite-address');
    expect(address.querySelector('button')).toBeNull();
    await act(async () => { fireEvent.click(screen.getByTestId('pairing-code-generate')); });
    const row = screen.getByTestId('pairing-code').parentElement as HTMLElement;
    await act(async () => { fireEvent.click(row.querySelector('button') as HTMLButtonElement); });
    expect(writeText).toHaveBeenCalledWith(`kronn:me@127.0.0.1:3140#${'cd'.repeat(32)}`);
    expect(toast).toHaveBeenCalledWith('disc.copied', 'success');
  });

  // KT-2372 (D21) — the proxy address field takes the settings input style.
  it('styles the proxy address field like the other inputs', async () => {
    await mountIdentity();
    expect(screen.getByTestId('expose-proxy-origin')).toHaveClass('set-input');
  });

  it('says nothing about plain HTTP once a proxy is declared', async () => {
    config.getNetworkExposure.mockResolvedValue({ ...declared, exposed: true, tls_terminated_by_proxy: true, public_origin: 'https://kronn.example.com' });
    contacts.inviteCode.mockResolvedValue('kronns:me@kronn.example.com:443');
    await mountIdentity();
    expect(screen.queryByTestId('expose-plain-http-blocked')).not.toBeInTheDocument();
    expect(screen.getByTestId('expose-proxy-origin')).toHaveValue('https://kronn.example.com');
  });

  it('declares the proxy with its public address and keeps the token the reply hands over', async () => {
    config.getNetworkExposure.mockResolvedValue(declared);
    config.setNetworkExposure.mockResolvedValue({ ...declared, tls_terminated_by_proxy: true, public_origin: 'https://kronn.example.com', issued_auth_token: 'tok-123' });
    const onExposureChange = vi.fn();
    await mountIdentity(vi.fn(), onExposureChange);
    const save = screen.getByTestId('expose-proxy-save');
    expect(save).toBeDisabled();

    fireEvent.change(screen.getByTestId('expose-proxy-origin'), { target: { value: ' https://kronn.example.com ' } });
    await act(async () => { fireEvent.click(save); });

    await waitFor(() => expect(config.setNetworkExposure).toHaveBeenCalledWith(false, {
      tls_terminated_by_proxy: true,
      public_origin: 'https://kronn.example.com',
    }));
    // The loopback bypass is withdrawn: the local UI must hold the token now.
    expect(setAuthToken).toHaveBeenCalledWith('tok-123');
    // The token never lingers in the state handed to the rest of the page.
    expect(onExposureChange).toHaveBeenCalledWith(expect.not.objectContaining({ issued_auth_token: 'tok-123' }));
    expect(await screen.findByTestId('expose-proxy-withdraw')).toBeInTheDocument();
  });

  it('shows the refusal of a bad declaration and withdraws a declaration with the exposure', async () => {
    config.getNetworkExposure.mockResolvedValue({ ...declared, exposed: true, tls_terminated_by_proxy: true, public_origin: 'https://kronn.example.com' });
    contacts.inviteCode.mockResolvedValue('kronns:me@kronn.example.com:443');
    config.setNetworkExposure.mockRejectedValueOnce(new Error('The public address must be an https:// origin'));
    await mountIdentity();

    await act(async () => { fireEvent.click(screen.getByTestId('expose-proxy-save')); });
    expect(await screen.findByTestId('expose-refusal')).toHaveTextContent('must be an https:// origin');

    config.setNetworkExposure.mockResolvedValueOnce({ ...declared });
    await act(async () => { fireEvent.click(screen.getByTestId('expose-proxy-withdraw')); });
    // Withdrawing while exposed would leave plain HTTP: the exposure goes off with it.
    await waitFor(() => expect(config.setNetworkExposure).toHaveBeenLastCalledWith(false, { tls_terminated_by_proxy: false }));
  });

  it('leaves an environment declaration to the environment', async () => {
    config.getNetworkExposure.mockResolvedValue({ ...declared, tls_terminated_by_proxy: true, tls_declared_by_env: true, public_origin: 'https://kronn.example.com' });
    contacts.inviteCode.mockResolvedValue('kronns:me@kronn.example.com:443');
    await mountIdentity();
    expect(screen.getByTestId('expose-proxy-env')).toBeInTheDocument();
    expect(screen.queryByTestId('expose-proxy-save')).not.toBeInTheDocument();
  });
});

describe('IdentitySection — network exposure toggle', () => {
  it('reflects current exposure + toggling persists and surfaces the restart notice', async () => {
    config.getNetworkExposure.mockResolvedValue({ exposed: false, restart_required: false, port: 3140, reachable_ips: [], auth_token_set: false });
    config.setNetworkExposure.mockResolvedValue({ exposed: true, restart_required: true, port: 3140, reachable_ips: [], auth_token_set: true });
    const onExposureChange = vi.fn();
    await mountIdentity(vi.fn(), onExposureChange);

    const toggle = screen.getByTestId('expose-network-toggle');
    expect(toggle).toHaveAttribute('aria-checked', 'false');

    await act(async () => { fireEvent.click(toggle); });
    await waitFor(() => expect(config.setNetworkExposure).toHaveBeenCalledWith(true));

    // Exposing surfaces the security note + the restart-required notice.
    expect(screen.getByText('settings.exposeSecurityNote')).toBeInTheDocument();
    expect(screen.getByText('settings.exposeRestartRequired')).toBeInTheDocument();
    expect(toggle).toHaveAttribute('aria-checked', 'true');
    // The token card hears that exposing created the network access token.
    expect(onExposureChange).toHaveBeenCalledWith(expect.objectContaining({ exposed: true, auth_token_set: true }));
  });

  it('in Docker explains KRONN_BIND instead of offering an inert switch', async () => {
    config.getNetworkExposure.mockResolvedValue({ exposed: true, restart_required: false, in_docker: true, kronn_bind: '0.0.0.0', port: 3140, reachable_ips: [], auth_token_set: true });
    await mountIdentity();

    expect(screen.queryByTestId('expose-network-toggle')).not.toBeInTheDocument();
    expect(screen.getByTestId('expose-docker-note')).toBeInTheDocument();
    expect(screen.getByText('settings.networkReachable')).toBeInTheDocument();
    expect(screen.queryByText('settings.exposeRestartRequired')).not.toBeInTheDocument();
    // An exposed Docker instance keeps the security warning.
    expect(screen.getByText('settings.exposeSecurityNote')).toBeInTheDocument();
  });

  it('in Docker with KRONN_BIND on loopback shows no security note', async () => {
    config.getNetworkExposure.mockResolvedValue({ exposed: false, restart_required: false, in_docker: true, kronn_bind: '127.0.0.1', port: 3140, reachable_ips: [], auth_token_set: false });
    await mountIdentity();

    expect(screen.getByTestId('expose-docker-note')).toBeInTheDocument();
    expect(screen.getByText('settings.networkLocalOnly')).toBeInTheDocument();
    expect(screen.queryByText('settings.exposeSecurityNote')).not.toBeInTheDocument();
    expect(screen.queryByText('settings.exposeRestartRequired')).not.toBeInTheDocument();
  });

  it('saves the interface preferences server-side before the desktop restarts', async () => {
    const calls: string[] = [];
    flushUiPreferences.mockImplementation(async () => { calls.push('flush'); });
    const invoke = vi.fn(async (command: string) => { calls.push(command); });
    window.__TAURI__ = { core: { invoke: invoke as never } };
    try {
      config.getNetworkExposure.mockResolvedValue({ exposed: true, restart_required: true, port: 3140, reachable_ips: [], auth_token_set: false });
      await mountIdentity();
      await act(async () => { fireEvent.click(screen.getByText('settings.exposeRestartBtn')); });
      await waitFor(() => expect(calls).toEqual(['flush', 'restart_app']));
    } finally {
      delete window.__TAURI__;
    }
  });

  it('offers the desktop port only inside the desktop app', async () => {
    await mountIdentity();
    expect(screen.queryByTestId('desktop-port-field')).toBeNull();
    expect(config.getDesktopPort).not.toHaveBeenCalled();
    cleanup();
    window.__TAURI__ = { core: { invoke: vi.fn() as never } };
    try {
      await mountIdentity();
      expect(await screen.findByTestId('desktop-port-field')).toBeInTheDocument();
    } finally {
      delete window.__TAURI__;
    }
  });

  it('shows the CLI restart hint (not a Tauri button) in web mode', async () => {
    config.getNetworkExposure.mockResolvedValue({ exposed: true, restart_required: true, port: 3140, reachable_ips: [], auth_token_set: false });
    await mountIdentity();
    // happy-dom has no `__TAURI__` → web mode → CLI hint, no restart button.
    expect(screen.getByText('./kronn restart')).toBeInTheDocument();
    expect(screen.queryByText('settings.exposeRestartBtn')).toBeNull();
  });

  // KT-2370 — natively the code names the loopback Kronn listens on: the screen
  // says it serves this machine, that another one needs the TLS proxy, and links
  // the guide; it offers no LAN address to put in the code.
  it('says a loopback code serves this machine only and links the guide', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'Alice', avatar_email: '', bio: '',
    });
    contacts.networkInfo.mockResolvedValue({
      tailscale_ip: null, advertised_host: '127.0.0.1', port: 3140,
      detected_ips: [{ ip: '192.168.1.20', kind: 'lan', label: 'en0' }],
    });
    await mountIdentity();
    expect(screen.getByTestId('invite-loopback-hint')).toHaveTextContent('contacts.loopbackHint');
    const link = screen.getAllByTestId('contacts-guide-link')[0];
    expect(link).toHaveAttribute('href', expect.stringContaining('docs/guides/contacts-and-shared-discussions.md'));
    fireEvent.click(screen.getByRole('button', { name: /contacts\.guideTitle/ }));
    expect(screen.queryByText('192.168.1.20')).toBeNull();
  });

  it('says nothing about loopback once a proxy is declared', async () => {
    config.getServerConfig.mockResolvedValue({
      domain: null, port: 3140, max_concurrent_agents: 5, auth_enabled: true,
      pseudo: 'Alice', avatar_email: '', bio: '',
    });
    config.getNetworkExposure.mockResolvedValue({
      exposed: true, restart_required: false, port: 3140, reachable_ips: [], auth_token_set: true,
      tls_terminated_by_proxy: true, public_origin: 'https://kronn.example.com',
    });
    contacts.inviteCode.mockResolvedValue('kronns:Alice@kronn.example.com:443');
    contacts.networkInfo.mockResolvedValue({ tailscale_ip: null, advertised_host: '127.0.0.1', detected_ips: [] });
    await mountIdentity();
    expect(screen.queryByTestId('invite-loopback-hint')).toBeNull();
  });

  it('keeps P2P off until the operator turns it on, with the impersonation warning', async () => {
    await mountIdentity();
    const toggle = screen.getByTestId('p2p-toggle');
    await waitFor(() => expect(toggle).not.toBeDisabled());
    expect(toggle).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByText('settings.p2pWarning')).toBeInTheDocument();
    await act(async () => { fireEvent.click(toggle); });
    expect(config.setServerConfig).toHaveBeenCalledWith({ p2p_enabled: true });
    await waitFor(() => expect(toggle).toHaveAttribute('aria-checked', 'true'));
  });

  it('saves the extra frontend origins on blur, one per line', async () => {
    await mountIdentity();
    const field = screen.getByTestId('frontend-origins');
    fireEvent.change(field, { target: { value: 'http://mac.tailnet.ts.net:3140\n\n http://192.168.1.5:3140 ' } });
    await act(async () => { fireEvent.blur(field); });
    expect(config.setServerConfig).toHaveBeenCalledWith({
      frontend_origins: ['http://mac.tailnet.ts.net:3140', 'http://192.168.1.5:3140'],
    });
  });
});
