import { useState, type FormEvent } from 'react';
import { SlidersHorizontal } from 'lucide-react';
import { ApiRequestError } from '../lib/apiRequestError';
import { useT } from '../lib/I18nContext';
import { userError } from '../lib/userError';
import type { ProjectRepositorySettings } from '../types/generated';
import { Button } from './ui/Button';
import { Field } from './ui/Field';
import { Switch } from './ui/Switch';

interface Props {
  settings: ProjectRepositorySettings;
  onSave: (settings: ProjectRepositorySettings) => Promise<void>;
}

/** KT-2202 — where a project publishes its resources, and whether a save publishes again. */
export function RepositoryPublishSettings({ settings, onSave }: Props) {
  const { t } = useT();
  const [folder, setFolder] = useState(settings.base_folder);
  const [busy, setBusy] = useState(false);
  const [folderRefused, setFolderRefused] = useState(false);
  const [error, setError] = useState('');

  const save = async (next: ProjectRepositorySettings) => {
    setBusy(true);
    setFolderRefused(false);
    setError('');
    try {
      await onSave(next);
    } catch (reason) {
      if (reason instanceof ApiRequestError && reason.code === 'validation') setFolderRefused(true);
      else setError(userError(reason));
    } finally {
      setBusy(false);
    }
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    void save({ ...settings, base_folder: folder });
  };

  return (
    <details className="rr-share" data-testid="repository-publish-settings">
      <summary>
        <SlidersHorizontal size={12} aria-hidden="true" />
        <span>{t('projects.repositoryResources.settings.title')}</span>
        <small>
          {settings.base_folder ? `${settings.base_folder}/` : t('projects.repositoryResources.settings.root')}
          {settings.publish_on_save && ` · ${t('projects.repositoryResources.settings.onSaveActive')}`}
        </small>
      </summary>
      <div className="rr-share-body">
        <form className="rr-settings-folder" onSubmit={submit}>
          <Field
            label={t('projects.repositoryResources.settings.folder')}
            help={t('projects.repositoryResources.settings.folderHelp')}
            error={folderRefused ? t('projects.repositoryResources.settings.folderRefused') : undefined}
          >
            <input type="text" value={folder} spellCheck={false} onChange={event => setFolder(event.target.value)} />
          </Field>
          <Button type="submit" size="sm" disabled={busy || folder === settings.base_folder}>{t('common.save')}</Button>
        </form>
        <Switch
          label={t('projects.repositoryResources.settings.onSave')}
          description={t('projects.repositoryResources.settings.onSaveHelp')}
          checked={settings.publish_on_save}
          disabled={busy}
          onChange={publish_on_save => { void save({ ...settings, publish_on_save }); }}
        />
        {error && <p role="alert">{error}</p>}
      </div>
    </details>
  );
}
