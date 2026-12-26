// Whether the agents launched for this project read the machine's personal
// configuration (~/.claude, ~/.codex). Unset follows Settings > Workers; the
// choice is stored with the project's workspace settings, which a save returns
// whole (hooks, commit identity, lane warm-up and managed roots stay as they are).
import { useEffect, useState } from 'react';
import { Loader2, UserCog } from 'lucide-react';
import { projects as projectsApi } from '../lib/api';
import { isLocalizedRefusal, storedLocaleRefusal, userError } from '../lib/userError';
import { settingsSectionPath } from '../lib/serverReason';
import type { ProjectWorkspace } from '../types/generated';

interface Props {
  projectId: string;
  t: (key: string, ...args: (string | number)[]) => string;
}

type Choice = 'inherit' | 'read' | 'ignore';

const choiceOf = (value: boolean | undefined): Choice =>
  value === undefined ? 'inherit' : value ? 'read' : 'ignore';

export function ProjectUserConfigSetting({ projectId, t }: Props) {
  const [loaded, setLoaded] = useState(false);
  const [choice, setChoice] = useState<Choice>('inherit');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    Promise.resolve()
      .then(() => projectsApi.workspace(projectId))
      .then(value => {
        if (!live) return;
        setChoice(choiceOf(value?.agents_read_user_config));
        setLoaded(true);
      })
      .catch(e => { if (live) setError(isLocalizedRefusal(e) ? storedLocaleRefusal(e) : userError(e)); });
    return () => { live = false; };
  }, [projectId]);

  const change = async (next: Choice) => {
    if (!loaded || saving) return;
    const before = choice;
    setChoice(next);
    setSaving(true);
    setError(null);
    try {
      const current = await projectsApi.workspace(projectId);
      const { agents_read_user_config: _dropped, ...rest } = current ?? ({} as ProjectWorkspace);
      const workspace: ProjectWorkspace = {
        ...rest,
        hooks: current?.hooks ?? {},
        ...(next === 'inherit' ? {} : { agents_read_user_config: next === 'read' }),
      };
      await projectsApi.setWorkspace(projectId, workspace);
    } catch (e) {
      setChoice(before);
      setError(isLocalizedRefusal(e) ? storedLocaleRefusal(e) : userError(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="project-agent-files" data-testid="project-user-config">
      <div className="flex-row gap-4 mb-3">
        <UserCog size={14} className="text-accent" aria-hidden="true" />
        <span className="label">{t('projects.userConfig.title')}</span>
        {(saving || !loaded) && !error && <Loader2 size={12} className="spin" aria-hidden="true" />}
      </div>
      <p className="text-sm text-faint mb-4">{t('projects.userConfig.help')}</p>
      <select
        className="input"
        value={choice}
        disabled={!loaded || saving}
        onChange={event => void change(event.target.value as Choice)}
        data-testid="project-user-config-select"
        aria-label={t('projects.userConfig.title')}
      >
        <option value="inherit">{t('projects.userConfig.inherit', settingsSectionPath(t, 'settings-workers'))}</option>
        <option value="read">{t('projects.userConfig.read')}</option>
        <option value="ignore">{t('projects.userConfig.ignore')}</option>
      </select>
      {error && <p role="alert" className="project-agent-files-error">{error}</p>}
    </section>
  );
}
