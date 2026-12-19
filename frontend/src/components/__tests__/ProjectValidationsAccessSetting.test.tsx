import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

const { getMock, setMock, setTrustDockerMock, proofMock } = vi.hoisted(() => ({
  getMock: vi.fn(),
  setMock: vi.fn(),
  setTrustDockerMock: vi.fn(),
  proofMock: vi.fn(),
}));

vi.mock('../../lib/api', () => buildApiMock({
  projects: {
    validationsAccess: getMock as never,
    setValidationsAccess: setMock as never,
    setValidationsTrustDocker: setTrustDockerMock as never,
  },
  trust: { proof: proofMock as never },
}));

import { ApiRequestError } from '../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../lib/strongConfirm';
import { ProjectValidationsAccessSetting } from '../ProjectValidationsAccessSetting';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

// With an authenticator the server asks for the code of a widening: no dialog here.
beforeEach(() => {
  proofMock.mockResolvedValue({ enrolled: true });
});

describe('ProjectValidationsAccessSetting (KT-1433)', () => {
  it('opens Docker at once with an authenticator and names the socket it reaches', async () => {
    getMock.mockResolvedValue({ access: 'sandbox', docker_socket: '/Users/me/.orbstack/run/docker.sock' });
    setMock.mockResolvedValue({ access: 'docker', docker_socket: '/Users/me/.orbstack/run/docker.sock' });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);

    await waitFor(() => expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked());
    expect(screen.getByTestId('project-validations-access-socket')).toHaveTextContent('/Users/me/.orbstack/run/docker.sock');

    fireEvent.click(screen.getByTestId('project-validations-access-docker'));
    await waitFor(() => expect(screen.getByTestId('project-validations-access-docker')).toBeChecked());
    expect(setMock).toHaveBeenCalledWith('p1', 'docker');
  });

  it('applies full access only after the warning is confirmed', async () => {
    getMock.mockResolvedValue({ access: 'sandbox' });
    setMock.mockResolvedValue({ access: 'full' });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    await waitFor(() => expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked());

    fireEvent.click(screen.getByTestId('project-validations-access-full'));
    expect(screen.getByTestId('project-validations-access-full-warning')).toBeInTheDocument();
    expect(setMock).not.toHaveBeenCalled();
    expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked();

    fireEvent.click(screen.getByText('projects.validationsAccess.cancel'));
    expect(screen.queryByTestId('project-validations-access-full-warning')).toBeNull();
    expect(setMock).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('project-validations-access-full'));
    fireEvent.click(screen.getByTestId('project-validations-access-full-confirm'));
    await waitFor(() => expect(screen.getByTestId('project-validations-access-full')).toBeChecked());
    expect(setMock).toHaveBeenCalledWith('p1', 'full');
    expect(screen.queryByTestId('project-validations-access-full-warning')).toBeNull();
  });

  it('says why no Docker socket is usable', async () => {
    getMock.mockResolvedValue({ access: 'sandbox', docker_error: 'no Docker socket found on this host' });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    await waitFor(() =>
      expect(screen.getByTestId('project-validations-access-socket')).toHaveTextContent('no Docker socket found'),
    );
  });

  it('keeps Docker closed to a trust level by default and says why (KT-2295)', async () => {
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    setTrustDockerMock.mockResolvedValue({ access: 'sandbox', trust_docker: true });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);

    const toggle = await screen.findByTestId('project-validations-trust-docker');
    expect(toggle).not.toBeChecked();
    expect(screen.getByText('projects.validationsAccess.trustDocker')).toBeInTheDocument();
    expect(screen.getByText('projects.validationsAccess.trustDockerHint')).toBeInTheDocument();

    fireEvent.click(toggle);
    await waitFor(() => expect(screen.getByTestId('project-validations-trust-docker')).toBeChecked());
    expect(setTrustDockerMock).toHaveBeenCalledWith('p1', true);
    expect(setMock).not.toHaveBeenCalled();

    setTrustDockerMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    fireEvent.click(screen.getByTestId('project-validations-trust-docker'));
    await waitFor(() => expect(screen.getByTestId('project-validations-trust-docker')).not.toBeChecked());
    expect(setTrustDockerMock).toHaveBeenLastCalledWith('p1', false);
  });

  it('shows no trust level toggle once a human opened Docker or the host', async () => {
    for (const access of ['docker', 'full'] as const) {
      getMock.mockResolvedValue({ access, trust_docker: true });
      render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
      await waitFor(() => expect(screen.getByTestId(`project-validations-access-${access}`)).toBeChecked());
      expect(screen.queryByTestId('project-validations-trust-docker')).toBeNull();
      cleanup();
    }
  });

  it('sends one request for two clicks made before it answers', async () => {
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    let answer: (value: unknown) => void = () => {};
    setTrustDockerMock.mockReturnValue(new Promise(resolve => { answer = resolve; }));
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    const toggle = await screen.findByTestId('project-validations-trust-docker');
    fireEvent.click(toggle);
    fireEvent.click(toggle);
    await waitFor(() => expect(proofMock).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(setTrustDockerMock).toHaveBeenCalled());
    expect(setTrustDockerMock).toHaveBeenCalledTimes(1);
    answer({ access: 'sandbox', trust_docker: true });
    await waitFor(() => expect(screen.getByTestId('project-validations-trust-docker')).toBeChecked());
  });

  it('says why a change of the toggle was refused', async () => {
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    setTrustDockerMock.mockRejectedValue(new Error('A human must confirm this change'));
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    fireEvent.click(await screen.findByTestId('project-validations-trust-docker'));
    expect(await screen.findByRole('alert')).toHaveTextContent('A human must confirm this change');
    expect(screen.getByTestId('project-validations-trust-docker')).not.toBeChecked();
  });
});

/** KT-2332 — without an authenticator, a widening is confirmed here the way the
 *  instance raise is; a lowering goes through; closing the code dialog is no error. */
describe('ProjectValidationsAccessSetting confirms every widening (KT-2332)', () => {
  beforeEach(() => {
    proofMock.mockResolvedValue({ enrolled: false });
  });

  it('asks before « Docker autorisé » and sends nothing when cancelled', async () => {
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    setMock.mockResolvedValue({ access: 'docker', trust_docker: false });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    await waitFor(() => expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked());

    fireEvent.click(screen.getByTestId('project-validations-access-docker'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('projects.validationsAccess.widen.dockerTitle');
    expect(screen.getByTestId('project-validations-widen-note')).toHaveTextContent('access.raise.noAuthenticator');
    expect(setMock).not.toHaveBeenCalled();

    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(setMock).not.toHaveBeenCalled();
    expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked();

    fireEvent.click(screen.getByTestId('project-validations-access-docker'));
    fireEvent.click(await screen.findByText('projects.validationsAccess.widen.dockerConfirm'));
    await waitFor(() => expect(screen.getByTestId('project-validations-access-docker')).toBeChecked());
    expect(setMock).toHaveBeenCalledWith('p1', 'docker');
  });

  it('asks before opening Docker to a trust level, not before closing it', async () => {
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    setTrustDockerMock.mockResolvedValue({ access: 'sandbox', trust_docker: true });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    const toggle = await screen.findByTestId('project-validations-trust-docker');

    fireEvent.click(toggle);
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('projects.validationsAccess.widen.trustDockerTitle');
    expect(setTrustDockerMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText('projects.validationsAccess.widen.trustDockerConfirm'));
    await waitFor(() => expect(screen.getByTestId('project-validations-trust-docker')).toBeChecked());
    expect(setTrustDockerMock).toHaveBeenCalledWith('p1', true);

    setTrustDockerMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    fireEvent.click(screen.getByTestId('project-validations-trust-docker'));
    await waitFor(() => expect(screen.getByTestId('project-validations-trust-docker')).not.toBeChecked());
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(setTrustDockerMock).toHaveBeenLastCalledWith('p1', false);
  });

  it('lowers at once, without a dialog', async () => {
    getMock.mockResolvedValue({ access: 'full', trust_docker: false });
    setMock.mockResolvedValue({ access: 'docker', trust_docker: false });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    await waitFor(() => expect(screen.getByTestId('project-validations-access-full')).toBeChecked());
    fireEvent.click(screen.getByTestId('project-validations-access-docker'));
    await waitFor(() => expect(screen.getByTestId('project-validations-access-docker')).toBeChecked());
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(setMock).toHaveBeenCalledWith('p1', 'docker');
  });

  it('reads the enrolment at the click, not when the page opened', async () => {
    proofMock.mockResolvedValue({ enrolled: true });
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    await waitFor(() => expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked());
    // The authenticator was removed in another tab since.
    proofMock.mockResolvedValue({ enrolled: false });
    fireEvent.click(screen.getByTestId('project-validations-access-docker'));
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('projects.validationsAccess.widen.dockerTitle');
    expect(setMock).not.toHaveBeenCalled();
  });

  it('asks when the enrolment cannot be read', async () => {
    proofMock.mockRejectedValue(new Error('offline'));
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    fireEvent.click(await screen.findByTestId('project-validations-trust-docker'));
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('projects.validationsAccess.widen.trustDockerTitle');
    expect(setTrustDockerMock).not.toHaveBeenCalled();
  });

  it('keeps its confirmation for full access', async () => {
    getMock.mockResolvedValue({ access: 'docker', trust_docker: false });
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    await waitFor(() => expect(screen.getByTestId('project-validations-access-docker')).toBeChecked());
    fireEvent.click(screen.getByTestId('project-validations-access-full'));
    expect(screen.getByTestId('project-validations-access-full-warning')).toBeInTheDocument();
    expect(setMock).not.toHaveBeenCalled();
  });

  it('shows no error when the code dialog is closed', async () => {
    proofMock.mockResolvedValue({ enrolled: true });
    getMock.mockResolvedValue({ access: 'sandbox', trust_docker: false });
    setMock.mockRejectedValue(new StrongConfirmDeclined(
      new ApiRequestError('this action needs the strong confirmation', 'strong_confirmation_required'),
    ));
    render(<ProjectValidationsAccessSetting projectId="p1" t={t} />);
    await waitFor(() => expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked());
    fireEvent.click(screen.getByTestId('project-validations-access-docker'));
    await waitFor(() => expect(setMock).toHaveBeenCalledWith('p1', 'docker'));
    await waitFor(() => expect(screen.getByTestId('project-validations-access-sandbox')).not.toBeDisabled());
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByTestId('project-validations-access-sandbox')).toBeChecked();
  });
});
