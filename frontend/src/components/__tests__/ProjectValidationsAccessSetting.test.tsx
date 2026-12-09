import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

const { getMock, setMock, setTrustDockerMock } = vi.hoisted(() => ({
  getMock: vi.fn(),
  setMock: vi.fn(),
  setTrustDockerMock: vi.fn(),
}));

vi.mock('../../lib/api', () => buildApiMock({
  projects: {
    validationsAccess: getMock as never,
    setValidationsAccess: setMock as never,
    setValidationsTrustDocker: setTrustDockerMock as never,
  },
}));

import { ProjectValidationsAccessSetting } from '../ProjectValidationsAccessSetting';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('ProjectValidationsAccessSetting (KT-1433)', () => {
  it('opens Docker at once and names the socket it reaches', async () => {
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
