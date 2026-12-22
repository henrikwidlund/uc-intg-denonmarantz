# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-22
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: cross-repo-compare-12

## In-Force ADR Context Reviewed

- docs/adr/0046-the-dev-version-fits-20-characters.md - the version form and the 20 character limit of the Remote package; this change uses the same rule in every build. Not changed.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - which failures answer OK; too many waiting commands still answer OK with a warning. A library command that the driver does not know is `Blocked` for every entity, as a media player command without a receiver command is; `ServiceError::answers_ok` and the 501 answer for a command that is not supported stay. Not changed.
- docs/adr/0025-simple-commands-are-typed-library-calls.md - raw text goes to the receiver only for text that is not a command name. Not changed.
- docs/adr/0026-remote-runs-end-at-the-next-command.md - the limits of a remote run; the limit of 200 presses is one more bound; `stop_send` without press-and-hold answers 501 (point 3). Not changed.
- docs/adr/0006-what-the-log-may-hold.md - error texts are cut and escaped; the debug text follows it. Not changed.
- docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md - breaking changes for users; this change keeps `config.json`, the entity ids and the simple command names.
- docs/adr/0041-release-builds-use-one-pinned-rust-version.md - it says "`rust-toolchain.toml` pins the Rust version for builds and checks". The comment wrap check uses nightly rustfmt of a fixed date, which formats only. ADR 0057 supersedes this part ("and checks", for the comment wrap check only). The rest stays in force: the archives and the Docker image come from the same compiler.

## Repository-Level ADRs Created

- docs/adr/0057-comments-wrap-at-100-columns-with-nightly-rustfmt-of-a-fixed-date.md - `tools/fmt-comments.sh` wraps comments at 100 columns with nightly rustfmt of a fixed date; CI and an optional pre-commit hook check it; the pinned stable version still builds and checks everything else. Supersedes part of ADR 0041.

## Notes

Two choices could become ADRs if the maintainers want to find them later on their own: the
version rule for every build with the `+d` mark (extends ADR 0046) and the style of the error
texts. They are in `design.md`.
