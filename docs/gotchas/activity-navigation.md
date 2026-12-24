# Activity navigation: the permanent bell

## Stable navigation and live counts

Projects and Automation always navigate on the first activation, even while
audits or workflows run. Their counts remain passive badges. Since KT-1658 there
is ONE activity entry, a labelled bell outside the scrolling tabs, that opens the
activity panel. Tour anchors stay on the navigation tabs. The bell sets
`aria-controls` only while its panel exists. See
[ui-structure.md](../architecture/ui-structure.md) § Attention center for what the
panel lists.
[src: file: frontend/src/pages/Dashboard.tsx:803-817#data-tour-id]
[src: file: frontend/src/pages/Dashboard.tsx:879#ActivityBell]
[src: file: frontend/src/components/activity/ActivityBell.tsx:158#aria-controls]

## One side panel, not a popover (KT-2247)

The activity used to be a popover portaled under the bell. It closed on any click
in the page, so a run could not be followed while working. It is now lot 3's
shared side panel (`SidePanelShell`), the slot « Détails » uses: the shell that
opens closes the one already there, so the two never stack, and the newer one
keeps the page's docked column.
[src: file: frontend/src/components/activity/ActivityPanel.tsx:209#SidePanelShell]
[src: file: frontend/src/components/SidePanelShell.tsx:144-153#SIDE_PANEL_OPENED_EVENT@use]

Unpinned, the panel is a non-modal dialog: Escape, the cross or a press outside
closes it, and Escape returns the focus to what opened it. Pinned (from 640 px,
where the shell sits beside the page), it is a labelled complementary region that
stays open through clicks and navigation. The pin is kept in a UI preference.
Below 640 px the panel is full screen and has no pin.
[src: file: frontend/src/components/activity/ActivityPanel.tsx:111#keptOpen]
[src: file: frontend/src/components/activity/ActivityPanel.tsx:159-166#onPointerDown]
[src: file: frontend/src/components/SidePanelShell.tsx:69#landmark]
[src: file: frontend/src/components/activity/ActivityBell.tsx:25#ACTIVITY_PINNED_KEY]
[src: file: frontend/src/lib/uiPreferences.ts:56-57#activityPanelPinned]

Actions use a synchronous per-action ref guard as well as the disabled UI.
Failures show a localized alert on the row, permit an explicit retry and refresh
the parent's snapshot after settlement; they never navigate from the action button.
Coarse-pointer controls keep a 44px minimum target.
[src: file: frontend/src/components/activity/ActivityPanel.tsx:121#perform]
[src: file: frontend/src/components/activity/ActivityPanel.css:332#coarse]

## Regression evidence

The bell tests cover the side panel, Escape and focus, the unpinned and pinned
closing rules and the remembered pin. The shell test covers the shared slot. The
panel tests keep exact action arguments, synchronous duplicate prevention, visible
errors with retry, the three sections and an inventory of everything the popover
offered; the Dashboard tests keep the single-entry header and the always-navigating
tabs.
[src: file: frontend/src/components/activity/__tests__/ActivityBell.test.tsx:280-313#pinned]
[src: file: frontend/src/components/__tests__/SidePanelShell.test.tsx:483-484#KT-2247]
[src: file: frontend/src/components/activity/__tests__/ActivityPanel.test.tsx:183#double]
[src: file: frontend/src/components/activity/__tests__/ActivityPanel.test.tsx:399-400#inventory]
[src: file: frontend/src/pages/__tests__/Dashboard.navigation.test.tsx:188-240#bell]
[src: file: frontend/src/pages/__tests__/Dashboard.navigation.test.tsx:216-241#navigates]

The 0.13.0 Chromium qualification (390px touch and 1100px: containment, pointer
actionability, 44px targets, Escape isolation, cancellation error/retry, axe on the
navigation and open dialogs) ran against the two popovers this bell replaced. It is
NOT a qualification of the bell: re-run it before relying on those claims. It never
qualified a real backend cancellation or a provider. See the
[release evidence ledger](../releases/0.13.0-checklist.md).
