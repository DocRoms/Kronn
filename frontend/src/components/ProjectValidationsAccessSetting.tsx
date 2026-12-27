// KT-1433 — how far a project's integration validations reach beyond the lane sandbox.
// KT-2295 — and whether a trust level may open Docker to them.
// KT-2332 — every widening is confirmed: by the authenticator code when one is
// enrolled (the server asks), else by the dialog the instance raise shows. A
// lowering goes through at once.
import { useCallback, useEffect, useState } from 'react';
import { Loader2, ShieldAlert } from 'lucide-react';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { projects as projectsApi, trust as trustApi } from '../lib/api';
import { isStrongDeclined } from '../lib/strongConfirm';
import { refusalWithFallback, userError } from '../lib/userError';
import type { ProjectValidationsAccess, ValidationsAccess } from '../types/generated';
import { ConfirmDialog } from './ui/ConfirmDialog';
// The note the instance raise shows without an authenticator, with its style.
import './AccessLevel.css';

interface Props {
  projectId: string;
  t: (key: string, ...args: (string | number)[]) => string;
}

const LEVELS: ValidationsAccess[] = ['sandbox', 'docker', 'full'];
const RANK: Record<ValidationsAccess, number> = { sandbox: 0, docker: 1, full: 2 };

/** A widening the dialog confirms when no authenticator is enrolled. */
type Widening = 'docker' | 'trustDocker';

export function ProjectValidationsAccessSetting({ projectId, t }: Props) {
  const [state, setState] = useState<ProjectValidationsAccess | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Full access is only applied once the warning was read and confirmed.
  const [confirmingFull, setConfirmingFull] = useState(false);
  const [widening, setWidening] = useState<Widening | null>(null);

  useEffect(() => {
    let live = true;
    Promise.resolve()
      .then(() => projectsApi.validationsAccess(projectId))
      .then(value => { if (live) setState(value); })
      .catch(e => { if (live) setError(refusalWithFallback(e, undefined, userError(e))); });
    return () => { live = false; };
  }, [projectId]);

  // Read at each widening: an authenticator removed since the page opened must
  // not skip the dialog. Unknown counts as none, so the dialog confirms.
  const enrolledNow = () => Promise.resolve()
    .then(() => trustApi.proof())
    .then(proof => proof?.enrolled === true, () => false);

  // Two clicks before a re-render would send two requests: `saving` is stale.
  const save = useAsyncGuard(async (request: () => Promise<ProjectValidationsAccess>) => {
    setSaving(true);
    setError(null);
    try {
      setState(await request());
      setConfirmingFull(false);
    } catch (e) {
      // Closing the code dialog is a choice, not a failure: nothing to report.
      if (!isStrongDeclined(e)) setError(refusalWithFallback(e, undefined, userError(e)));
    } finally {
      setSaving(false);
    }
  });

  const apply = useCallback(
    (access: ValidationsAccess) => save(() => projectsApi.setValidationsAccess(projectId, access)),
    [projectId, save],
  );
  const applyTrustDocker = useCallback(
    (on: boolean) => save(() => projectsApi.setValidationsTrustDocker(projectId, on)),
    [projectId, save],
  );

  const choose = (access: ValidationsAccess) => {
    if (!state || state.access === access) return;
    if (access === 'full') {
      setConfirmingFull(true);
      return;
    }
    setConfirmingFull(false);
    if (RANK[access] > RANK[state.access]) {
      void enrolledNow().then(enrolled => (enrolled ? apply(access) : setWidening('docker')));
      return;
    }
    void apply(access);
  };

  const toggleTrustDocker = (on: boolean) => {
    if (on) {
      void enrolledNow().then(enrolled => (enrolled ? applyTrustDocker(true) : setWidening('trustDocker')));
      return;
    }
    void applyTrustDocker(false);
  };

  const confirmWidening = () => {
    const confirmed = widening;
    setWidening(null);
    if (confirmed === 'docker') void apply('docker');
    if (confirmed === 'trustDocker') void applyTrustDocker(true);
  };

  return (
    <section className="project-agent-files" data-testid="project-validations-access">
      <h4>
        <ShieldAlert size={14} aria-hidden="true" /> {t('projects.validationsAccess.title')}
        {saving && <Loader2 size={12} className="spin" aria-hidden="true" />}
      </h4>
      <p className="project-agent-files-help">{t('projects.validationsAccess.help')}</p>
      {LEVELS.map(level => (
        <label key={level} className="project-agent-files-option" data-selected={state?.access === level}>
          <input
            type="radio"
            name={`validations-access-${projectId}`}
            checked={state?.access === level}
            disabled={!state || saving}
            onChange={() => choose(level)}
            data-testid={`project-validations-access-${level}`}
          />
          <span>
            <strong>{t(`projects.validationsAccess.${level}`)}</strong>
            <small>{t(`projects.validationsAccess.${level}Hint`)}</small>
          </span>
        </label>
      ))}
      {state && state.access !== 'full' && !confirmingFull && (state.docker_socket || state.docker_error) && (
        <p className="project-agent-files-where" data-testid="project-validations-access-socket">
          {state.docker_socket
            ? <>{t('projects.validationsAccess.socket')} <code>{state.docker_socket}</code></>
            : t('projects.validationsAccess.noSocket', state.docker_error ?? '')}
        </p>
      )}
      {state && state.access === 'sandbox' && !confirmingFull && (
        <label className="project-agent-files-option" data-selected={state.trust_docker}>
          <input
            type="checkbox"
            checked={state.trust_docker}
            disabled={saving}
            onChange={event => toggleTrustDocker(event.target.checked)}
            data-testid="project-validations-trust-docker"
          />
          <span>
            <strong>{t('projects.validationsAccess.trustDocker')}</strong>
            <small>{t('projects.validationsAccess.trustDockerHint')}</small>
          </span>
        </label>
      )}
      {confirmingFull && (
        <div className="project-validations-access-warning" role="alertdialog" aria-labelledby={`validations-full-${projectId}`} data-testid="project-validations-access-full-warning">
          <strong id={`validations-full-${projectId}`}>{t('projects.validationsAccess.fullWarningTitle')}</strong>
          <p>{t('projects.validationsAccess.fullWarning')}</p>
          <div className="project-validations-access-warning-actions">
            <button type="button" className="btn btn-secondary" onClick={() => setConfirmingFull(false)} disabled={saving}>
              {t('projects.validationsAccess.cancel')}
            </button>
            <button type="button" className="btn btn-danger" onClick={() => void apply('full')} disabled={saving} data-testid="project-validations-access-full-confirm">
              {t('projects.validationsAccess.confirmFull')}
            </button>
          </div>
        </div>
      )}
      {widening && (
        <ConfirmDialog
          open
          title={t(`projects.validationsAccess.widen.${widening}Title`)}
          message={t(widening === 'docker' ? 'projects.validationsAccess.dockerHint' : 'projects.validationsAccess.trustDockerHint')}
          confirmLabel={t(`projects.validationsAccess.widen.${widening}Confirm`)}
          onConfirm={confirmWidening}
          onCancel={() => setWidening(null)}
        >
          <p className="access-raise-note" data-testid="project-validations-widen-note">{t('access.raise.noAuthenticator')}</p>
        </ConfirmDialog>
      )}
      {error && <p role="alert" className="project-agent-files-error">{error}</p>}
    </section>
  );
}
