// #1076 — the answers chosen on screen and not sent yet. Each card keeps its
// own draft; this store lets one card send every draft of its message, so the
// agent that asked takes one turn instead of one per card.
import { useCallback, useSyncExternalStore } from 'react';
import type { DiscussionQuestion, DiscussionQuestionBatchAnswer } from '../types/generated';

interface Draft {
  messageId: string;
  answer: DiscussionQuestionBatchAnswer;
}

const drafts = new Map<string, Draft>();
const listeners = new Set<() => void>();

function changed() {
  listeners.forEach(listener => listener());
}

/** Holds a card's answer until it is sent, cleared or off screen. Returns the
 *  release. */
export function holdDraft(messageId: string, answer: DiscussionQuestionBatchAnswer): () => void {
  const draft = { messageId, answer };
  drafts.set(answer.question_id, draft);
  changed();
  return () => {
    if (drafts.get(answer.question_id) !== draft) return;
    drafts.delete(answer.question_id);
    changed();
  };
}

export function draftsOf(messageId: string): DiscussionQuestionBatchAnswer[] {
  return [...drafts.values()].filter(draft => draft.messageId === messageId).map(draft => draft.answer);
}

export function useDraftCount(messageId: string): number {
  const subscribe = useCallback((listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  }, []);
  const count = () => draftsOf(messageId).length;
  return useSyncExternalStore(subscribe, count, count);
}

/** Cards Kronn acts on keep their own confirmation: the server refuses them in
 *  a batch (`answered_on_its_own`). */
export function canAnswerTogether(question: DiscussionQuestion): boolean {
  return !/^(kronn-mcp-|kronn-ceiling-|cross-audit\.)/.test(question.key)
    && !/^orch-/.test(question.source_message_id)
    && !/^audit-(td|briefing:)/.test(question.task_ref ?? '');
}
