// KT-2103 — a native ACP agent runs only once enabled; what it may touch is
// then the access level of each discussion. Turning it on asks first (the
// authenticator code too, when one is enrolled); turning it off never does.
import { useState } from 'react';
import { config as configApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { settingsRefusal, userError } from '../../lib/userError';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import type { AgentType } from '../../types/generated';
import { ConfirmDialog } from '../ui/ConfirmDialog';
import { Switch } from '../ui/Switch';
import './AccessSettings.css';
import { isStrongDeclined } from '../../lib/strongConfirm';

export function NativeEnableSwitch({
  agent, agentName, enabled, onChanged, onError,
}: {
  agent: AgentType;
  agentName: string;
  enabled: boolean;
  onChanged: () => void;
  onError: (message: string) => void;
}) {
  const { t } = useT();
  const [confirming, setConfirming] = useState(false);
  const apply = useAsyncGuard(async (next: boolean) => {
    setConfirming(false);
    try {
      // The old switch route is the shim that sets `native_enabled`; turning it
      // on carries the dialog's confirmation, which the server requires.
      await configApi.setAgentAccess({ agent, full_access: next, acknowledged_risks: next });
    } catch (error) {
      if (!isStrongDeclined(error)) onError(settingsRefusal(error, t, t('common.actionFailed', userError(error))));
    }
    onChanged();
  });

  return (
    <>
      <Switch
        className="native-enable"
        label={t('access.native.enabled')}
        description={t('access.native.hint')}
        checked={enabled}
        onChange={next => (next ? setConfirming(true) : void apply(false))}
        data-testid={`agent-native-enabled-${agent}`}
      />
      <ConfirmDialog
        open={confirming}
        title={t('access.native.confirmTitle', agentName)}
        message={t('access.native.confirmMessage')}
        confirmLabel={t('access.native.confirm', agentName)}
        tone="primary"
        onConfirm={() => void apply(true)}
        onCancel={() => setConfirming(false)}
      />
    </>
  );
}
