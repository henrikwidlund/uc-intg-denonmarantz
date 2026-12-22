# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-22
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: more-switches-and-numbers

## In-Force ADR Context Reviewed

- docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md - existing entity ids and names stay; the new kinds only add ids. `reported_subwoofers` is allowed by "The driver adds its own values to `config.json`; the Python integration ignores them."
- docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md - `reported_subwoofers` is one more optional value of a receiver: "`config.json` keeps its shape: a list of receivers with the field names of the Python integration". A value that cannot be used follows "Another value that cannot be used takes its default or is dropped, with a warning."
- docs/adr/0016-answer-a-command-at-once.md - switch and number commands are answered as today.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a blocked step, a blocked toggle and a value outside the listed range answer OK and are logged.
- docs/adr/0018-keep-known-values-while-the-start-answers.md - the new switches and numbers use the same attribute types, so the rule covers them.
- docs/adr/0019-show-unavailable-not-stale-values.md - the states of the new entities follow the connection as today.
- docs/adr/0024-a-receiver-gets-only-what-it-has.md - each new entity uses the availability rule of the switches and numbers. The subwoofer level numbers 2 to 4 also need a reported level.
- docs/adr/0025-simple-commands-are-typed-library-calls.md - the entities call the same typed setters of the library as the simple commands.
- docs/adr/0028-entities-go-out-media-player-first.md - the send order is not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library pin stays at `95465f5`.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - the device test of this change runs in remote-sim.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - the sim reads the new switches. Its check `sound_number_steps` changes the LFE level and the audio delay by one step, watches the volume, sets both back also after a failure, and saves them to the restore file first (rules 1 and 3).
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the number command path allocates only for an error text. The limit of `alloc_update_path` follows the new entities, and `alloc_sound_settings_update` is new.
- docs/adr/0038-golden-files-pin-the-entity-definitions.md - the golden files get the new definitions.
- docs/adr/0044-single-typed-queries-only-for-values-the-receiver-may-have.md - the four new reads are single typed queries in `EXTRA_QUERIES`.
- docs/adr/0054-the-spec-and-the-library-come-before-python-parity.md - the new entities are not in the Python integration; ranges and commands come from the library.
- docs/adr/0058-entities-are-built-from-dirty-groups.md - each new switch and number names its state group, and the group table gets a row for `Setting::Lfc` ("A new entity or a new shown setting needs a row in both"). The group tests have a line for each new entity.
- docs/adr/0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md - the open points on the step commands wait for the device test.

## Repository-Level ADRs Created

- None: no major durable architectural decisions were introduced by this change. The new
  `config.json` value is a driver-own optional value, which ADR 0002 and ADR 0008 allow (see
  above), so no ADR supersedes them.

## Notes

The range model of the numbers, the two "level adjust first" rules and the stored reported
subwoofer are narrower than an ADR and live in design.md.
