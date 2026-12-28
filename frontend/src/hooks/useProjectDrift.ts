import { useCallback, useEffect, useRef, useState } from 'react';
import { projects as projectsApi } from '../lib/api';
import type { DriftCheckResponse, Project } from '../types/generated';

/**
 * Drift per audited project, for the Projects page only. Drift hashes every
 * mapped source of a project: it is asked once per project and audit state
 * while that page is open, not on each refresh of the project list.
 */
export function useProjectDrift(active: boolean, projects: Project[]) {
  const [driftByProject, setDriftByProject] = useState<Record<string, DriftCheckResponse>>({});
  const [failedDrift, setFailedDrift] = useState<ReadonlySet<string>>(new Set());
  const requested = useRef(new Set<string>());

  const markFailed = useCallback((projectId: string, failed: boolean) => {
    setFailedDrift(prev => {
      if (prev.has(projectId) === failed) return prev;
      const next = new Set(prev);
      if (failed) next.add(projectId); else next.delete(projectId);
      return next;
    });
  }, []);

  useEffect(() => {
    if (!active) return;
    for (const project of projects) {
      if (project.audit_status !== 'Audited' && project.audit_status !== 'Validated') continue;
      const key = `${project.id}:${project.audit_status}`;
      if (requested.current.has(key)) continue;
      requested.current.add(key);
      projectsApi.checkDrift(project.id).then(drift => {
        if (drift) setDriftByProject(prev => ({ ...prev, [project.id]: drift }));
        markFailed(project.id, false);
      }).catch(() => {
        requested.current.delete(key);
        markFailed(project.id, true);
      });
    }
  }, [active, projects, markFailed]);

  /** After a partial audit: that project's drift changed for sure. */
  const refetchDrift = useCallback((projectId: string) => {
    projectsApi.checkDrift(projectId).then(drift => {
      if (drift) setDriftByProject(prev => ({ ...prev, [projectId]: drift }));
      markFailed(projectId, false);
    }).catch(() => markFailed(projectId, true));
  }, [markFailed]);

  return { driftByProject, failedDrift, refetchDrift };
}
