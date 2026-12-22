# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-22
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: release-notes-check

## In-Force ADR Context Reviewed

- docs/adr/0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md - the release and image rules. Decision 2 says "Both workflows and `tools/release.sh` use the same check": this change keeps that and makes it one piece of code. Not changed. Its consequence "The changelog check exists in three places that must stay the same" describes the code before this change; it is a cost, not a decision.
- docs/adr/0046-the-dev-version-fits-20-characters.md - the length rule of the tag check, which `--check-notes` runs first. Not changed.
- docs/adr/0048-the-build-reads-each-archive-back-before-the-upload.md - the archive checks of the build; the release notes file is not an archive. Not changed.

## Repository-Level ADRs Created

None.

## Notes

ADR 0030 and ADR 0049 are superseded (by ADR 0049 and ADR 0052) and were read for context only.
