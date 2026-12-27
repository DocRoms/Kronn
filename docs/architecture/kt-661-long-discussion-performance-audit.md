# KT-661 — Long discussion performance audit

## Scope and evidence

The original KT-661 audit covered opening, rendering, scrolling and
streaming. KT-1344 moved discussion search to the server. KT-733 added a
synthetic benchmark and paged rendering. No user messages or database are
needed to reproduce the measurements.

## 2,000-message fixture (KT-733)

Run `node e2e/perf/transcript.mjs` from `frontend/` with Playwright's Chromium
installed. Set `CHROMIUM_PATH` to select an installed browser. The script builds
the production discussion page, alternating user and agent Markdown messages.
It intercepts every page request, serves the assets and fixture from memory
and blocks writes. It waits for the last message, idles for 30 seconds, then
requests garbage collection before reading Chromium DOM and JS heap counters.
[src: file: frontend/e2e/perf/transcript.mjs#getData]

One headless Chromium 159 run per build, at 1,440 × 900 on the same Mac.
The first run included the KT-1051 stream changes. Both runs preceded the
addition of the full-thread button. A concurrent Rust suite makes elapsed
time unreliable for comparison.

| Opening the same 2,000 messages | Before paging | With paging |
| --- | ---: | ---: |
| Mounted messages | 2,000 | 80 |
| DOM nodes (CDP) | 396,396 | 16,233 |
| Document elements | 203,300 | 8,419 |
| JS heap after collection (decimal MB) | 191.9 | 20.4 |
| Last message visible | Yes | Yes |

The full conversation still loads in memory. The user can mount all rows
for browser find or selection. The header exports the entire discussion by
ID in either view. Each measurement describes this fixture only.
[src: file: frontend/src/pages/DiscussionsPage.tsx#exportActiveDiscussion]
[src: file: frontend/src/hooks/useTranscriptWindow.ts#useTranscriptWindow]

## Observed paths and count-dependent work

### Opening and refresh

1. `GET /api/discussions/{id}` invokes `get_discussion`, then additionally
   obtains active dispatches, a partial response, and the message-target map.
   [src: file: backend/src/api/discussions/crud.rs#load_detail]
2. `get_discussion` loads every message for the selected discussion and derives
   both message counters by iterating that returned array.
   [src: file: backend/src/db/discussions.rs#list_messages]
3. `list_messages` selects the message content and other message fields for one
   discussion, ordered by `sort_order, timestamp`; it has no `LIMIT` or
   pagination clause. [src: file: backend/src/db/discussions.rs#list_messages]
   The `(discussion_id, sort_order)` unique index supports the first ordering
   key. [src: file: backend/src/db/sql/082_message_sequence.sql:14-15#idx_messages_discussion_sort_order_unique]
4. The frontend polls `GET /api/discussions/{id}/poll` on active-discussion
   changes, immediately and then every five seconds.
   [src: file: frontend/src/pages/DiscussionsPage.tsx#fetchActive]
   [src: file: frontend/src/pages/DiscussionsPage.tsx#reloadDiscussion]
   The server builds the complete detail on every poll and omits it only when
   its revision matches the one the client holds; a changed response replaces
   that discussion's cached detail object.
   [src: file: backend/src/api/discussions/crud.rs#poll]
   [src: file: frontend/src/pages/DiscussionsPage.tsx#reconcileLoadedDiscussion]
5. The detail response also queries all message targets belonging to the
   discussion and groups them in a map.
   [src: file: backend/src/db/discussions.rs#list_discussion_message_targets]
   This means the refresh payload and
   server-side deserialization can grow with both messages and addressed
   targets, independently of visible transcript rows.

### Transcript render and interaction

1. The transcript opens at the latest 80 grouped rows. Earlier and later
   pages replace those rows. Reply links, search hits and direct links
   select the page containing their target before scrolling to it.
   [src: file: frontend/src/hooks/useTranscriptWindow.ts#useTranscriptWindow]
   [src: file: frontend/src/pages/DiscussionsPage.tsx#transcriptElements]
   Each normal item creates a
   `MessageBubble`; tool groups create `ToolCallsGroup`.
   [src: file: frontend/src/pages/DiscussionsPage.tsx:4293-4352#MessageBubble]
2. Before mapping rows, the page filters notes, projects messages into
   conversation order and builds lookup maps, memoized per transcript change;
   the memoized element list then makes several more passes to calculate
   metadata and reply/turn anchors.
   [src: file: frontend/src/pages/DiscussionsPage.tsx#transcriptIndex]
   [src: file: frontend/src/pages/DiscussionsPage.tsx#transcriptElements]
3. The conversation-order projection maps every message and sorts the resulting
   array; resolving a reply chain can walk up to 16 links for an eligible row.
   [src: file: frontend/src/lib/messageTargets.ts#messagesInConversationOrder]
   Thus the sort is a
   demonstrated count-dependent operation, while its user-visible cost still
   requires measurement.
4. A `MessageBubble` passes normal text through `MessageBody`, which splits
   injected context and sends the content to `ReactMarkdown` with
   `remark-gfm` and `remark-emoji`.
   [src: file: frontend/src/components/MessageBubble.tsx#MessageBody]
   [src: file: frontend/src/components/MessageBubble.tsx:2469-2475#ReactMarkdown]
   A mounted message can first render as plain text and upgrade to Markdown
   near the viewport or when the browser is idle. Messages outside the
   current page skip this work until mounted.
   [src: file: frontend/src/components/MessageBubble.tsx#canDefer]
   There is a per-message
   200,000-character fallback that avoids this Markdown path for very large
   individual messages; it does not cap the count of ordinary messages.
   [src: file: frontend/src/components/MessageBubble.tsx#MAX_MARKDOWN_CHARS]
5. The active-detail change also triggers an effect that filters the complete
   array to mark the discussion seen.
   [src: file: frontend/src/pages/DiscussionsPage.tsx:2036-2050#markDiscussionSeen]
   The code-count refresh
   effect is similarly keyed to the message-array length.
   [src: file: frontend/src/pages/DiscussionsPage.tsx:2175-2202#setPendingFilesCount]

### Scrolling and streaming

1. On initial settling of a loaded discussion, `scrollToBottomSettled` writes
   `scrollTop = scrollHeight` on animation frames for up to 700 ms; the effect
   is reached after a non-empty message list loads.
   [src: file: frontend/src/pages/DiscussionsPage.tsx#bottomSettleRafRef]
   [src: file: frontend/src/pages/DiscussionsPage.tsx#lastSettledDiscIdRef]
2. For streaming content while stuck to the bottom, the page calls
   `scrollIntoView` no more often than once per 250 ms.
   [src: file: frontend/src/pages/DiscussionsPage.tsx#lastScrollRef]
3. Incoming stream chunks are buffered and flush at most once per animation
   frame into the discussion streaming map.
   [src: file: frontend/src/hooks/useRafBatchedStream.ts#useRafBatchedStream]
   The live reply receives deferred text and elapsed time through a context
   slot at its turn. Changes to these values leave the stored row projection
   intact. Search selects one message ID directly (KT-1051).
   [src: file: frontend/src/pages/DiscussionsPage.tsx#StreamingReplySlot]
   [src: file: frontend/src/pages/DiscussionsPage.tsx#transcriptElements]

## Findings and priorities

| Priority | Classification | Evidence-backed finding | Recommendation / risk |
| --- | --- | --- | --- |
| P0 | Observed | Every active-detail refresh loads the complete transcript server-side and returns all of it whenever anything changed, and active rooms refresh every 5 seconds. | I recommend testing an incremental or paged detail contract first. Risks: preserving bottom anchoring, global search result navigation, reply links, tool-group boundaries, and a stream that becomes durable between pages. |
| P0 | Mitigated in KT-733 | The DOM contains a bounded page of grouped rows. A single row can still hold a long message or many tool calls. | Retain tests for variable Markdown and media heights, keyboard focus, date separators, collapsed tool cards and navigation targets. |
| P1 | Observed | Each transcript change recomputes collection projections and maps; the ordering projection sorts the message collection. | I recommend profiling the existing memoized derived transcript data after a baseline. Risk: stale maps or incorrect order when a late reply belongs to an older turn. |
| P2 | Observed mitigation | Streaming updates are animation-frame batched, the Markdown input is deferred, and stream auto-scroll is throttled. | I recommend retaining these behaviours in every experiment. Risk: changing batching or anchoring can produce dropped-looking output, delayed text, or unwanted scroll jumps. |

The priority labels are recommendations based on demonstrated count-dependent
work and functional blast radius, not measured latency rankings.

## Validation plan before and after any implementation

Create an isolated, deterministic fixture that contains no real discussion
content. Run each scenario in a fresh browser/profile and record browser
version, hardware/OS, build revision, repetitions, medians, and spread.

| Fixture | Shape | Repetitions and observations |
| --- | --- | --- |
| Small | 20 synthetic messages, short plain and Markdown bodies | At least 10 cold opens and 10 active refreshes; capture request bytes, detail parse/commit timing, long-task count, DOM-row count, heap, and bottom-anchor correctness. |
| Medium | 200 synthetic messages, deterministic mix of user/agent/system, tool groups, replies, and date boundaries | Same collection, plus navigation (global-search target, reply/backlink) to an early, middle, and late message. |
| Long | 2,000+ synthetic messages, same deterministic shape; include ordinary Markdown, collapsed tools, a bounded number of attachments/cards, and reply chains no deeper than the supported 16-hop traversal | Same collection, plus cold-open settle, scroll from top/middle/bottom, streamed response arrival while at bottom and while reading history, and resize/font/image late-layout checks. |

For every candidate change, retain the following acceptance checks:

- Initial open reaches the latest message when no explicit search target is
  active, and does not override a user who has scrolled away.
- A streamed reply remains visible in order, is not duplicated by the durable
  reload, and does not force-scroll a reader of older rows.
- Navigating to a global-search target moves to it whether the row is initially
  mounted or not.
- Tool groups, date separators, reply/backlink navigation, cards, and note
  visibility preserve their present relative order.
- Compare small, medium, and long fixture metrics before/after; reject a change
  that improves the long fixture by regressing the small/medium interaction or
  any acceptance check.

## Limits

- No timing is claimed: no source-level reading can substitute for browser,
  database, and payload measurements on a representative fixture.
- This audit did not open, read, export, or copy a user discussion transcript.
- This audit did not run a Rust build, start/restart a provider or MAIN, modify
  production/test/gate code, or add an optimization to a release.
