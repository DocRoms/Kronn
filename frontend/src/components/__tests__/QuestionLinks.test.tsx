import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';
import { QuestionRevealContext, QuestionRoomContext } from '../../lib/questionReveal';
import { I18nProvider } from '../../lib/I18nContext';
import { discussionQuestionPath, questionAddressOf } from '../../lib/routes';
import { MarkdownContent } from '../MessageBubble';
import { MessageInlineCode, QuestionAddressLink, QuestionAddressReveal } from '../QuestionLinks';

const { questions, openInApp } = vi.hoisted(() => ({ questions: vi.fn(), openInApp: vi.fn() }));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  const mock = buildApiMock();
  return { ...mock, discussions: { ...mock.discussions, questions } };
});
vi.mock('../../lib/live-page-navigation', () => ({ openInApp }));

const card = (id: string, key: string) => ({ id, key, question: `Question ${id}`, state: 'pending', source_message_id: `m-${id}` });
const reveal = vi.fn();
const inRoom = (children: ReactNode) => render(
  <I18nProvider><QuestionRoomContext.Provider value={{ discussionId: 'd1', revealedCard: null }}>
    <QuestionRevealContext.Provider value={reveal}>{children}</QuestionRevealContext.Provider>
  </QuestionRoomContext.Provider></I18nProvider>,
);

beforeEach(() => {
  vi.clearAllMocks();
  resetDiscussionQuestions();
  questions.mockResolvedValue({ questions: [card('old', 'quota'), card('new', 'quota')], pending_count: 1 });
});
afterEach(cleanup);

describe('a decision card reached by its key (KT-2151)', () => {
  it('links the key written as inline code to the latest card of the room', async () => {
    inRoom(<MessageInlineCode>quota</MessageInlineCode>);
    const link = await screen.findByTestId('disc-question-key-link');
    expect(link).toHaveAttribute('href', '/discussions/d1?question=quota');
    fireEvent.click(link);
    expect(reveal).toHaveBeenCalledWith(expect.objectContaining({ id: 'new' }));
  });

  it('leaves any other inline code as it is', async () => {
    inRoom(<><MessageInlineCode>quota</MessageInlineCode><MessageInlineCode>other</MessageInlineCode><MessageInlineCode>cargo test</MessageInlineCode></>);
    await screen.findByTestId('disc-question-key-link');
    expect(screen.getAllByTestId('disc-question-key-link')).toHaveLength(1);
    expect(screen.getByText('cargo test').closest('a')).toBeNull();
  });

  it('keeps the explicit destination of a link whose text is a key', async () => {
    inRoom(<><MarkdownContent content={'[`quota`](https://example.org/doc)'} /><MessageInlineCode>quota</MessageInlineCode></>);
    await screen.findByTestId('disc-question-key-link');
    const links = screen.getAllByRole('link');
    expect(links.map(link => link.getAttribute('href'))).toEqual(['https://example.org/doc', '/discussions/d1?question=quota']);
    expect(links[0]?.querySelector('a')).toBeNull();
  });

  it('opens the other room for a card that is not of this one', () => {
    inRoom(<QuestionAddressLink address={{ discussionId: 'd2', key: 'quota' }}>the card</QuestionAddressLink>);
    fireEvent.click(screen.getByText('the card'));
    expect(openInApp).toHaveBeenCalledWith('/discussions/d2?question=quota');
    expect(reveal).not.toHaveBeenCalled();
  });

  it('brings the card of the address into view once per navigation, or says it is missing', async () => {
    const missing = vi.fn();
    const first = {};
    const tree = (token: object, key: string) => (
      <QuestionRevealContext.Provider value={reveal}>
        <QuestionAddressReveal discussionId="d1" cardKey={key} token={token} onMissing={missing} />
      </QuestionRevealContext.Provider>
    );
    const view = render(tree(first, 'quota'));
    await waitFor(() => expect(reveal).toHaveBeenCalledOnce());
    view.rerender(tree(first, 'quota'));
    expect(reveal).toHaveBeenCalledOnce();
    view.rerender(tree({}, 'quota'));
    expect(reveal).toHaveBeenCalledTimes(2);
    view.rerender(tree({}, 'gone'));
    expect(missing).toHaveBeenCalledOnce();
  });

  it('reads back the address it writes and no other link', () => {
    expect(questionAddressOf(discussionQuestionPath('d 1', 'kt-1.a_b'))).toEqual({ discussionId: 'd 1', key: 'kt-1.a_b' });
    for (const href of [undefined, '/discussions/d1', '/discussions/d1?message=m', '/discussions/compare/r?question=k', '/tmp/a?question=k', 'https://x.io/discussions/d?question=k']) {
      expect(questionAddressOf(href)).toBeNull();
    }
  });
});
