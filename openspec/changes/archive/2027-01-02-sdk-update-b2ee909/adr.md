# ADR Review Manifest

## ADR Review Completed

- Date: 2027-01-02
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: sdk-update-b2ee909

## In-Force ADR Context Reviewed

- docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md - the entity ids keep their text: the entity types of the library are the ones of `uc_api`. Not changed.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the driver uses the names of the library in place of an own `uc_api` dependency. This change applies the ADR. Not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library stays pinned to a git revision. The ADR names no `uc_api` pin. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the change adds no allocation on a path that runs for each receiver event: the media type stays static text. The allocation tests run with the new pin. Not changed.

## Repository-Level ADRs Created

- None: no major durable architectural decisions were introduced by this change.

## Notes

The rule that the driver has no `uc_api` dependency of its own is a requirement of the
dependency-management spec. It follows from ADR 0003.
