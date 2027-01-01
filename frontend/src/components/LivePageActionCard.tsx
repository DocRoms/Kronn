import { useMemo, useState, type CSSProperties } from 'react';
import { pages as pagesApi } from '../lib/api';
import type { LivePageAction, LivePageActionTrustState } from '../types/generated';
import { useT } from '../lib/I18nContext';
import { initialValues } from '../lib/actionValues';
import { trustRefusal } from '../lib/actionDiagnostic';
import { DoNotAskAgain } from './DoNotAskAgain';
import './LivePageActionSkin.css';
import { KronnActionCard, type KronnActionOperations } from './DiscussionActionCard';

export interface LivePageActionCardProps {
  action: LivePageAction;
  /** The offer this card was opened from, to launch the same row again. */
  offer?: LivePageAction | null;
  bindings?: Record<string, string>;
  /** The Page's display text for those bindings. */
  bindingLabels?: Record<string, string>;
  /** Starting values drawn from the Page's data for the clicked row. */
  prefill?: Record<string, string>;
  /** The Page's validated skin (`--kac-*` custom properties); see lib/live-page-action-skin. */
  skin?: Record<string, string> | null;
  onChanged: (action: LivePageAction) => void;
  onOpenDiscussion: (discussionId: string) => void;
  /** A trusted launch of this row could not be read back (KT-1516). */
  outcomeUnknown?: boolean;
  /** The offer's approval to run without this card (KT-2774). */
  trust?: LivePageActionTrustState | null;
  onTrusted?: () => Promise<void> | void;
}

/** A value the person changed: one click would launch with the one the page gives. */
function edited(action: LivePageAction, values: Record<string, string>, prefill?: Record<string, string>): boolean {
  const given = initialValues(action, prefill);
  return Object.keys(given).some(name => name in values && values[name] !== given[name]);
}

export function LivePageActionCard({
  action,
  offer,
  bindings,
  bindingLabels,
  prefill,
  skin,
  onChanged,
  onOpenDiscussion,
  outcomeUnknown,
  trust,
  onTrusted,
}: LivePageActionCardProps) {
  const { t } = useT();
  // What the person ticked: an offer that changed since is another one, to tick again.
  const [ticked, setTicked] = useState<string | null>(null);
  const fingerprint = trust && !trust.active ? trust.fingerprint ?? null : null;
  const agreed = ticked === fingerprint ? ticked : null;
  // The sandbox may send a fresh object for the same selector after a Page
  // script re-renders. A stable, sorted copy avoids restarting card effects
  // solely because property insertion order changed.
  const stableBindings = useMemo(
    () => Object.fromEntries(Object.entries(bindings ?? {}).sort(([left], [right]) => left.localeCompare(right))),
    [bindings],
  );
  const operations = useMemo<KronnActionOperations<LivePageAction>>(() => ({
    get: actionId => pagesApi.getAction(actionId),
    cancel: actionId => pagesApi.cancelAction(actionId),
    launch: async (actionId, request) => {
      if (agreed === null || edited(action, request.variables, prefill)) return pagesApi.launchAction(actionId, request);
      // Agreed, then launched under that very approval: what changed in between is refused.
      try {
        const { approval_id } = await pagesApi.trustAction(actionId, agreed);
        return await pagesApi.launchAction(actionId, {
          variables: {}, bindings: request.bindings ?? {}, trusted: true, approval_id,
        });
      } catch (cause) {
        const refusal = trustRefusal(cause);
        throw refusal ? new Error(t('pages.trust.cardNotice', t(`pages.trust.reason.${refusal}`)), { cause }) : cause;
      } finally {
        await onTrusted?.();
      }
    },
    ...(offer ? { relaunch: () => Promise.resolve(offer) } : {}),
  }), [action, agreed, offer, onTrusted, prefill, t]);
  const skinned = skin !== undefined && skin !== null && Object.keys(skin).length > 0;
  return (
    <div className="live-page-action-skin" data-skinned={skinned ? 'true' : undefined} style={skinned ? (skin as CSSProperties) : undefined}>
    <KronnActionCard
      action={action}
      operations={operations}
      bindings={stableBindings}
      {...(bindingLabels === undefined ? {} : { bindingLabels })}
      {...(prefill === undefined ? {} : { prefill })}
      onChanged={onChanged}
      onOpenDiscussion={onOpenDiscussion}
      initiallyExpanded
      testIdPrefix="live-page-action"
      {...(outcomeUnknown === undefined ? {} : { outcomeUnknown })}
      offerNote={values => trust && !trust.active && trust.refusal !== 'not_workflow' && (
        <DoNotAskAgain
          checked={agreed !== null}
          onChange={checked => setTicked(checked ? fingerprint : null)}
          hint={t(Object.keys(stableBindings).length > 0 ? 'livePage.remember.rows' : 'livePage.remember.workflow')}
          alsoRuns={trust.also_runs}
          always={fingerprint === null
            ? t('livePage.remember.always', t(`pages.trust.reason.${trust.refusal ?? 'unknown'}`))
            : edited(action, values, prefill) ? t('livePage.remember.edited') : null}
        />
      )}
    />
    </div>
  );
}
