// KT-2287 — a decision card brings another one of its room into view.
import { createContext } from 'react';
import type { DiscussionQuestion } from '../types/generated';

/** Scrolls to `question`'s card, then focuses the first enabled match of
 *  `focusSelectors` inside it. Null outside a discussion thread. */
export type RevealQuestion = (question: DiscussionQuestion, focusSelectors?: readonly string[]) => void;

export const QuestionRevealContext = createContext<RevealQuestion | null>(null);

/** The card's own selector, shared by the banner and the card. */
export const questionCardSelector = (questionId: string) => `[data-testid="disc-question-${questionId}"]`;
