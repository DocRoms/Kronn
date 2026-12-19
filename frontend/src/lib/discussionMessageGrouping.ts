// 0.8.6 phase 4 — Pure grouping algorithm for the discussion message list.
//
// Walks `messages` chronologically and folds consecutive `[kronn-internal:]`
// / `[agent-native:]` System messages into one logical "tool group" that
// the renderer wraps in a single collapsible banner. Everything else
// (User / Agent / non-tool System) renders as its own message bubble.
//
// Extracted from DiscussionsPage's inline fold so unit tests can pin the
// algorithm (audit gap #5, 2026-05-22). Before the extraction, the
// grouping ran inside a multi-page JSX block — a refactor could break
// the "tool group renders BEFORE the next non-tool message" position,
// making the disc transcript visually nonsensical, and no test would
// catch it.

import type { DiscussionMessage } from '../types/generated';
import { localCalendarDayKey } from './discussionDates';
import { isKronnToolMessage, parseKronnToolMessage } from './kronnToolParser';

export type DiscussionRenderItem =
  | {
      kind: 'message';
      msg: DiscussionMessage;
      /** Index in the original messages array — preserved so the
       *  renderer can pass it as the `idx` prop. */
      idx: number;
      /** Saved calls for this response, including unambiguous older traces. */
      tools?: DiscussionMessage[];
    }
  | {
      kind: 'tool-group';
      /** Consecutive `[kronn-internal:]` / `[agent-native:]` System
       *  messages bundled into one banner. Always non-empty. */
      messages: DiscussionMessage[];
    };

export interface GroupingOptions {
  /** Caller's hook for hiding the auto-generated User message of
   *  Briefing / Validation / Bootstrap discs. Idx-only predicate so
   *  the pure fn doesn't need to know the disc title heuristics. */
  isAutoPrompt?: (idx: number) => boolean;
}

/**
 * Fold the message list into render items :
 *   - User / Agent / non-tool System → `{kind: 'message', msg, idx}`
 *   - Consecutive `[kronn-internal:]` / `[agent-native:]` System
 *     messages → ONE `{kind: 'tool-group', messages: [...]}` placed
 *     BEFORE the next non-tool message
 *   - A tool group at the very end of the list (no following non-tool
 *     message) is still emitted via a tail flush
 *
 * Pure : no DOM, no side effects, deterministic on input.
 */
export function groupMessagesWithToolFold(
  messages: DiscussionMessage[],
  options: GroupingOptions = {},
): DiscussionRenderItem[] {
  const { isAutoPrompt } = options;
  const items: DiscussionRenderItem[] = [];
  let toolBuffer: DiscussionMessage[] = [];

  // New traces point directly to the response. Older versions only recorded
  // its trigger. A shared prompt never identifies one of several responders.
  const byId = new Map(messages.map(message => [message.id, message]));
  const onlyReply = new Map<string, DiscussionMessage | null>();
  for (const msg of messages) {
    if (msg.role !== 'Agent' || msg.channel !== 'main' || !msg.reply_to_message_id) continue;
    const parent = msg.reply_to_message_id;
    onlyReply.set(parent, onlyReply.has(parent) ? null : msg);
  }
  const toolsByReply = new Map<string, DiscussionMessage[]>();
  const attached = new Set<string>();
  for (const msg of messages) {
    if (msg.role !== 'System' || msg.channel !== 'main' || !msg.reply_to_message_id
      || !parseKronnToolMessage(msg.content)) continue;
    const parent = byId.get(msg.reply_to_message_id);
    if (!parent || parent.channel !== 'main') continue;
    const reply = parent.role === 'Agent' ? parent : parent.role === 'User' ? onlyReply.get(parent.id) : null;
    if (!reply || reply.channel !== 'main') continue;
    const calls = toolsByReply.get(reply.id) ?? [];
    calls.push(msg);
    toolsByReply.set(reply.id, calls);
    attached.add(msg.id);
  }

  const flushToolBuffer = () => {
    if (toolBuffer.length === 0) return;
    items.push({ kind: 'tool-group', messages: toolBuffer });
    toolBuffer = [];
  };

  for (let idx = 0; idx < messages.length; idx++) {
    const msg = messages[idx];
    if (isAutoPrompt?.(idx) || attached.has(msg.id)) continue;
    if (msg.role === 'System' && isKronnToolMessage(msg.content)) {
      const previousTool = toolBuffer.at(-1);
      const previousDayKey = previousTool ? localCalendarDayKey(previousTool.timestamp) : null;
      const currentDayKey = localCalendarDayKey(msg.timestamp);
      if (previousTool && (previousTool.channel !== msg.channel
        || previousTool.reply_to_message_id !== msg.reply_to_message_id
        || (previousDayKey !== null && currentDayKey !== null && previousDayKey !== currentDayKey))) {
        flushToolBuffer();
      }
      toolBuffer.push(msg);
      continue;
    }
    // Non-tool message → flush the current buffer FIRST (so the banner
    // renders above this message) then push the message itself.
    flushToolBuffer();
    const tools = toolsByReply.get(msg.id);
    items.push({ kind: 'message', msg, idx, ...(tools ? { tools } : {}) });
  }
  // Tail flush — covers the rare edge case of a disc that ends on tool
  // calls without a final agent / user message.
  flushToolBuffer();

  return items;
}
