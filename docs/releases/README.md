# Release planning and notes

## Choosing a version

Starting with 0.16.0, plan each minor release around one user goal. Describe
it in one sentence, then group the tickets needed to deliver it. Review and
merge those changes in small pull requests and ship the whole batch together.

| Change | Release |
| --- | --- |
| A new capability or a substantial improvement to an existing feature | Minor (`0.x.0`). Include related improvements that serve the same goal. |
| A fix, stabilization work or a small usability correction that preserves compatibility | Patch (`0.x.y`, with `y > 0`). Ship one when needed. Consecutive minors are fine. |

Keep breaking changes for a minor release and explain the upgrade in the
changelog. A theme can span two minors if each delivers a useful outcome on
its own. [src: file: README.md:30] [src: user: 2026-12-21: release convention]

Name future milestones by theme. Assign a version when the theme becomes
the next delivery. Keep version numbers out of issue titles so the roadmap
can move without renaming issues. Update the release files at release time.

## Transition after 0.15.4

- **0.15.5 — Stabilization.** Finish the current round of bug fixes.
- **0.16.0 — Artifacts.** Teams can review changes to shared Artifacts and
  workflows file by file, launch a workflow from an Artifact and follow its
  progress there. [src: user: 2026-12-21: Artifacts review and interaction goals]

Teams can already share both kinds of export.
[src: file: frontend/src/pages/PagesPage.tsx:371]
[src: file: frontend/src/lib/api.ts:3299]
Two review scenarios for the [Artifacts epic](https://github.com/DocRoms/Kronn/issues/1060)
illustrate the improvements.

1. Change a heading in an Artifact and review the Git diff. The edit appears
   in the HTML file, with the JSON manifest separate. A reviewer can also
   inspect a workflow script or prompt in its own file.
   [Reviewable exports](https://github.com/DocRoms/Kronn/issues/799)
2. Select a project workflow in an Artifact, pass inputs to Kronn and see
   the run status and result in the same Artifact.
   [Project resources](https://github.com/DocRoms/Kronn/issues/1061) ·
   [Run updates](https://github.com/DocRoms/Kronn/issues/1062)

## Release notes archive

The root [`CHANGELOG.md`](../../CHANGELOG.md) is the authoritative source for
the current and recent Kronn releases. Older notes live in this directory so
the release-facing changelog stays concise and reviewable.

- [`0.13.0-checklist.md`](0.13.0-checklist.md) tracks qualification in progress,
  including checkpoint-specific evidence and gates that remain open. It is not
  a release approval.
- [September 14 important-message qualification](0.13.0-simple-important-message-qualification.md)
  records the simplified authoring form, task navigation, delegation boundaries,
  upgrade replay and combined local tests, with exact source and exclusions.
- [`0.12.0-checklist.md`](0.12.0-checklist.md) is the evidence checklist for
  the current 0.12.0 candidate. [`0.11.0-checklist.md`](0.11.0-checklist.md)
  retains the previous candidate's record; both are operational evidence, not
  competing changelogs.

- [`CHANGELOG-legacy.md`](CHANGELOG-legacy.md) contains the complete historical
  record through 0.9.3. Corrected 0.9.4 through 0.10.0 notes live only in the root
  changelog, so there is no competing release source.

When a new release makes the root changelog unwieldy, move the oldest complete
release section into the legacy file instead of letting the root file grow
without bound.

## Version maintenance

Each release keeps two prompts in both READMEs, under « Your first prompt »:
one for a first install and one for an update to this release. Rewrite the
update prompt for what changed. `make check-version` requires both.

`make bump V=x.y.z` synchronizes Kronn's own public version only. It does not
refresh the hand-maintained latest-known versions of third-party agent CLIs
used by the Settings freshness pill. During a release, verify those entries
against npm, PyPI or the vendor release page; otherwise an outdated CLI may be
reported as current. The table lives in
`backend/src/core/versions.rs` (`LATEST_KNOWN_VERSIONS`).
