# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-19
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: docker-image-needs-changelog-section

## In-Force ADR Context Reviewed

- docs/adr/0030-releases-come-from-tags-and-the-changelog.md - says the Docker workflow does not check the changelog; superseded by ADR 0049.
- docs/adr/0047-ci-and-the-build-both-run-on-main.md - the workflows stay separate; this change does not join the Docker and the release workflows.

## Repository-Level ADRs Created

- docs/adr/0049-releases-and-docker-images-need-a-changelog-section.md - ADR 0030 with one change: the Docker workflow also fails for a tag without a changelog section.

## Notes

None.
