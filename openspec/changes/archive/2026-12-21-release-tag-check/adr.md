# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-20
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: release-tag-check

## In-Force ADR Context Reviewed

- docs/adr/0049-releases-and-docker-images-need-a-changelog-section.md - the release and image rules; superseded by ADR 0052.
- docs/adr/0046-the-dev-version-fits-20-characters.md - the length rule that the check enforces; not changed.
- docs/adr/0048-the-build-reads-each-archive-back-before-the-upload.md - why the Android TV hash file is not needed; not changed.

## Repository-Level ADRs Created

- docs/adr/0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md - ADR 0049 with the tag check in both workflows and strict versions.

## Notes

Archive `docker-image-needs-changelog-section` before this change.
