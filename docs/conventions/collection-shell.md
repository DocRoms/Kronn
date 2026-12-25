# Collection shell accessibility and persistence contract

Projects, Discussions, Plugins, Artifacts, Planning, and Automations compose the
shared collection shell, while retaining their domain data and detail actions.
The shell draws the list bar, the rows and the sections from the data each page
gives; no page renders its own list.
[src: file: frontend/src/components/ProjectList.tsx:412-438#CollectionShell]
[src: file: frontend/src/components/DiscussionSidebar.tsx:1292-1317#CollectionShell]
[src: file: frontend/src/components/plugins/PluginCollectionView.tsx:159-205#CollectionShell]
[src: file: frontend/src/pages/PagesPage.tsx:1297-1313#CollectionShell]
[src: file: frontend/src/pages/PlanningPage.tsx:565-593#CollectionShell]
[src: file: frontend/src/pages/WorkflowsPage.tsx:3259#CollectionShell]

## Shared interaction contract

| Concern | Rule and source |
| --- | --- |
| List bar | Title and count, the page's own actions (`headerActions`), the `+` (`createAction`, never solid), the "…" menu and the collapse button; under it the search with the Filter button. [src: file: frontend/src/components/CollectionShell.tsx:776-812#createAction] [src: file: frontend/src/components/CollectionShell.tsx:815-844#SearchField] |
| Rows | One `CollectionRow` per item, drawn from the page's `row` getters: title, markers, badges, one meta line, a status, an accessory, the star, and a "…" menu whose one destructive entry comes last. `isSelectable` false keeps a row out of a bulk selection. [src: file: frontend/src/components/CollectionRow.tsx:53-75#CollectionRowModel] [src: file: frontend/src/components/CollectionShell.tsx:601-622#renderRow] |
| Dense rows | Keep the name and short counts together. A status that cannot fit moves below them. Descriptive badges use the compact `StatusBadge` and wrap below the metadata in every collection. Projects distinguish technical debt, obsolete docs and incomplete docs. [src: file: frontend/src/components/CollectionRow.tsx:218-266#collection-row-alerts] [src: file: frontend/src/components/CollectionRow.css:88-106#collection-row-name] [src: file: frontend/src/components/ui/StatusBadge.css:25-32#data-size] [src: file: frontend/src/components/ProjectList.tsx:327-340#placeholder_docs] |
| Sections | `sections` builds the groups from the filtered items: counted, collapsible, nested, capped with a "show more". The collapsed state goes through `persistence.collapsedSections` / `onToggleSection`, or a section's own `collapsed` / `onToggle`; without either, the shell keeps it for the session. [src: file: frontend/src/components/CollectionSection.tsx:22-61#CollectionSection] [src: file: frontend/src/components/CollectionShell.tsx:580-592#isSectionCollapsed] |
| Search, filters, sort | The search matches `getSearchText` (the label by default), unless `filterQuery` is false because the page or the server searches itself. A filter is declared only in `filters`: a choice (`options`) or an on/off switch, in one Filter popover after "Favourites only"; a filter in force shows as a removable chip, with "Clear filters". The shell applies a filter's `matches`; without it the page applies it (`itemFilter`, a server query). `sorts` become a "Sort by" group of the "…" menu with a reverse toggle; the page orders `items`. [src: file: frontend/src/components/CollectionShell.tsx:28-50#CollectionFilterGroup] [src: file: frontend/src/components/CollectionShell.tsx:447-461#visibleItems] [src: file: frontend/src/components/CollectionShell.tsx:847-874#filtersOpen] [src: file: frontend/src/components/CollectionShell.tsx:695-708#sortActions] |
| Persistence | The shell stores nothing: `persistence` carries the query, "Favourites only", the filter values, the sort and the collapsed sections. `useCollectionView(page)` keeps "Favourites only", the filters and the sort under `kronn:collection-view:<page>`, synced with the server UI preferences; the search text is not kept. [src: file: frontend/src/components/CollectionShell.tsx:52-71#CollectionPersistence] [src: file: frontend/src/hooks/useCollectionView.ts:6-12#CollectionView] [src: file: frontend/src/hooks/useCollectionView.ts:15#COLLECTION_VIEW_PREFIX] [src: file: frontend/src/lib/uiPreferences.ts:65-67#SYNCED_PREFIXES] The list's open state is the page's too, held with `useCollectionSidebarOpen` (or `usePersistentSidebarOpen`, which adds the desktop rail persistence): on a phone, where the list is a drawer over the item, an address that names an item opens on it with the list closed, the bare address opens on the list, and an item named from outside the list (a link, Back) closes it; closed, every list shows the same opener, `sidebarOnly` pages included (KT-2320). [src: file: frontend/src/hooks/usePersistentSidebarOpen.ts:19-27#useCollectionSidebarOpen] [src: file: frontend/src/components/CollectionShell.tsx:936-939#mobileOpener@use] |
| Keyboard and focus | `/` targets search outside editable controls; arrows, Home, and End move between enabled visible rows. [src: file: frontend/src/components/CollectionShell.tsx:547-557#handleGlobalSearchShortcut] [src: file: frontend/src/components/CollectionShell.tsx:645-674#onSidebarKeyDown] |
| Accessible state | The sidebar and search have labels; the search declares `/`, the open row exposes `aria-current`, and a row's selection control is a checkbox named after the row. [src: file: frontend/src/components/CollectionShell.tsx:786-787#sidebar] [src: file: frontend/src/components/CollectionShell.tsx:836-841#aria-keyshortcuts] [src: file: frontend/src/components/CollectionRow.tsx:205-214#aria-current] |
| Selection | "…" > Select enters the one selection mode when the page passes `selectedIds`, `onSelectedIdsChange` and `actions`. The rows show their checkbox and a click toggles it (Shift+click selects a range); a bar under the list holds the live count, the actions and Cancel. The focus moves to the first box; Escape or Cancel leaves and gives it back to "…". An action with `confirm` asks in a `ConfirmDialog` naming the first three titles and how many more; `choices` makes it a menu. A failed action keeps the selection, and ids that leave `items` are pruned. [src: file: frontend/src/components/CollectionShell.tsx:397#canSelect] [src: file: frontend/src/components/CollectionShell.tsx:467-499#enterSelectionMode] [src: file: frontend/src/components/CollectionShell.tsx:622-652#toggleMultiSelection] [src: file: frontend/src/components/CollectionShell.tsx:760-769#confirmRequest] [src: file: frontend/src/components/CollectionShell.tsx:905-911#selectionMode] [src: file: frontend/src/components/CollectionShell.tsx:166-172#pruneCollectionSelection] |
| Dismissal | The action menu focuses its first enabled item; Escape and outside dismissal restore its trigger. The Filter popover closes the same way and gives the focus back to its button. Mobile Escape and item selection use the same collapse path, which restores focus to the opener. [src: file: frontend/src/components/CollectionShell.tsx:428-431#closeMenu] [src: file: frontend/src/components/CollectionShell.tsx:322-339#CollectionSidebarRail] [src: file: frontend/src/components/CollectionShell.tsx:492-508#closeMenu@use] [src: file: frontend/src/components/CollectionShell.tsx:509-533#filtersOpen] [src: file: frontend/src/components/CollectionShell.tsx:560-569#closeMobileSidebar] [src: file: frontend/src/components/CollectionShell.tsx:568-572#selectItem] [src: file: frontend/src/components/CollectionShell.tsx:435-439#collapseSidebar] |
| Empty state | The page gives the words of `empty` (first use, no result, nothing selected); the shell draws each with `EmptyState` and its action (`createAction`, or clear the search and filters), a loader while `loadState` is loading, and nothing once it failed. A `sidebarOnly` page draws the nothing-selected state itself. [src: file: frontend/src/components/CollectionShell.tsx:771-782#emptyList] [src: file: frontend/src/components/CollectionShell.tsx:941-946#nothingSelected] |

## Discussion tree

Nested groups use one indentation step per parent. A vertical guide connects
each nested header to its last visible child, including the control for older
rows. [src: file: frontend/src/components/CollectionSection.css:143-160#collection-section]

In projects with both kinds of discussion, conversations come first and
executions form a separate, initially closed group. The two counts include
delegated discussions. The tooltip breaks down each total.
[src: file: frontend/src/components/DiscussionSidebar.tsx:888-907#projectExecutions]
[src: file: frontend/src/components/DiscussionSidebar.tsx:651-661#branchCounts]

A live task, selection or link can open the path to a run. Its chevrons
remain usable. Delegated discussions belong to their parent even inside a
batch. Multiple completed or cancelled tasks start folded when idle.
[src: file: frontend/src/components/DiscussionSidebar.tsx:638-675#executionFold]
[src: file: frontend/src/components/DiscussionSidebar.tsx:830-837#withExecChildren@use]

## Six-family surface matrix

| Surface | Keyboard / ARIA | Closure | Persistence | Selection |
| --- | --- | --- | --- | --- |
| Projects | Multi-select project rows use checkbox semantics and names. [src: file: frontend/src/components/ProjectList.tsx:463-464#selectedIds] | Shared menu/sidebar dismissal. [src: file: frontend/src/components/CollectionShell.tsx:492-508#closeMenu@use] | A favorite is the project's `pinned`; `useCollectionView` keeps the filter and the sort; collapsed sections are stored locally. [src: file: frontend/src/components/ProjectList.tsx:133-142#useObjectPins] [src: file: frontend/src/components/ProjectList.tsx:127#useCollectionView] [src: file: frontend/src/components/ProjectList.tsx:134#collapsedSections] | Local state; shell-pruned. [src: file: frontend/src/components/ProjectList.tsx:133#selectedIds] |
| Discussions | The shell receives selected identifiers and global keyboard search. [src: file: frontend/src/components/DiscussionSidebar.tsx:1326-1334#globalSearchShortcut] | The "…" menu and each batch run's section menu (`Menu`) close on Escape and restore their triggers. [src: file: frontend/src/components/CollectionShell.tsx:492-508#closeMenu@use] [src: file: frontend/src/components/DiscussionSidebar.tsx:835-837#actionsLabel] [src: file: frontend/src/components/ui/Menu.tsx:54-59#Escape] | A favorite is the discussion's `pinned`; `useCollectionView` keeps "Favourites only" and the source filter; the page stores the collapsed groups and hands them to the shell; the search is local. [src: file: frontend/src/components/DiscussionSidebar.tsx:622-623#isFavorite] [src: file: frontend/src/components/DiscussionSidebar.tsx:258#useCollectionView] [src: file: frontend/src/components/DiscussionSidebar.tsx:1315-1324#collapsedSections] [src: file: frontend/src/pages/DiscussionsPage.tsx:1116-1117#collapsedDiscGroups] | Local state; shell-pruned. [src: file: frontend/src/components/DiscussionSidebar.tsx:282#selectedIds] [src: file: frontend/src/components/DiscussionSidebar.tsx:1327-1328#onSelectedIdsChange] |
| Plugins | The add-plugin panel is a modal dialog. [src: file: frontend/src/components/plugins/AddPluginModal.tsx:116-123] | Its close button/backdrop invoke the page reset path; shared menu/sidebar dismissal also applies. [src: file: frontend/src/components/plugins/AddPluginModal.tsx:108-131] [src: file: frontend/src/components/CollectionShell.tsx:492-508#closeMenu@use] | A favorite is the configuration's `pinned`; `useCollectionView` keeps the filters and the sort (the former keys are read once); collapsed groups are stored locally. [src: file: frontend/src/components/plugins/usePluginListState.ts:106-115#useObjectPins] [src: file: frontend/src/components/plugins/usePluginListState.ts:80-83#useCollectionView] [src: file: frontend/src/components/plugins/usePluginListState.ts:106#collapsedMcpGroups] | Local state; shell-pruned. [src: file: frontend/src/components/plugins/usePluginListState.ts:107#selectedConfigIds] |
| Artifacts | In selection mode the shell's rows show a checkbox named after the Artifact, and a click toggles it instead of opening the Artifact. [src: file: frontend/src/components/CollectionRow.tsx:186-202#pickable@use] [src: file: frontend/src/components/CollectionRow.tsx:194-201#checkbox] | Shared mobile/sidebar dismissal; page-specific dialogs own their closure. [src: file: frontend/src/components/CollectionShell.tsx:560-569#closeMobileSidebar] | The search is local; `useCollectionView` keeps "Favourites only"; validated collapsed sections are stored locally. [src: file: frontend/src/pages/PagesPage.tsx:266-268#useCollectionView] [src: file: frontend/src/pages/PagesPage.tsx:141-149#readCollapsedPageSections] [src: file: frontend/src/pages/PagesPage.tsx:101#PAGE_COLLAPSED_STORAGE_KEY] | Local state; shell-pruned. [src: file: frontend/src/pages/PagesPage.tsx:270#selectedIds] [src: file: frontend/src/pages/PagesPage.tsx:1323#onSelectedIdsChange] |
| Planning | The shell receives task labels, selection and selection callbacks. [src: file: frontend/src/pages/PlanningPage.tsx:619#getLabel] | The create panel is modal and routes keyboard events to its handler. [src: file: frontend/src/pages/PlanningPage.tsx:340-348#handleCreateModalKeyDown] | A favorite is the task's `pinned`, so a filtered or paginated response cannot lose one; `useCollectionView` keeps the filters, which the server applies; collapsed sections are local. [src: file: frontend/src/pages/PlanningPage.tsx:374-380#useObjectPins] [src: file: frontend/src/pages/PlanningPage.tsx:152#useCollectionView] [src: file: frontend/src/pages/PlanningPage.tsx:97#PLANNING_COLLAPSED_STORAGE_KEY] | Local state; shell-pruned. [src: file: frontend/src/pages/PlanningPage.tsx:184#selectedIds] [src: file: frontend/src/pages/PlanningPage.tsx:636#onSelectedIdsChange] |
| Automations | The shell receives its open resource as `selectedId`. [src: file: frontend/src/pages/WorkflowsPage.tsx:3028#openAutomationId] | The actions panel closes on Escape and is a modal dialog. [src: file: frontend/src/pages/WorkflowsPage.tsx:785-792#closeOnEscape] [src: file: frontend/src/pages/WorkflowsPage.tsx:3394-3400#aria-modal] | `useCollectionView` keeps the filters but the type, and the sort; navigation, "Group by" and valid collapsed-group state are restored locally. [src: file: frontend/src/pages/WorkflowsPage.tsx:368#useCollectionView] [src: file: frontend/src/pages/WorkflowsPage.tsx:227-237#readCollapsedAutomationSections] [src: file: frontend/src/lib/automationNavigation.ts:20-33#readAutomationLastVisit] | Local `automationSelection` state, shell-pruned; the bulk delete throws when a deletion fails, so the shell keeps the selection. [src: file: frontend/src/pages/WorkflowsPage.tsx:2085#automationSelection] [src: file: frontend/src/pages/WorkflowsPage.tsx:3292#onSelectedIdsChange] [src: file: frontend/src/pages/WorkflowsPage.tsx:3297-3311#failures] [src: file: frontend/src/components/CollectionShell.tsx:481-493#executeAction] |

## Visual review matrix

The review matrix is executed through each surface's rendered component or
page suite. It does not use a source-text inspection or a generic
`CollectionShell` fixture as adapter evidence.

| Surface | Desktop and narrow viewport | Empty state | Selection | Open menu |
| --- | --- | --- | --- | --- |
| Discussions | Desktop collapse: [src: file: frontend/src/components/__tests__/DiscussionSidebar.bulkActions.test.tsx:77-84]. Narrow sidebar and close path: [src: file: frontend/src/components/__tests__/DiscussionSidebar.bulkActions.test.tsx:109-124]. | Narrow empty list: [src: file: frontend/src/components/__tests__/DiscussionSidebar.bulkActions.test.tsx:112-122]. | Narrow bulk selection: [src: file: frontend/src/components/__tests__/DiscussionSidebar.bulkActions.test.tsx:126-131]. | Narrow header action disclosure: [src: file: frontend/src/components/__tests__/DiscussionSidebar.bulkActions.test.tsx:126-128]. |
| Automations | Desktop collapse: [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:430-440]. Narrow rail: [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:361-374]. | Narrow empty resources: [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:350-352]. | Narrow selected workflow: [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:362-368]. | Narrow action dialog: [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:369-372]. |
| Artifacts | Desktop collapse: [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:570-581]. Narrow rail: [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:1439-1443]. | Narrow empty list: [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:1430-1433]. | Narrow checkbox selection: [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:1444-1447]. | Narrow mosaic menu: [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:1448-1449]. |
| Projects | Desktop sidebar: [src: file: frontend/src/components/__tests__/ProjectList.missing-path.test.tsx:99-109]. Narrow rail: [src: file: frontend/src/components/__tests__/ProjectList.missing-path.test.tsx:145-167]. | Narrow empty list: [src: file: frontend/src/components/__tests__/ProjectList.missing-path.test.tsx:146-148]. | Narrow checkbox selection: [src: file: frontend/src/components/__tests__/ProjectList.missing-path.test.tsx:163-166]. | Narrow shared title menu: [src: file: frontend/src/components/__tests__/ProjectList.missing-path.test.tsx:159-160]. |
| Planning | Desktop sidebar: [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:213-225]. Narrow rail: [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:281-301]. | Narrow empty backlog: [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:282-286]. | Narrow checkbox selection: [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:297-300]. | Narrow shared title menu: [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:293-294]. |
| Plugins | Desktop selected detail: [src: file: frontend/src/pages/__tests__/McpPage.test.tsx:798-804]. Narrow rail: [src: file: frontend/src/pages/__tests__/McpPage.test.tsx:396-417]. | Narrow empty overview: [src: file: frontend/src/pages/__tests__/McpPage.test.tsx:397-402]. | Narrow checkbox selection: [src: file: frontend/src/pages/__tests__/McpPage.test.tsx:413-416]. | Narrow shared title menu: [src: file: frontend/src/pages/__tests__/McpPage.test.tsx:409-410]. |

## KT-495 closure evidence chain

The KT-495 closure review has six retained evidence lots. The lot ordering and
the principal's responsibility for the atomic epic closure are supplied by the
task owner; this document records the repository evidence and does not mutate
the Planning record. [src: user: 2026-08-30: KT-508 generation 2 reassignment]

| KT-495 DoD | Linked child lots and repository evidence retained for principal review |
| --- | --- |
| 1. Responsive master/detail shell across the six surfaces | **KT-504 + KT-505 + KT-506/KT-523 + KT-508**. The shared shell owns selection, sidebar open/close, and mobile collapse; the six real-surface scenarios are listed in the executable matrix. [src: user: 2026-08-30: KT-508 generation 3 reassignment] [src: file: frontend/src/components/CollectionShell.tsx:166-172#pruneCollectionSelection] [src: file: frontend/src/components/CollectionShell.tsx:433-442#collapseSidebar] [src: file: frontend/src/components/CollectionShell.tsx:560-569#closeMobileSidebar] [src: file: docs/conventions/collection-shell.md:46-53] |
| 2. Search, filters, favorites, selection, shortcuts, and persistence conventions | **KT-507 + KT-508**. The shell implements search and row keyboard navigation; the persistence and integration matrices retain the cross-family evidence. [src: user: 2026-08-30: KT-508 generation 3 reassignment] [src: file: frontend/src/components/CollectionShell.tsx:547-557#handleGlobalSearchShortcut] [src: file: frontend/src/components/CollectionShell.tsx:645-667#onSidebarKeyDown] [src: file: docs/conventions/collection-shell.md:169-218] |
| 3. Shared components, menu, focus, and closure | **KT-504 + KT-507**. The shell opens and closes its action menu, restores its trigger focus, and applies the mobile Escape closure path. [src: user: 2026-08-30: KT-508 generation 3 reassignment] [src: file: frontend/src/components/CollectionShell.tsx:428-431#closeMenu] [src: file: frontend/src/components/CollectionShell.tsx:492-508#closeMenu@use] [src: file: frontend/src/components/CollectionShell.tsx:560-570#closeMobileSidebar] |
| 4. Business slots and surface-specific behavior for Projects, Planning, and Plugins | **KT-506/KT-523**. Each surface supplies its own state and data to the common shell: Projects, Planning, and Plugins retain independent selected-id state. [src: user: 2026-08-30: KT-508 generation 3 reassignment] [src: file: frontend/src/components/ProjectList.tsx:412-438#CollectionShell] [src: file: frontend/src/pages/PlanningPage.tsx:565-593#CollectionShell] [src: file: frontend/src/components/plugins/usePluginListState.ts:107#selectedConfigIds] |
| 5. Keyboard, focus, accessible labels, and tests for all six families | **KT-507 + KT-508**. Keyboard handling is in the shared shell and every family has a rendered narrow-viewport regression in the visual matrix. [src: user: 2026-08-30: KT-508 generation 3 reassignment] [src: file: frontend/src/components/CollectionShell.tsx:645-667#onSidebarKeyDown] [src: file: frontend/src/components/CollectionShell.tsx:786-787#sidebar] [src: file: frontend/src/components/CollectionShell.tsx:836-841#aria-keyshortcuts] [src: file: docs/conventions/collection-shell.md:46-53] |
| 6. Desktop and responsive visual parity | **KT-508**. The matrix cites the desktop behavior and the narrow rail/sidebar, empty, selection, and open-menu assertions for Discussions, Automations, Artifacts, Projects, Planning, and Plugins. [src: user: 2026-08-30: KT-508 generation 3 reassignment] [src: file: docs/conventions/collection-shell.md:46-53] |

The six child lots are KT-504, KT-505, KT-506, KT-523, KT-507, and KT-508.
The principal reviews the six rows above and performs the requested atomic epic
closure after integration.
[src: user: 2026-08-30: KT-508 generation 2 reassignment]

## Automation sidebar (KT-904, moved to the sidebar by KT-912, regrouped by KT-916)

The global Automation page is a `sidebarOnly` collection shell beside its
viewer. From top to bottom the sidebar holds the list bar (`Automatisation · N`,
help, the `+` that opens the actions dialog, the "…" menu and the collapse
button), the search with the Filter button, the chips of the filters in force,
then the groups. The page gives data only: `filters`, `sorts`, a "Group by"
entry of `menuActions`, `row` and `sections`. Nothing sits above the list: the
main column is the viewer only.
[src: file: frontend/src/pages/WorkflowsPage.tsx:3245-3261#sidebarOnly]
[src: file: frontend/src/pages/WorkflowsPage.tsx:3353-3356#menuActions]

The page applies the filters and the search itself (`itemFilter` with
`matchesAutomationFilters`, `filterQuery={false}`), so the search also reads the
description, the project and the endpoint. `/` focuses the search from anywhere
on the page, sidebar included. The pure rules stay in `lib/automationFilters.ts`.
[src: file: frontend/src/pages/WorkflowsPage.tsx:3269-3270#itemFilter]
[src: file: frontend/src/pages/WorkflowsPage.tsx:3327#globalSearchShortcut]
[src: file: frontend/src/lib/automationFilters.ts:114-126#matchesAutomationFilters]

"Group by" is a radio group of the "…" menu, above "Sort by": **Type / Project /
None**, Type by default, remembered per user in this browser
(`kronn:automationGroupBy`, every access guarded by try/catch). The groups come
from `groupAutomations` and become the shell's sections; each header has the
type's icon or the project's dot, the name, the count and a fold. A row shows the
name, then one meta line (trigger, steps and the state of the last run for a
workflow); a running or disabled workflow says so in its status. A group's fold
is kept in `kronn:automationCollapsedSections` (keys namespaced by grouping:
`kind:<type>`, `project:<id>`); a search and the selection mode keep every group
open, but the group of the open automation folds like the others. The skills no
project uses wait below the groups, folded, until asked for.
[src: file: frontend/src/pages/WorkflowsPage.tsx:3224-3230#automationMenuActions]
[src: file: frontend/src/lib/automationSidebarPrefs.ts:12-32#AUTOMATION_GROUP_BY_STORAGE_KEY]
[src: file: frontend/src/lib/automationFilters.ts:189-229#groupAutomations]
[src: file: frontend/src/pages/WorkflowsPage.tsx:3118-3138#getMeta]
[src: file: frontend/src/pages/WorkflowsPage.tsx:227-237#readCollapsedAutomationSections]
[src: file: frontend/src/pages/WorkflowsPage.tsx:3187-3223#unfolded@use]

| Grouping | Rule |
| --- | --- |
| Type | One group per type, in the order Workflows / Quick Prompts / Quick APIs / Quick Execs / Skills, empty ones left out. The row's meta line leaves out its type. [src: file: frontend/src/lib/automationFilters.ts:12-15#AUTOMATION_KIND_FILTERS] [src: file: frontend/src/lib/automationFilters.ts:12-19#AUTOMATION_KIND_FILTERS] [src: file: frontend/src/pages/WorkflowsPage.tsx:3129-3134#getMeta] |
| Project | One group per project (by name), then "No project". A skill is attached to every project that lists it in `default_skill_ids`, so it sits under each of them (KT-914). Automations whose only projects are hidden from the page are not listed, as in the old project tree. [src: file: frontend/src/lib/automationSkills.ts:17-21#projectsUsingSkill] [src: file: frontend/src/lib/automationFilters.ts:218-228#automationProjectIds@use] |
| None | One flat list, in the sort order. The row names its type in its meta line. |

The filters sit in the shell's Filter popover, after "Favourites only"; each
one in force shows as a removable chip under the search, and the chips wrap on a
narrow sidebar:

| Filter | Rule |
| --- | --- |
| Type | A select: "All (n)", then the five types, each with its count. Choosing a type also switches the main column to it; "All" lifts the filter. The type is page state, not kept across reloads. It carries the tour anchor `automation-filter-type`, which the four automation type steps of the tour target: they open the Filter popover (`automation-filters`) when it is closed and pick their type. [src: file: frontend/src/pages/WorkflowsPage.tsx:2994-2999#automation-filter-type] [src: file: frontend/src/pages/WorkflowsPage.tsx:2987-2990#selectAutomationKindFilter] [src: file: frontend/src/pages/WorkflowsPage.tsx:3013-3023#setAutomationFilterValue] [src: file: frontend/src/components/tour/tourSteps.ts:284-299#openAutomationKind] |
| Project | A select of the projects that hold something (and "No project"), each with its count; the current choice stays listed. [src: file: frontend/src/pages/WorkflowsPage.tsx:2990-2995#automationProjectCounts] [src: file: frontend/src/lib/automationFilters.ts:157-175#countAutomationProjects] |
| State | A select, Active or Disabled, so the two exclude each other. "Active" leaves out only a disabled workflow: a Quick Prompt, API, Exec or Skill has no off switch, so it always counts as active. "Disabled" keeps only the disabled workflows (no Quick item or Skill is ever disabled), so the old workflows can be found, all ticked in the selection mode and deleted at once. [src: file: frontend/src/pages/WorkflowsPage.tsx:3008#state] [src: file: frontend/src/lib/automationFilters.ts:79-85#matchesAutomationActive] |
| Favourites only, Recent | Switches, independent of each other; every filter combines with the others and the search. "Recent" keeps what was opened lately and orders it by last opening, favorites not pulled up. [src: file: frontend/src/pages/WorkflowsPage.tsx:3011#recent] [src: file: frontend/src/pages/WorkflowsPage.tsx:1227-1231#pinnedFirst] [src: file: frontend/src/lib/automationSort.ts:66-95#sortAutomationResources] |
| Counts | Every count reads what choosing it would show given the other filters and the search. [src: file: frontend/src/lib/automationFilters.ts:142-155#countAutomationKinds] |
| Clear | The chips' "Clear filters" resets every filter and leaves the search alone (it has its own ✕); the no-result state's "Clear filters" empties both. [src: file: frontend/src/components/CollectionShell.tsx:408-418#clearSearchAndFilters] [src: file: frontend/src/components/CollectionShell.tsx:404-413#clearFilters] |

The "Recent" history is this browser's (`kronn:automationLastOpened`): opening
an automation from the sidebar stamps it, and only the latest 20 are kept.
[src: file: frontend/src/lib/automationSidebarPrefs.ts:59-73#withAutomationOpened]

The sort is the "Sort by" group of the "…" menu, after "Group by" and above
"Select": Name, Last modified, Last opened (`menuitemradio`) and "Reverse order"
(`menuitemcheckbox`), which the shell's arrow keys walk like any menu item.
Favorites stay first whatever the criterion; the direction only flips each side
of that line.
[src: file: frontend/src/pages/WorkflowsPage.tsx:192-196#AUTOMATION_SORT_LABEL_KEYS]
[src: file: frontend/src/components/CollectionShell.tsx:695-708#sortActions]
[src: file: frontend/src/components/CollectionShell.tsx:799-807#menuGroups@use]
[src: file: frontend/src/lib/automationSort.ts:66-95#sortAutomationResources]
[src: file: frontend/src/components/CollectionShell.tsx:676-690#onMenuKeyDown]

Skills (KT-914) are read from the catalog, not created here: the row opens a
read-only sheet (`SkillSheet`) whose `SKILL.md` reuses the safe Markdown of the
repository resources, and editing stays in Config › Skills. A skill has no
server-side pin or modification date, so its favorites are kept in the browser
(`kronn:automationSkillFavorites`), the one exception to the favorite storage
rule below, and it ranks after every dated automation when sorted by last
modification.
[src: file: frontend/src/lib/automationSkills.ts:9-13#SKILL_UPDATED_AT] [src: file: frontend/src/lib/automationSkills.ts:23-33#readSkillFavorites] [src: file: frontend/src/components/SkillSheet.tsx:142-145#SkillSheet] [src: file: frontend/src/components/SkillSheet.tsx:288-290#FileText]

At 400 px, where the sidebar is the usual drawer, nothing scrolls sideways: the
Filter popover spans the sidebar and the chips wrap onto new lines. There is no
"Filters (n)" fold on this page (`FilterFold` remains for the project tab below).
[src: file: frontend/src/components/CollectionShell.css:23-25#collection-shell-filter-chips]

The project tab's Automation sub-tab (`ProjectRepositoryResourcesPanel`) is
unchanged: it keeps the fold and the tab's own `rr-chip` for a type filter, All
/ QP / QA / QE / Workflow, that stacks with the location filter and the search.
[src: file: frontend/src/lib/repositoryResourceRows.ts:349-357#AutomationTypeFilter]
[src: file: frontend/src/components/ProjectRepositoryResourcesPanel.tsx:438#matchesAutomationType]
[src: file: frontend/src/components/ProjectRepositoryResourcesPanel.tsx:630-663#FilterFold]

## Favorite storage rule

KT-1896: on the six lists a favorite is the `pinned` field of the object, read
from the list and written through the object's own update: discussions,
workflows, quick items and Artifacts already had it; projects
(`PATCH /api/projects/{id}`), tasks and plugin configurations got it. A pin
alone is not an edit: it changes no `updated_at`, journals no task event and
syncs no plugin file. Nothing is kept in the browser or the UI preferences, so a
filtered or paginated list cannot lose a favorite, and a deleted object takes
its favorite with it.
[src: file: backend/src/api/projects/crud.rs:147-165#update_project]
[src: file: frontend/src/lib/uiPreferences.ts:65-67#SYNCED_PREFIXES]

`useObjectPins` turns the star at once, saves, and follows the list once it
carries the new value; a refused save puts the star back and reports the error,
and a second click on a pending star is ignored.
[src: file: frontend/src/hooks/useObjectPins.ts:17-70#useObjectPins]

The id sets the three lists kept before (`kronn:collection-favorites:*`) are
imported once. Migration `315_collection_favorites_pinned` adds the column,
turns the sets stored with the UI preferences into pins of the objects that
still exist, and removes the keys in the same transaction; an unreadable set
holds no favorite. At start, a browser that still holds a set the server never
received sends it as pins and forgets it once every pin was answered.
[src: file: backend/src/db/collection_favorites.rs:30-35#migrate]
[src: file: backend/src/db/collection_favorites.rs:52-103#import_stored_sets]
[src: file: frontend/src/lib/legacyFavorites.ts:37-44#importLegacyFavorites]
[src: file: frontend/src/main.tsx:39#importLegacyFavoritesWithin]

## Executable regression matrix

The shared shell suites exercise the list bar, rows and sections, search,
filters and sort, the selection mode, the empty states, and the keyboard and
Escape-focus contract.
[src: file: frontend/src/components/__tests__/CollectionShell.test.tsx:427-548]
[src: file: frontend/src/components/__tests__/CollectionShell.sections.test.tsx:59-215]
Each family then exercises its own integration rather than six aliases of a
generic fixture:

| Surface | Integration coverage |
| --- | --- |
| Projects | Favorite written to the project, favorites read from it with a refused pin put back, multi-selection, deletion, and sidebar collapse. [src: file: frontend/src/components/__tests__/ProjectList.missing-path.test.tsx:285-323] [src: file: frontend/src/components/__tests__/ProjectList.missing-path.test.tsx:325-346] |
| Discussions | Real discussion bulk-selection, batch action, and Escape-trigger restoration. [src: file: frontend/src/components/__tests__/DiscussionSidebar.bulkActions.test.tsx:188-211] [src: file: frontend/src/components/__tests__/DiscussionSidebar.bulkActions.test.tsx:276-289] |
| Plugins | Favorite written to the configuration, favorites read from it, checkbox selection, deletion, and collapse. [src: file: frontend/src/pages/__tests__/McpPage.test.tsx:419-464] [src: file: frontend/src/pages/__tests__/McpPage.test.tsx:481-496] |
| Artifacts | Search, pinning, checkbox rows, archive selection, and keyboard navigation. [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:2122-2151] [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:1419-1427] [src: file: frontend/src/pages/__tests__/PagesPage.test.tsx:2227-2245] |
| Planning | Favorites read from the task, and a refused pin put back; the page separately exercises bulk archive and keyboard navigation. [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:303-315] [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:317-326] [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:531-558] [src: file: frontend/src/pages/__tests__/PlanningPage.test.tsx:585-604] |
| Automations | Real workflow/quick-resource favorites, sidebar collapse, and action-dialog dismissal. [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:1141-1153] [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:430-440] [src: file: frontend/src/pages/__tests__/WorkflowsPage.test.tsx:470-479] |

The hook suite covers the optimistic star, the rollback on a refusal and the
ignored second click. [src: file: frontend/src/hooks/__tests__/useObjectPins.test.tsx:24-77]

## Contrast scope

Preformatted descendants using the reusable `text-dim` utility are promoted to
the primary text token. [src: file: frontend/src/styles/utilities.css:50-58]
