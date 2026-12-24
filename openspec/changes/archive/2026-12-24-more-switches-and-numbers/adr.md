# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-22
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: more-switches-and-numbers

## In-Force ADR Context Reviewed

- docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md - existing entity ids and names stay; the new kinds only add ids. `reported_subwoofers` and `answered_queries` are allowed by "The driver adds its own values to `config.json`; the Python integration ignores them."
- docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md - `reported_subwoofers` and `answered_queries` are two more optional values of a receiver: "`config.json` keeps its shape: a list of receivers with the field names of the Python integration". A value that cannot be used follows "Another value that cannot be used takes its default or is dropped, with a warning."
- docs/adr/0016-answer-a-command-at-once.md - switch and number commands are answered as today.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a blocked step, a blocked toggle, a value outside the listed range and a refused change of a speaker setting answer OK and are logged.
- docs/adr/0018-keep-known-values-while-the-start-answers.md - the new switches and numbers use the same attribute types, so the rule covers them. The center level, dialog control, LFE level and bass sync numbers use the keep rule of the link for the whole connection while the entities are available, also in standby: the receiver gets their queries after the start. The 30 second bound does not apply to them. New ADR 0060 records this; it does not change ADR 0018 for other values.
- docs/adr/0019-show-unavailable-not-stale-values.md - the states of the new entities follow the connection as today: an entity that is unavailable takes all values of the send. The four numbers above can show an old value while the receiver is available and has not reported the value; new ADR 0060 states this trade-off.
- docs/adr/0024-a-receiver-gets-only-what-it-has.md - each new entity uses the availability rule of the switches and numbers. The subwoofer level numbers 2 to 4 also need a reported level, and the center level, dialog control, LFE level and bass sync numbers a stored answer to their query.
- docs/adr/0025-simple-commands-are-typed-library-calls.md - the entities call the same typed setters of the library as the simple commands.
- docs/adr/0028-entities-go-out-media-player-first.md - the send order is not changed.
- docs/adr/0032-libraries-are-pinned-to-git-revisions.md - the library pin stays at `95465f5`.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md - the device test of this change runs in remote-sim.
- docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - the sim reads the new switches. Its check `sound_number_steps` changes the LFE level and the audio delay by one step, watches the volume, sets both back also after a failure, and saves them to the restore file first (rules 1 and 3). The tool sends no command that turns the subwoofers off while a Dirac Live slot holds a filter or the slots are not known, and no command of the list of speaker settings while its own read of the receiver shows an active filter or gives no full answer; new ADR 0061 adds these rules for the device tests.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - the number command path allocates only for an error text. The limit of `alloc_update_path` follows the new entities, and `alloc_sound_settings_update` is new.
- docs/adr/0038-golden-files-pin-the-entity-definitions.md - the golden files get the new definitions.
- docs/adr/0044-single-typed-queries-only-for-values-the-receiver-may-have.md - the four new reads are single typed queries in `LATE_QUERIES`, asked once after the start. A value that the stored probe found absent is left out.
- docs/adr/0054-the-spec-and-the-library-come-before-python-parity.md - the new entities are not in the Python integration; ranges and commands come from the library.
- docs/adr/0058-entities-are-built-from-dirty-groups.md - each new switch and number names its state group, and the group table gets a row for `Setting::Lfc` ("A new entity or a new shown setting needs a row in both"). The group tests have a line for each new entity.
- docs/adr/0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md - the open points on the step commands wait for the device test.

## Repository-Level ADRs Created

- docs/adr/0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md - a value
  that a receiver may never answer is asked after the start, its entity needs a first answer,
  and the entity keeps the value that the Remote has while the receiver is available. It
  supersedes nothing.
- docs/adr/0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md - the
  driver changes no speaker setting while a Dirac Live filter is active or not known, and the
  test tools also do not turn the subwoofers off while a filter slot holds a filter. The test
  tools send no command of the list while their own read shows an active filter or gives no
  full answer. The filter read of the rule is an exception to ADR 0044: it is asked also when
  the receiver is not known to have the query. It supersedes nothing.
- The two new `config.json` values are driver-own optional values, which ADR 0002 and ADR 0008
  allow (see above), so no ADR supersedes them.

## Notes

The range model of the numbers, the two "level adjust first" rules, the stored reported
subwoofer and the form of the stored answered queries are narrower than an ADR and live in
design.md.

ADR 0062 (`docs/adr/0062-when-the-selected-dirac-live-filter-counts-as-not-known.md`) holds the
list of the cases in which the Dirac Live filter counts as not known. It supersedes the one
sentence of ADR 0061 that lists them.
