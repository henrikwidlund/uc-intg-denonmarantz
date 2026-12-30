# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-30
- Reviewer: Claude Fable 5.2, for the maintainers
- Change: repeat-and-shuffle-follow-heos

## In-Force ADR Context Reviewed

- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the library is used first, and the driver solves each point as the Apple TV driver did, unless that fits a receiver badly. Followed: the definition goes out with `EntityHandle::redefine`, and the rule, the unknown case and the keep through a restart are the ones of ADR 0035 of the Apple TV driver. Not followed in one point, with the reason in design.md, Decision 4, and in ADR 0074: the device manager sends the definition, not the link. Not changed.
- docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md - the actor, the link and the manager are local tasks that talk through channels. Followed: the report of the actor is one more message on the channel of its configurations. Not changed.
- docs/adr/0017-answer-ok-when-the-user-can-send-again.md - a command that is not done is answered OK when an error does not help the user. Followed: `repeat` and `shuffle` while HEOS is not in use are answered OK as before, also while the feature is not listed. Not changed.
- docs/adr/0018-keep-known-values-while-the-start-answers.md - on network audio the first send of a connection waits for HEOS, at most 1 second, until its player has given the repeat and shuffle modes. Followed: the rule uses the same sign for "HEOS has answered", and the check runs in that first send. Not changed.
- docs/adr/0019-show-unavailable-not-stale-values.md - the entities show unavailable when the driver cannot know the state, and keep their values through a disconnect that was asked for. A feature is not a value: while the state is not known, the two features keep what they have (ADR 0074). Not changed.
- docs/adr/0021-heos-is-a-second-link-inside-the-device-actor.md - what "HEOS in use" means, and that repeat and shuffle go to HEOS while it is in use. Followed: the features use the same test. Not changed.
- docs/adr/0024-a-receiver-gets-only-what-it-has.md - a receiver gets the features that it has, from its configuration. Followed and not changed: a receiver without HEOS never lists the two features. ADR 0074 adds a rule from the state of the receiver for two features.
- docs/adr/0028-entities-go-out-media-player-first.md - the order of the adds and of the states of one change. Not touched: a new definition of the media player is one event for one entity. Not changed.
- docs/adr/0034-device-tests-run-in-remote-sim-first.md and docs/adr/0035-device-tests-protect-the-receiver-and-the-room.md - behavior that needs a receiver is checked in `tools/remote-sim` first, with the volume rules. Followed: the `heos` check gets three reads of the feature list, which send nothing to the receiver, and its run on the real receiver is the last device task. Not changed.
- docs/adr/0037-allocation-tests-guard-hot-paths.md - code that runs for each receiver event keeps its allocations low, with tests. Followed: the rule allocates nothing and has a test with the exact count 0; a definition is built only for a change. Not changed.
- docs/adr/0038-golden-files-pin-the-entity-definitions.md - the golden files pin the definitions. Followed: the three files are updated and pin the definition at the start; a test pins the two added features. Its reconstructed reason that the Remote keeps the definition of the time of the add is superseded by ADR 0074, only for the features of the media player. The file is not edited.
- docs/adr/0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md - a case that no device has shown waits for device evidence. Followed: no hold against quick changes of the definition, and no second sign for "HEOS has answered", until a device run shows the need. Not changed.
- docs/adr/0058-entities-are-built-from-dirty-groups.md - each change marks typed state groups, and a send builds only what shows a marked group. Followed: the check runs only in a send that reads the media groups, which every input of the rule marks. Not changed.
- docs/adr/0065-a-command-that-is-not-possible-carries-a-typed-reason.md - the reason of a command that is not sent. Not touched: the `Blocked` answer of `repeat` and `shuffle` stays. Not changed.

## Repository-Level ADRs Created

- docs/adr/0074-the-repeat-and-shuffle-features-follow-heos.md - the media player lists `repeat`
  and `shuffle` while HEOS is in use, with the test of the commands, and changes them only on a
  known value; the start definition has neither; the commands stay accepted; one place checks,
  and the device manager stays the only sender of definitions. Supersedes one reason of ADR 0038,
  only for the features of the media player.

## Notes

The maintainer answered both questions of design.md on 2026-12-30: a main zone in standby
counts as known, and the device manager sends the definition. Decision items 3 and 7 of ADR 0074
hold the answers.
