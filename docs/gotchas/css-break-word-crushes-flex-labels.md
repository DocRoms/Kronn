# `word-break: break-word` crushes labels in a one-line flex row

`.disc-msg-bubble` sets `overflow-wrap: break-word; word-break: break-word`
[src: file: frontend/src/pages/DiscussionsPage.css:2147] so a long URL in a
message body wraps. The deprecated `word-break: break-word` behaves like
`overflow-wrap: anywhere`, which also shrinks an element's **min-content width
to a single letter**. A flex item's default `min-width: auto` is that
min-content width, so in a row that does not wrap every label can shrink until
each word breaks mid-letter (« Orc/hes/trat/eur », KT-2255; tables did the same
before KT-2051).

What holds:

- A row of labels inside a bubble wraps (`flex-wrap: wrap`), so pieces move to
  the next line before any of them shrinks.
- The header row resets `word-break: normal` and keeps
  `overflow-wrap: break-word`: that one breaks a word only when the word alone
  is wider than the line, and does not change min-content
  [src: file: frontend/src/pages/DiscussionsPage.css:2373].
- An item that may still shrink (`min-width: 0`) is only squeezed when it sits
  alone on its line, never next to another piece.

The rule is pinned by `frontend/src/components/__tests__/Message.test.tsx`
(« KT-2255 — every header wraps between its pieces »).
