import { useState } from 'react';
import { MessageCircleQuestionMark, Send } from 'lucide-react';
import { ThreadCard } from './ui/ThreadCard';
import type { AgentQuestion } from '../lib/agent-question-parse';
import { shortcutLabel } from '../lib/platformKeys';
import { composeAnswers } from '../lib/agent-question-parse';

interface Props {
  /** Parsed questions from the latest agent message. Rendered in source order. */
  questions: AgentQuestion[];
  /**
   * Discussion id — used as a cache key so answers don't leak between
   * discussions when the user switches. Switching to a disc whose last agent
   * message has questions resets the inputs.
   */
  discussionId: string;
  /**
   * Called with the composed `var: value` reply string. Caller routes it
   * through the normal send-message flow (same pathway as ChatInput).
   */
  onSubmit: (reply: string) => void;
  /** i18n accessor — decoupled to keep this component test-friendly. */
  t: (key: string, ...args: (string | number)[]) => string;
}

/**
 * Mini-form surfaced above ChatInput when the agent's last message contains
 * structured `{{var}}: question` entries. Lets the user answer each one in
 * its own field; a single Send button assembles `var: value` lines and
 * forwards them through the normal send flow.
 *
 * The regular ChatInput stays visible alongside the form — the user can
 * ignore the structured path entirely and type a free-form reply.
 */
export function AgentQuestionForm({ questions, discussionId, onSubmit, t }: Props) {
  const signature = `${discussionId}:${questions.map(q => q.var).join(',')}`;
  return (
    <AgentQuestionFields
      key={signature}
      questions={questions}
      discussionId={discussionId}
      onSubmit={onSubmit}
      t={t}
    />
  );
}

function AgentQuestionFields({ questions, onSubmit, t }: Props) {
  const [answers, setAnswers] = useState<Record<string, string>>({});

  const allRequired = questions.every(q => (answers[q.var] ?? '').trim().length > 0);

  const handleSubmit = () => {
    const reply = composeAnswers(questions, answers);
    if (!reply) return;
    onSubmit(reply);
  };

  // KT-1903 — Ctrl/Cmd+Enter in a field is the card's: it runs the primary.
  return (
    <ThreadCard
      kind="agent-questions"
      className="agent-question-form"
      testId="agent-question-form"
      icon={<MessageCircleQuestionMark />}
      title={t('agentQuestions.title')}
      state="pending"
      stateLabel={t('ui.threadCard.state.pending')}
      footerNote={<span className="agent-question-form-shortcut">{shortcutLabel('modEnter', t)}</span>}
      primary={{
        label: t('agentQuestions.submit'),
        icon: <Send />,
        onClick: handleSubmit,
        disabled: !allRequired,
        buttonProps: { title: allRequired ? t('agentQuestions.submit') : t('agentQuestions.fillAll') },
      }}
    >
      <p className="agent-question-form-hint">{t('agentQuestions.hint')}</p>
      <div className="agent-question-form-fields">
        {questions.map(q => (
          <label key={q.var} className="agent-question-form-field">
            <span className="agent-question-form-label">
              <code>{q.var}</code> — {q.question}
            </span>
            <input
              type="text"
              className="agent-question-form-input"
              value={answers[q.var] ?? ''}
              onChange={e => setAnswers(prev => ({ ...prev, [q.var]: e.target.value }))}
              placeholder={q.question}
              aria-label={q.question}
            />
          </label>
        ))}
      </div>
    </ThreadCard>
  );
}
