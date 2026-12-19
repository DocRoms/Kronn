import type { ReactNode } from 'react';
import { ShieldAlert, ShieldX } from 'lucide-react';
import type { McpLaunchReview } from '../../types/generated';
import { envKeyLabel } from './pluginHealth';
import './LaunchReview.css';

type Translate = (key: string, ...args: (string | number)[]) => string;

/** The server's KT-2343 mask of a secret argument. */
const MASKED = '••••••';

/** KT-2355 — what a launch runs, as its approval shows it: the command and the
 *  arguments masked by the server (KT-2343); every env value masked word by
 *  word, but a credential's or one under a secret's name, hidden. */
export function LaunchReviewDetails({ review, t }: { review: McpLaunchReview; t: Translate }) {
  // Whatever is masked or hidden is approved too, unseen: say so.
  const hidden = review.command.includes(MASKED)
    || review.args.some(arg => arg.includes(MASKED))
    || review.env.some(entry => !entry.credential && (entry.value == null || entry.masked));
  return (
    <>
      <dl className="kr-launch-review" data-testid="launch-review">
        <div>
          <dt>{t('mcp.launchApproval.command')}</dt>
          <dd data-testid="launch-review-command">{review.command}</dd>
        </div>
        <div>
          <dt>{t('mcp.launchApproval.args')}</dt>
          <dd data-testid="launch-review-args">{review.args.length > 0 ? review.args.join(' ') : '—'}</dd>
        </div>
        <div>
          <dt>{t('mcp.launchApproval.env')}</dt>
          <dd data-testid="launch-review-env">
            {review.env.length === 0 ? '—' : (
              <ul className="kr-launch-review-env">
                {review.env.map(entry => (
                  <li key={entry.key} data-testid={`launch-review-env-${entry.key}`}>
                    {entry.value != null ? <span>{entry.key}={entry.value}</span> : <>
                      <span>{entry.key}</span>
                      <em>{t(entry.credential ? 'mcp.launchApproval.credential' : 'mcp.launchApproval.masked')}</em>
                    </>}
                  </li>
                ))}
              </ul>
            )}
          </dd>
        </div>
      </dl>
      {hidden && (
        <p className="kr-launch-review-hidden" data-testid="launch-review-hidden">
          {t('mcp.launchApproval.maskedWarning')}
        </p>
      )}
    </>
  );
}

/** KT-2355 — why a « Tester » is disabled, in words a touch screen shows too. */
export function TestBlockedReason({ id, reason }: { id: string; reason: string }) {
  return (
    <span className="kr-test-blocked" id={id} data-testid={id}>
      <ShieldAlert size={12} aria-hidden="true" />
      {reason}
    </span>
  );
}

/** A « Tester » and, while it is blocked, its reason right under it. */
export function TestAction({ button, reasonId, blocked, reason }: {
  button: ReactNode;
  reasonId: string;
  blocked: boolean;
  reason: string;
}) {
  if (!blocked) return <>{button}</>;
  return (
    <span className="kr-test-action">
      {button}
      <TestBlockedReason id={reasonId} reason={reason} />
    </span>
  );
}

/** KT-2355 — an env variable no program can receive: nothing starts the
 *  plugin, nothing can approve it, until it is corrected. */
export function EnvInvalidNotice({ name, t }: { name: string; t: Translate }) {
  return (
    <div className="kr-env-invalid" role="status" data-testid="mcp-env-invalid" data-detail-tab="status">
      <ShieldX size={16} aria-hidden="true" />
      <div>
        <strong>{t('mcp.envInvalid.title', envKeyLabel(name))}</strong>
        <p>{t('mcp.envInvalid.body')}</p>
      </div>
    </div>
  );
}

/** KT-2355 — a launch no human approved runs nowhere: the card says so and
 *  shows what it would run; the header's « Approuver » approves it. */
export function LaunchApprovalNotice({ review, t }: { review: McpLaunchReview; t: Translate }) {
  return (
    <div className="kr-launch-approval" role="status" data-testid="mcp-launch-approval" data-detail-tab="status">
      <ShieldAlert size={16} aria-hidden="true" />
      <div>
        <strong>{t('mcp.launchApproval.title')}</strong>
        <p>{t('mcp.launchApproval.body')}</p>
        <LaunchReviewDetails review={review} t={t} />
      </div>
    </div>
  );
}
