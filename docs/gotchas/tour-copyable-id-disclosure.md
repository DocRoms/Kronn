# Copyable-ID tour anchor

The copyable id is **never** behind « Détails » (KT-1530; KT-1344 had moved it
into the side panel and the owner reverted that). It sits right after the title
on the discussion, automation (workflow) and Artifact headers, so people can
click it to mention the object to an agent.

- Discussion: `DetailHeader` renders the `idChip` slot after the title (and
  its favourite); `ChatHeader` fills it with `DiscussionIdPill`, which carries
  the `data-tour-id="discussion-id-pill"` anchor.
  [src: file: frontend/src/components/ChatHeader.tsx:300#DiscussionIdPill] [src: file: frontend/src/components/DiscussionIdPill.tsx:43#discussion-id-pill]
- Artifact: the same slot holds a `CopyIdPill`.
  [src: file: frontend/src/pages/PagesPage.tsx:1502#CopyIdPill]
- Workflow: `.wf-id-pill` in the same slot of `WorkflowDetail`.
  [src: file: frontend/src/components/workflows/WorkflowDetail.tsx:2014#wf-id-pill]

The required `copyable-ids` guided-tour step therefore opens nothing: the anchor
is already on screen, and `revealCopyableIds` only brings the latest message id
into view for the second spotlight. Keep the step required — the tour provider
records a missing required selector as skipped, not as content that was shown.
[src: file: frontend/src/components/tour/tourSteps.ts:298-316#revealCopyableIds] [src: file: frontend/src/components/tour/tourSteps.ts:533-542#copyable-ids]

Do not move the id back into the « Détails » panel: `DiscussionDetailsSection`
and the Artifact « Détails » tab deliberately do not render it.

## Header actions

Every detail header is `DetailHeader` (KT-1898): the screen's one primary
action, at most two neutral secondary ones, « Détails » (`PanelRightOpen`
icon, opens the page's vertical side panel) and the « … » menu, Delete last.
The discussion has no solid button (Send is its primary action) and Invite is
neutral; on an Artifact, Open is primary, Sync and Export are secondary, and
the side panel has two tabs (Linked workflows / Info), with no folded third row and no
`localStorage` memory.
