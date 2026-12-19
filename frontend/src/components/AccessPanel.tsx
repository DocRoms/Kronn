// KT-2185 — one « Accès » view for a room and a workflow, opened from its
// header chip in the shared side panel: the level the agents run at (and the
// agents set apart), then the projects opened to it.
import { useId } from 'react';
import { ACCESS_LEVEL_ANCHOR } from '../lib/routes';
import { useT } from '../lib/I18nContext';
import type { ToastFn } from '../hooks/toastTypes';
import type { Project } from '../types/generated';
import { AccessLevelControl } from './AccessLevel';
import { DiscussionScopeSection } from './DiscussionScope';
import { WorkflowScopeEditor } from './WorkflowScope';
import { TRUST_SETTINGS_SECTION, TrustSectionLink } from './TrustLevel';
import { SectionHeader } from './ui/SectionHeader';
import './AccessPanel.css';

export type AccessPanelSubject =
  | { kind: 'room'; discussionId: string; primaryProjectId: string | null }
  | { kind: 'workflow'; workflowId: string; ownProjectId: string | null };

export function AccessPanel({ subject, projects, toast, title }: {
  subject: AccessPanelSubject;
  projects: Project[];
  toast: ToastFn;
  /** KT-2327 — its heading, when it is a section of a wider « Détails » view. */
  title?: string;
}) {
  const { t } = useT();
  const levelId = useId();
  const room = subject.kind === 'room';
  return (
    <div className="access-panel" data-testid="access-panel" data-kind={subject.kind}>
      {title && <SectionHeader title={title} />}
      <p className="access-panel-intro">{t(room ? 'access.panel.introRoom' : 'access.panel.introWorkflow')}</p>
      <section className="access-panel-section" id={room ? ACCESS_LEVEL_ANCHOR : undefined} aria-labelledby={levelId}>
        <h3 id={levelId}>{t('access.panel.level')}</h3>
        <AccessLevelControl
          target={room ? { scope: 'room', id: subject.discussionId } : { scope: 'workflow', id: subject.workflowId }}
          toast={toast}
        />
      </section>
      <section className="access-panel-section">
        {room ? (
          <DiscussionScopeSection
            discussionId={subject.discussionId}
            primaryProjectId={subject.primaryProjectId}
            projects={projects}
            toast={toast}
            t={t}
          />
        ) : (
          <WorkflowScopeEditor
            workflowId={subject.workflowId}
            ownProjectId={subject.ownProjectId}
            projects={projects}
            toast={toast}
            t={t}
          />
        )}
      </section>
      <TrustSectionLink section={TRUST_SETTINGS_SECTION} className="kr-inline-link access-panel-journal" data-testid="access-panel-journal">
        {t('trust.audit.title')}
      </TrustSectionLink>
    </div>
  );
}
