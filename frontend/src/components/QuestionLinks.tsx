// KT-2151 — a decision card is reached by its key: from its address, from a
// link in a message, or from the key written as inline code in its room.
import { useContext, useEffect, useRef, type ReactNode } from 'react';
import { useDiscussionQuestions, useQuestionWithKey } from '../lib/discussionQuestions';
import { openInApp } from '../lib/live-page-navigation';
import { QuestionRevealContext, QuestionRoomContext } from '../lib/questionReveal';
import { discussionQuestionPath, type DiscussionQuestionAddress } from '../lib/routes';
import { AppLink } from './AppLink';

const KEY = /^[A-Za-z0-9._-]{1,100}$/;

/** Inline code; the key of a card of the same room links to that card. */
export function MessageInlineCode({ className, children }: { className?: string | undefined; children?: ReactNode }) {
  const { discussionId } = useContext(QuestionRoomContext);
  const code = <code className={className}>{children}</code>;
  if (!discussionId || typeof children !== 'string' || !KEY.test(children)) return code;
  return <KeyLink discussionId={discussionId} cardKey={children}>{code}</KeyLink>;
}

const NO_ROOM = { discussionId: null, revealedCard: null };

/** The text of a link: a key in it stays plain, a link holds no other link. */
export function LinkText({ children }: { children?: ReactNode }) {
  return <QuestionRoomContext.Provider value={NO_ROOM}>{children}</QuestionRoomContext.Provider>;
}

function KeyLink({ discussionId, cardKey, children }: { discussionId: string; cardKey: string; children: ReactNode }) {
  const card = useQuestionWithKey(discussionId, cardKey);
  const reveal = useContext(QuestionRevealContext);
  if (!card || !reveal) return children;
  return (
    <AppLink
      to={discussionQuestionPath(discussionId, cardKey)}
      onNavigate={() => reveal(card)}
      className="disc-question-key-link"
      title={card.question}
      data-testid="disc-question-key-link"
    >
      {children}
    </AppLink>
  );
}

/** A link to a card, of this room or of another one. */
export function QuestionAddressLink({ address, children }: { address: DiscussionQuestionAddress; children?: ReactNode }) {
  const { discussionId } = useContext(QuestionRoomContext);
  const reveal = useContext(QuestionRevealContext);
  const here = address.discussionId === discussionId;
  const card = useQuestionWithKey(here ? discussionId : null, address.key);
  const path = discussionQuestionPath(address.discussionId, address.key);
  return (
    <AppLink to={path} onNavigate={() => { if (card && reveal) reveal(card); else openInApp(path); }}>
      {children}
    </AppLink>
  );
}

/** Brings the card the address names into view, once per navigation. */
export function QuestionAddressReveal({ discussionId, cardKey, token, onMissing }: {
  discussionId: string;
  cardKey: string;
  token: object | undefined;
  onMissing: () => void;
}) {
  const { questions, loading, error } = useDiscussionQuestions(discussionId);
  const reveal = useContext(QuestionRevealContext);
  const handled = useRef<{ token: object | undefined; cardKey: string } | null>(null);
  useEffect(() => {
    if (loading || error || !reveal) return;
    if (handled.current && handled.current.token === token && handled.current.cardKey === cardKey) return;
    handled.current = { token, cardKey };
    const card = questions.filter(question => question.key === cardKey).at(-1);
    if (card) reveal(card);
    else onMissing();
  }, [questions, loading, error, reveal, cardKey, token, onMissing]);
  return null;
}
