// KT-595 — the arbitration a human owes the room, where it cannot scroll away.
//
// Agents needed decisions and asked for them in prose. Prose descends: KT-593
// sat unanswered for a day not because it was hard but because the question
// had already scrolled past. This card stays until it is answered, says which
// lot it blocks, and records the answer as a durable message so whoever picks
// the work up later reads the decision rather than asking again.
import { useContext, useEffect, useId, useRef, useState } from 'react';
import { AlertOctagon, CheckCircle2, ChevronLeft, ChevronRight, Loader2, MinusCircle } from 'lucide-react';
import { ThreadCard } from './ui/ThreadCard';
import { discussions as discussionsApi } from '../lib/api';
import {
  applyAnsweredQuestion,
  refreshDiscussionQuestions,
  useDiscussionQuestions,
} from '../lib/discussionQuestions';
import { useT } from '../lib/I18nContext';
import { agentsRefusalText, configRefusalText } from '../lib/agentLaunch';
import { findFenceProblem, withdrawnKey } from '../lib/questionFence';
import { canAnswerTogether, draftsOf, holdDraft, useDraftCount } from '../lib/questionDrafts';
import { QuestionRevealContext, QuestionRoomContext, questionCardSelector } from '../lib/questionReveal';
import { discussionQuestionPath, settingsSectionPath } from '../lib/routes';
import { isStrongDeclined } from '../lib/strongConfirm';
import { refusalWithFallback, localizedRefusal, userError } from '../lib/userError';
import type {
  AnswerDiscussionQuestionRequest, DiscussionQuestion, DiscussionQuestionAnswer, DiscussionQuestionEvent,
} from '../types/generated';
import { AppLink } from './AppLink';
import { CopyButton } from './ui/CopyButton';
import { TRUST_SETTINGS_SECTION } from './TrustLevel';
import './ui/visuallyHidden.css';
import './DiscussionQuestionCard.css';

export interface DiscussionQuestionCardProps {
  discussionId: string;
  /** KT-607 — the fence exactly as it was written. Read only when no durable
   *  row matches, to say WHICH field kept it from being recorded. */
  source?: string;
  /** The message the fence sits in, and which fence within it — together they
   *  identify the durable row the backend wrote when the message landed. */
  sourceMessageId?: string | undefined;
  fenceIndex?: number | undefined;
  /** Opens a Settings section in this tab. Without it the link is a plain
   *  address (a new tab, a copied link), which loads the app again. */
  onOpenSettingsSection?: ((sectionId: string) => void) | undefined;
}

export function DiscussionQuestionCard({
  discussionId,
  source,
  sourceMessageId,
  fenceIndex,
  onOpenSettingsSection,
}: DiscussionQuestionCardProps) {
  const { questions, loading } = useDiscussionQuestions(discussionId);
  const question = sourceMessageId === undefined || fenceIndex === undefined
    ? null
    : questions.find(
      candidate => candidate.source_message_id === sourceMessageId
        && candidate.fence_index === fenceIndex,
    ) ?? null;

  if (question) {
    return (
      <QuestionBody
        discussionId={discussionId}
        question={question}
        pending={questions.filter(candidate => candidate.state === 'pending')}
        questions={questions}
        onOpenSettingsSection={onOpenSettingsSection}
      />
    );
  }
  const takenBack = loading ? null : withdrawnKey(source);
  if (takenBack !== null) {
    return <WithdrawalNote questions={questions} messageId={sourceMessageId} cardKey={takenBack} />;
  }
  // Still reading, or nothing was ever recorded. Either way the fence itself
  // is not worth showing as code: it is machine notation.
  return <QuestionPlaceholder loading={loading} source={source} />;
}

function QuestionPlaceholder({ loading, source }: { loading: boolean; source: string | undefined }) {
  const { t } = useT();
  if (loading) {
    return (
      <div className="disc-question-loading" data-testid="disc-question-loading">
        <Loader2 size={13} className="spin" />
        <span>{t('disc.question.loading')}</span>
      </div>
    );
  }

  // KT-607 — nothing was recorded, and until now that was all anyone was told.
  // The notation is right here; if it is what refused the question, say which
  // field, so the author can fix it instead of guessing.
  const problem = findFenceProblem(source);
  if (!problem) {
    return (
      <div className="disc-question-loading" data-testid="disc-question-loading">
        <AlertOctagon size={13} />
        <span>{t('disc.question.missing')}</span>
      </div>
    );
  }
  return (
    <ThreadCard
      kind="question"
      className="disc-question-invalid"
      detail="invalid"
      testId="disc-question-invalid"
      icon={<AlertOctagon />}
      title={t('disc.question.invalidTitle')}
    >
      <p className="disc-question-answer-text">{t(problem.key)}</p>
      <p className="disc-question-context">{t('disc.question.invalidHint')}</p>
    </ThreadCard>
  );
}

/** KT-2588 — the message that takes a card back asks nothing: it names the card
 *  it closed, or says that it closed none. */
function WithdrawalNote({ questions, messageId, cardKey }: {
  questions: readonly DiscussionQuestion[];
  messageId?: string | undefined;
  cardKey: string;
}) {
  const { t } = useT();
  const reveal = useContext(QuestionRevealContext);
  const card = questions.find(candidate => candidate.key === cardKey
    && candidate.history.some(event => event.kind === 'withdrawn' && event.message_id === messageId));
  return (
    <div className="disc-question-loading" data-testid="disc-question-withdrawal">
      {card ? <MinusCircle size={13} aria-hidden="true" /> : <AlertOctagon size={13} aria-hidden="true" />}
      <span>{card ? t('disc.question.withdrawalNote', card.question) : t('disc.question.withdrawalFailed', cardKey)}</span>
      {card && reveal && (
        <button type="button" className="disc-question-link" onClick={() => reveal(card)}>
          {t('disc.question.seeCard')}
        </button>
      )}
    </div>
  );
}

const lastEvent = (question: DiscussionQuestion, kind: DiscussionQuestionEvent['kind']) =>
  question.history.filter(event => event.kind === kind).at(-1);

/** KT-1492 — a privilege elevation card, posted by Kronn or by an agent: its key starts with `kronn-elevation-`. */
const isElevationCard = (question: DiscussionQuestion) => question.key.startsWith('kronn-elevation-');

function QuestionBody({
  discussionId,
  question,
  pending,
  questions,
  onOpenSettingsSection,
}: {
  discussionId: string;
  question: DiscussionQuestion;
  /** Every card of the room: where a replaced one finds its successor. */
  questions: readonly DiscussionQuestion[];
  /** The room's open cards, oldest first: where previous and next lead. */
  pending: readonly DiscussionQuestion[];
  onOpenSettingsSection?: ((sectionId: string) => void) | undefined;
}) {
  const { t, tp } = useT();
  const reveal = useContext(QuestionRevealContext);
  const linked = useContext(QuestionRoomContext).revealedCard === questionCardSelector(question.id);
  const [selected, setSelected] = useState<string[]>([]);
  const [itemSelections, setItemSelections] = useState<Record<string, string>>({});
  const [text, setText] = useState('');
  const [sending, setSending] = useState(false);
  const [error, setError] = useState('');
  const [commented, setCommented] = useState(false);
  // A retry of the SAME answer must not record a second decision; a retry of a
  // DIFFERENT one must not be swallowed as a duplicate. So the key survives a
  // failed send and is renewed the moment the answer itself changes.
  const idempotencyKey = useRef(crypto.randomUUID());
  const renewKey = () => { idempotencyKey.current = crypto.randomUUID(); };
  /// The `sending` state cannot hold this door: two clicks in the same tick
  /// both read it as false and both post. A decision is not something to send
  /// twice because a mouse bounced.
  const inFlight = useRef(false);
  const declineHintId = useId();
  // KT-1955 — a failed refusal re-enables its button after Chromium's focus
  // fixup has already blurred it: the keyboard goes back to it. A success is
  // the card's (ThreadCard keeps the focus on its folded line).
  const declineButtonRef = useRef<HTMLButtonElement>(null);
  const [refocusDecline, setRefocusDecline] = useState(false);

  const access = question.key.startsWith('kronn-mcp-')
    ? question.options.find(option => option.id === 'allow-mcp-discussion') : undefined;
  const refusal = access && question.options.find(option => option.id === 'deny');
  const direct = access && refusal;
  const lastDecision = useRef<string | undefined>(undefined);
  const answered = question.state === 'answered' && question.answer !== null;
  // A refusal resolves the question too: the card must stop offering to decide.
  const declined = question.state === 'declined';
  // KT-1955 — refused without a message: closed, no answer, nothing launched.
  const cancelled = question.state === 'cancelled';
  // KT-2588, KT-2568 — its author took it back: nobody decided anything here.
  const withdrawn = question.state === 'withdrawn';
  const replaced = question.state === 'replaced';
  const takenBack = withdrawn || replaced;
  const items = question.items ?? [];

  useEffect(() => {
    if (!refocusDecline || sending) return;
    // The read-back may show the card was settled meanwhile: no button then.
    declineButtonRef.current?.focus();
    setRefocusDecline(false);
  }, [refocusDecline, sending]);
  const hasItems = items.length > 0;
  const canSend = hasItems
    ? items.every(item => itemSelections[item.id] !== undefined)
    : selected.length > 0 || text.trim().length > 0;

  const toggle = (optionId: string) => {
    // Frozen while in flight: the key was minted for the answer as it stood,
    // and letting it change under the request would decouple the two.
    if (inFlight.current) return;
    renewKey();
    setError('');
    setSelected(current => {
      if (!question.multiple) return current[0] === optionId ? [] : [optionId];
      return current.includes(optionId)
        ? current.filter(id => id !== optionId)
        : [...current, optionId];
    });
  };

  const selectItemOutcome = (itemId: string, optionId: string) => {
    if (inFlight.current) return;
    renewKey();
    setError('');
    setItemSelections(current => ({ ...current, [itemId]: optionId }));
  };

  // A comment is not a decision: the asker reads it and the card keeps waiting.
  const comment = async () => {
    const body = text.trim();
    if (!body || inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    setError('');
    setCommented(false);
    try {
      await discussionsApi.commentQuestion(discussionId, question.id, {
        revision: question.revision,
        text: body,
        idempotency_key: idempotencyKey.current,
      });
      setText('');
      renewKey();
      setCommented(true);
    } catch (cause) {
      setError(refusalWithFallback(cause, undefined, userError(cause)));
      refreshDiscussionQuestions(discussionId);
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  const decline = async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    setError('');
    try {
      // The free-text field doubles as the reason — the operator has usually
      // already typed why they will not decide. Left empty, the server only
      // closes the card (KT-1955): nobody is told, nothing is launched. No
      // confirmation either way: the card shows at once who refused and when.
      const updated = await discussionsApi.declineQuestion(discussionId, question.id, {
        revision: question.revision,
        reason: text.trim() || null,
        idempotency_key: idempotencyKey.current,
      });
      applyAnsweredQuestion(discussionId, updated);
    } catch (cause) {
      setError(refusalWithFallback(cause, undefined, userError(cause)));
      setRefocusDecline(true);
      refreshDiscussionQuestions(discussionId);
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  const reopen = async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    setError('');
    try {
      const updated = await discussionsApi.reopenQuestion(discussionId, question.id, {
        revision: question.revision,
      });
      applyAnsweredQuestion(discussionId, updated);
    } catch (cause) {
      setError(refusalWithFallback(cause, undefined, userError(cause)));
      refreshDiscussionQuestions(discussionId);
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  const answer = (): Omit<AnswerDiscussionQuestionRequest, 'idempotency_key'> => ({
    revision: question.revision,
    selected_option_ids: hasItems ? [] : selected,
    item_answers: hasItems
      ? items.flatMap(item => {
        const selectedOptionId = itemSelections[item.id];
        return selectedOptionId === undefined
          ? []
          : [{ item_id: item.id, selected_option_id: selectedOptionId }];
      })
      : [],
    text: text.trim() || null,
  });

  // #1076 — a choice made here can leave with the others of the message. Text
  // alone does not count: it may be a comment being written.
  const drafted = question.state === 'pending' && canAnswerTogether(question)
    && canSend && (hasItems || selected.length > 0);
  const draft = drafted ? JSON.stringify(answer()) : null;
  const messageId = question.source_message_id;
  useEffect(() => {
    if (draft === null) return undefined;
    return holdDraft(messageId, {
      question_id: question.id,
      // Renewed with every change of the draft, so read along with it.
      answer: { ...JSON.parse(draft), idempotency_key: idempotencyKey.current } as AnswerDiscussionQuestionRequest,
    });
  }, [draft, messageId, question.id]);
  const draftCount = useDraftCount(messageId);

  const sendTogether = async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    setSending(true);
    setError('');
    try {
      const done = await discussionsApi.answerQuestions(discussionId, { answers: draftsOf(messageId) });
      done.questions.forEach(updated => applyAnsweredQuestion(discussionId, updated));
      if (done.errors.length > 0) {
        setError(tp('disc.question.sendTogetherRefused', done.errors.length));
        refreshDiscussionQuestions(discussionId);
      }
    } catch (cause) {
      setError(localizedRefusal(cause, t));
      refreshDiscussionQuestions(discussionId);
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  const send = async (decision?: string) => {
    if ((!decision && !canSend) || inFlight.current) return;
    if (decision && lastDecision.current !== decision) {
      lastDecision.current = decision;
      renewKey();
    }
    inFlight.current = true;
    setSending(true);
    setError('');
    try {
      const updated = await discussionsApi.answerQuestion(discussionId, question.id, {
        ...answer(),
        ...(decision ? { selected_option_ids: [decision] } : {}),
        idempotency_key: idempotencyKey.current,
      });
      applyAnsweredQuestion(discussionId, updated);
    } catch (cause) {
      // Closing the confirmation leaves the request pending.
      if (isStrongDeclined(cause)) return;
      setError(localizedRefusal(cause, t));
      // The server may have recorded the decision and lost the response, or
      // refused this one because another had already been recorded. Either way
      // the durable row is the truth: read it back rather than leave the card
      // offering to decide something that is already decided.
      refreshDiscussionQuestions(discussionId);
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  const detail = answered ? 'answered' : declined ? 'declined' : cancelled ? 'cancelled' : takenBack ? question.state : 'pending';
  const settled = cancelled || takenBack || Boolean(question.answer);
  return (
    <ThreadCard
      kind="question"
      testId={`disc-question-${question.id}`}
      detail={detail}
      {...(linked ? { className: 'disc-question-linked' } : {})}
      icon={answered ? <CheckCircle2 /> : declined || cancelled || takenBack ? <MinusCircle /> : <AlertOctagon />}
      title={question.question}
      state={answered ? 'resolved' : declined || cancelled || takenBack ? 'refused' : 'pending'}
      stateLabel={t(answered ? 'disc.question.answeredTitle'
        // Refused without a message reads as a refusal: same title.
        : declined || cancelled ? 'disc.question.declinedTitle'
        : withdrawn ? 'disc.question.withdrawnTitle'
        : replaced ? 'disc.question.replacedTitle'
        : 'disc.question.pendingTitle')}
      meta={(
        <>
          <span className="disc-question-key" data-testid="disc-question-key">
            <AppLink
              to={discussionQuestionPath(discussionId, question.key)}
              onNavigate={reveal ? () => reveal(question) : undefined}
              title={t('disc.question.keyLink')}
            >
              <code>{question.key}</code>
            </AppLink>
            <CopyButton size="sm" text={question.key} label={t('disc.question.copyKey')} />
          </span>
          {question.task_ref && (
            <span className="disc-question-task" data-testid="disc-question-task">
              {t('disc.question.blocks', question.task_ref)}
            </span>
          )}
          {!settled && <QuestionNav question={question} pending={pending} />}
        </>
      )}
      summary={settled ? questionSummary(question, t) : undefined}
      footerNote={settled && !withdrawn ? undefined : (
        <>
          {error && <p className="disc-question-error" data-testid="disc-question-error">{error}</p>}
          {commented && (
            <p className="disc-question-context" data-testid="disc-question-commented">
              {t('disc.question.commentSent')}
            </p>
          )}
        </>
      )}
      actions={withdrawn ? [{
        label: t('disc.question.reopen'),
        onClick: () => void reopen(),
        disabled: sending,
        testId: 'disc-question-reopen',
        buttonProps: { title: t('disc.question.reopenHint') },
      }] : settled ? [] : direct ? [{
        label: refusal.label,
        onClick: () => void send(refusal.id),
        disabled: sending,
        testId: 'disc-mcp-deny',
      }] : [
        {
          label: t('disc.question.comment'),
          onClick: () => void comment(),
          disabled: !text.trim() || sending,
          testId: 'disc-question-comment',
          buttonProps: { title: t('disc.question.commentHint') },
        },
        // Refusing needs no selection: not deciding IS the decision. KT-1955 —
        // its description says both outcomes: with a message the agent
        // receives it; without one the card only closes.
        {
          label: t('disc.question.decline'),
          onClick: () => void decline(),
          disabled: sending,
          testId: 'disc-question-decline',
          buttonProps: { ref: declineButtonRef, title: t('disc.question.declineHint'), 'aria-describedby': declineHintId },
        },
        ...(drafted && draftCount > 1 ? [{
          label: t('disc.question.sendTogether', draftCount),
          onClick: () => void sendTogether(),
          disabled: sending,
          testId: 'disc-question-send-together',
          buttonProps: { title: t('disc.question.sendTogetherHint') },
        }] : []),
      ]}
      primary={settled ? undefined : direct ? {
        label: access.label,
        onClick: () => void send(access.id),
        disabled: sending,
        busy: sending && lastDecision.current === access.id,
        testId: 'disc-mcp-allow',
      } : {
        label: t('disc.question.send'),
        onClick: () => void send(),
        disabled: !canSend,
        busy: sending,
        testId: 'disc-question-send',
      }}
    >
      {question.context && <p className="disc-question-context">{question.context}</p>}
      {isElevationCard(question) && (
        <p className="disc-question-context disc-question-trust-hint" data-testid="disc-question-trust-hint">
          {t('trust.cardHint')}{' '}
          <AppLink
            to={settingsSectionPath(TRUST_SETTINGS_SECTION)}
            onNavigate={onOpenSettingsSection && (() => onOpenSettingsSection(TRUST_SETTINGS_SECTION))}
            data-testid="disc-question-trust-link"
          >
            {t('trust.globalLink')}
          </AppLink>
        </p>
      )}
      {question.td_errors && (
        <p
          className="disc-question-unread-warning disc-question-td-errors"
          data-testid="disc-question-td-errors"
          role="alert"
        >
          <AlertOctagon size={13} aria-hidden="true" />
          <span className="disc-question-td-errors-text">{question.td_errors}</span>
        </p>
      )}
      {!cancelled && !takenBack && question.requester_workflow_step && !question.requester_workflow_step.active && (
        <p
          className="disc-question-unread-warning"
          data-testid="disc-question-finished-step-warning"
          role="status"
        >
          <AlertOctagon size={13} aria-hidden="true" />
          {t(
            'disc.question.finishedStepWarning',
            question.requester_workflow_step.workflow_name,
            question.requester_workflow_step.step_name,
          )}
        </p>
      )}

      {question.resume?.state === 'failed' && question.resume.error && (
        // KT-2323 — the answer was kept, but what waited on it did not start again.
        <p className="disc-question-unread-warning" data-testid="disc-question-resume-failed" role="alert">
          <AlertOctagon size={13} aria-hidden="true" />
          {t(
            'disc.question.resumeFailed',
            agentsRefusalText(t, question.resume.error_code, question.resume.error_params)
              ?? configRefusalText(t, question.resume.error_code, question.resume.error_params)
              ?? question.resume.error,
          )}
        </p>
      )}

      {cancelled ? (
        <CancelledSummary question={question} />
      ) : takenBack ? (
        <TakenBackSummary question={question} questions={questions} />
      ) : question.answer ? (
        <AnsweredSummary question={question} answer={question.answer} declined={declined} />
      ) : direct ? null : (
        <>
          {!hasItems && question.options.length > 0 && (
            <ul className="disc-question-options">
              {question.options.map(option => {
                const recommended = question.recommended_option_ids.includes(option.id);
                return (
                  <li key={option.id}>
                    <label data-selected={selected.includes(option.id)}>
                      <input
                        type={question.multiple ? 'checkbox' : 'radio'}
                        name={`question-${question.id}`}
                        checked={selected.includes(option.id)}
                        onChange={() => toggle(option.id)}
                        // A checked radio fires no change when clicked again:
                        // this is what lets the reader take a choice back.
                        onClick={() => {
                          if (!question.multiple && selected.includes(option.id)) toggle(option.id);
                        }}
                        disabled={sending}
                        data-testid={`disc-question-option-${option.id}`}
                      />
                      <span className="disc-question-option-label">
                        {option.label}
                        {/* Marked, never pre-selected: a checked box the human
                            did not check is not a decision they made. */}
                        {recommended && (
                          <em className="disc-question-recommended">
                            {t('disc.question.recommended')}
                          </em>
                        )}
                      </span>
                      {option.description && (
                        <span className="disc-question-option-desc">{option.description}</span>
                      )}
                    </label>
                  </li>
                );
              })}
            </ul>
          )}

          {hasItems && (
            <div className="disc-question-items" data-testid="disc-question-items">
              {items.map(item => (
                <fieldset className="disc-question-item" key={item.id}>
                  <legend>{item.label}</legend>
                  {item.description && <p className="disc-question-option-desc">{item.description}</p>}
                  <ul className="disc-question-options">
                    {question.options.map(option => (
                      <li key={option.id}>
                        <label data-selected={itemSelections[item.id] === option.id}>
                          <input
                            type="radio"
                            name={`question-${question.id}-${item.id}`}
                            checked={itemSelections[item.id] === option.id}
                            onChange={() => selectItemOutcome(item.id, option.id)}
                            disabled={sending}
                            data-testid={`disc-question-item-${item.id}-${option.id}`}
                          />
                          <span className="disc-question-option-label">{option.label}</span>
                        </label>
                      </li>
                    ))}
                  </ul>
                </fieldset>
              ))}
            </div>
          )}

          {/* Always offered, options or not: the right answer is regularly one
              nobody thought to list. */}
          <textarea
            className="disc-question-text-input"
            value={text}
            onChange={event => { renewKey(); setCommented(false); setText(event.target.value); }}
            disabled={sending}
            placeholder={t('disc.question.freeTextPlaceholder')}
            aria-label={t('disc.question.freeTextPlaceholder')}
            data-testid="disc-question-text"
            rows={2}
          />
          <span id={declineHintId} className="ui-visually-hidden">
            {t('disc.question.declineHint')}
          </span>
        </>
      )}
    </ThreadCard>
  );
}

const NAV_PREV = '[data-testid="disc-question-nav-prev"]';
const NAV_NEXT = '[data-testid="disc-question-nav-next"]';

/** KT-2287 — « 2 / 3 » between previous and next: the room's other open cards
 *  are one click away, whatever lies between them in the thread. */
function QuestionNav({ question, pending }: { question: DiscussionQuestion; pending: readonly DiscussionQuestion[] }) {
  const { t } = useT();
  const reveal = useContext(QuestionRevealContext);
  const index = pending.findIndex(candidate => candidate.id === question.id);
  if (!reveal || index < 0 || pending.length < 2) return null;
  const previous = pending[index - 1];
  const next = pending[index + 1];
  return (
    <span className="disc-question-nav" role="group" aria-label={t('disc.question.navLabel')} data-testid="disc-question-nav">
      <button
        type="button"
        className="disc-question-nav-btn"
        disabled={!previous}
        onClick={() => previous && reveal(previous, [NAV_PREV, NAV_NEXT])}
        aria-label={t('disc.question.navPrevious')}
        title={t('disc.question.navPrevious')}
        data-testid="disc-question-nav-prev"
      >
        <ChevronLeft size={14} aria-hidden="true" />
      </button>
      <span className="disc-question-nav-position" data-testid="disc-question-nav-position">
        {t('disc.question.navPosition', index + 1, pending.length)}
      </span>
      <button
        type="button"
        className="disc-question-nav-btn"
        disabled={!next}
        onClick={() => next && reveal(next, [NAV_NEXT, NAV_PREV])}
        aria-label={t('disc.question.navNext')}
        title={t('disc.question.navNext')}
        data-testid="disc-question-nav-next"
      >
        <ChevronRight size={14} aria-hidden="true" />
      </button>
    </span>
  );
}

/** The folded line of a settled card: what was chosen or why it was refused,
 *  and who settled it. */
function questionSummary(
  question: DiscussionQuestion,
  t: (key: string, ...args: (string | number)[]) => string,
): string {
  if (question.state === 'cancelled') {
    const by = question.cancellation?.author_pseudo;
    const what = t(question.cancellation?.relayed_answers ? 'disc.question.declinedSilentlyRelayed' : 'disc.question.declinedSilently');
    return by ? `${what} — ${by}` : what;
  }
  if (question.state === 'withdrawn') return lastEvent(question, 'withdrawn')?.text ?? '';
  if (question.state === 'replaced') {
    return t('disc.question.replacedBy', lastEvent(question, 'replaced')?.replaced_by_key ?? '');
  }
  const answer = question.answer;
  if (!answer) return '';
  const chosen = question.options.filter(option => answer.selected_option_ids.includes(option.id)).map(option => option.label);
  const items = (answer.item_answers ?? []).flatMap(itemAnswer => {
    const item = (question.items ?? []).find(candidate => candidate.id === itemAnswer.item_id);
    const option = question.options.find(candidate => candidate.id === itemAnswer.selected_option_id);
    return item && option ? [`${item.label}: ${option.label}`] : [];
  });
  const parts = [...chosen, ...items, ...(answer.text ? [answer.text] : [])];
  if (parts.length === 0 && question.state === 'declined') parts.push(t('disc.question.declinedNoReason'));
  return `${parts.join(' · ')} — ${answer.author_pseudo}`;
}

/** A card refused without a message (KT-1955): that the agent was not told and
 *  nothing was launched, who refused it and when, and — when something was
 *  parked on it — that it does not resume. When it was the last card of an
 *  ended step's message, the earlier answers waited for it and were passed on
 *  then (KT-1401): the card says so instead of claiming nothing was sent. */
function CancelledSummary({ question }: { question: DiscussionQuestion }) {
  const { t, locale } = useT();
  const parked = question.resume !== null || question.task_ref !== null || isElevationCard(question);
  const relayed = question.cancellation?.relayed_answers === true;
  return (
    <div className="disc-question-answer" data-testid="disc-question-cancelled">
      <p className="disc-question-answer-text">
        {t(relayed ? 'disc.question.declinedSilentlyRelayed' : 'disc.question.declinedSilently')}
      </p>
      {question.cancellation && (
        <p className="disc-question-answer-meta" data-testid="disc-question-cancelled-by">
          {t(
            'disc.question.declinedBy',
            question.cancellation.author_pseudo,
            new Date(question.cancellation.cancelled_at).toLocaleString(locale),
          )}
        </p>
      )}
      {parked && (
        <p className="disc-question-context" data-testid="disc-question-cancelled-parked">
          {t('disc.question.declinedParked')}
        </p>
      )}
    </div>
  );
}

/** A card its author took back: why and where it was decided, or the card that
 *  took its place, with the answer that reached it too late. */
function TakenBackSummary({ question, questions }: {
  question: DiscussionQuestion;
  questions: readonly DiscussionQuestion[];
}) {
  const { t, locale } = useT();
  const reveal = useContext(QuestionRevealContext);
  const event = lastEvent(question, question.state === 'replaced' ? 'replaced' : 'withdrawn');
  const late = lastEvent(question, 'late_answer');
  const successor = questions.find(candidate => candidate.id === event?.replaced_by);
  const at = (value: string) => new Date(value).toLocaleString(locale);
  if (!event) return null;
  return (
    <div className="disc-question-answer" data-testid="disc-question-taken-back">
      {question.state === 'replaced' ? (
        <p className="disc-question-answer-text">
          {t('disc.question.replacedBy', successor?.question ?? event.replaced_by_key ?? '')}
          {successor && reveal && (
            <>
              {' '}
              <button
                type="button"
                className="disc-question-link"
                onClick={() => reveal(successor)}
                data-testid="disc-question-successor"
              >
                {t('disc.question.seeCard')}
              </button>
            </>
          )}
        </p>
      ) : (
        <>
          <p className="disc-question-answer-text">{event.text}</p>
          <p className="disc-question-context">{t('disc.question.decidedIn', event.decision_ref ?? '')}</p>
        </>
      )}
      <p className="disc-question-answer-meta">{t('disc.question.takenBackBy', event.actor, at(event.at))}</p>
      {!late && <p className="disc-question-context">{t('disc.question.takenBackNoDecision')}</p>}
      {late && (
        <p className="disc-question-context" data-testid="disc-question-late-answer">
          {t('disc.question.lateAnswer', late.actor, at(late.at), (late.text ?? '').replace(/^- /gm, ''))}
        </p>
      )}
    </div>
  );
}

// The answer is passed in rather than read back off the question: it is what
// decides this branch, and narrowing it at the call site keeps the assertion
// out of here entirely.
function AnsweredSummary({
  question,
  answer,
  declined,
}: {
  question: DiscussionQuestion;
  answer: DiscussionQuestionAnswer;
  declined: boolean;
}) {
  const { t, locale } = useT();
  const chosen = question.options.filter(option => answer.selected_option_ids.includes(option.id));
  const itemChoices = (answer.item_answers ?? []).flatMap(itemAnswer => {
    const item = (question.items ?? []).find(candidate => candidate.id === itemAnswer.item_id);
    const option = question.options.find(candidate => candidate.id === itemAnswer.selected_option_id);
    return item && option ? [{ item, option }] : [];
  });
  return (
    <div className="disc-question-answer" data-testid="disc-question-answer">
      {chosen.length > 0 && (
        <ul className="disc-question-chosen">
          {chosen.map(option => <li key={option.id}>{option.label}</li>)}
        </ul>
      )}
      {itemChoices.length > 0 && (
        <ul className="disc-question-chosen">
          {itemChoices.map(choice => (
            <li key={choice.item.id}>{choice.item.label}: {choice.option.label}</li>
          ))}
        </ul>
      )}
      {answer.text && <p className="disc-question-answer-text">{answer.text}</p>}
      {declined && !answer.text && (
        <p className="disc-question-answer-text">{t('disc.question.declinedNoReason')}</p>
      )}
      <p className="disc-question-answer-meta">
        {t(
          declined ? 'disc.question.declinedBy' : 'disc.question.answeredBy',
          answer.author_pseudo,
          new Date(answer.answered_at).toLocaleString(locale),
        )}
      </p>
    </div>
  );
}
