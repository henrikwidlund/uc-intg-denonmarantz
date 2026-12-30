# ADR 0074 — The repeat and shuffle features follow HEOS

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0038                  |
| **Supersedes** | [ADR 0038](0038-golden-files-pin-the-entity-definitions.md), only this part of its reconstructed reason, and only for the features of the media player: "the Remote keeps the definition it got when the user added the entity, so a changed definition can mean that users must add the entity again". |
| **Date**       | 2026-12-30                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `repeat-and-shuffle-follow-heos`; finding AC3794; [ADR 0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md); [ADR 0017](0017-answer-ok-when-the-user-can-send-again.md); [ADR 0018](0018-keep-known-values-while-the-start-answers.md); [ADR 0021](0021-heos-is-a-second-link-inside-the-device-actor.md); [ADR 0024](0024-a-receiver-gets-only-what-it-has.md); [ADR 0037](0037-allocation-tests-guard-hot-paths.md); [ADR 0055](0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md); ADR 0035 of the Apple TV driver; `src/entities/media_player.rs` (`lists_repeat_shuffle`, `entity`), `src/device/actor/state.rs` (`send_groups`), `src/driver/manager.rs` (`Device::repeat_shuffle`), `src/driver/entity_set.rs` |

## Context

The media player of a receiver that may have HEOS always listed the features `repeat` and
`shuffle`. The two commands reach HEOS only while HEOS is in use: the main zone is on and plays
network audio, and the HEOS player plays or is paused, or has an item with text or a picture
while its play state is not known (ADR 0021). At any other time the Remote showed two buttons
that do nothing: the command is answered OK and sends nothing (ADR 0017).

ADR 0038 gives as a reason that the Remote keeps the definition from the time when the user
added the entity. For the features of a media player this is not so: the maintainer tested with
the Apple TV driver on a real Remote (firmware 2.15.0) that the Remote takes a changed feature
list without a new add of the entity. The integration library gives the entity the new
definition with `EntityHandle::redefine`, the call that this driver uses for a changed
configuration. An open media player screen shows the change only after it is opened again; this
is a fault of the Remote UI. The UI pages and the simple commands were not tested.

The Apple TV driver lets its `shuffle` and `repeat` features follow the device (its ADR 0035).
Its test build saw a feature change and its undo 240 ms apart when it changed a feature on a
value that was not known.

## Decision

**The media player lists `repeat` and `shuffle` while HEOS is in use, and changes them only on a
known value.**

1. The test is the one of the commands: `denon_marantz::heos_in_use`, which `heos::Link::in_use`
   calls. So the buttons are shown while the commands work.
2. The definition at the start of the driver, and of a receiver that is added, has neither
   feature. A start on a usual source sends no extra definition.
3. While the driver does not know whether HEOS is in use, the media player keeps the two
   features as they are: without a connection to the receiver (also in the standby of the
   Remote), while the power or the source of the main zone is not known, and on network audio
   while the HEOS link is not ready or HEOS has not given the play mode of its player. A main
   zone that is off, another source and a receiver without HEOS are known: not in use.
4. The commands stay accepted. `repeat` and `shuffle` that come while HEOS is not in use, for
   example from an activity or a remote entity page, are answered OK and send nothing, as
   before.
5. `media_position` and `media_duration` stay as they are: a receiver that may have HEOS lists
   them from the start.
6. One place checks: the send of the device actor that builds the media attributes
   (`send_groups`). Every event that can change "HEOS in use" ends there. No handler has its
   own check.
7. The device manager stays the only sender of entity definitions. The actor reports a change
   of the value to the manager. The manager keeps the value for each receiver and builds the
   media player from its configuration and this value, also for a new name, for found values
   and after a restart of the actor.
8. There is no hold against quick changes of the definition. One is added only if a device run
   shows a problem (ADR 0055).

Reason: choice of the maintainer on 2026-12-30. The Remote shows the two buttons only while
they work.

Alternatives considered:

- **Keep the fixed list.** Rejected: the Remote shows two buttons that do nothing, and the user
  cannot see why.
- **Let `media_position` and `media_duration` follow HEOS too.** Rejected by the maintainer on
  2026-12-30. The finding is about buttons that do nothing; these two features are values that
  the media player shows.
- **List the two features at the start and remove them when HEOS is not in use.** Rejected: a
  start on a usual source, which is the common case, would send one more definition.
- **Change the features on each value, also one that is not known.** Rejected: each wake-up of
  the Remote would remove the features and add them again. The Apple TV driver saw such a
  change and its undo 240 ms apart in its test build, for its volume features at a connect
  without MRP.
- **Refuse the commands while the features are not listed.** Rejected: an activity or a page can
  still send them, and an error on the Remote must be closed by hand (ADR 0017).
- **A hold against quick changes now.** Rejected: no device has shown a problem (ADR 0055).
- **The actor builds the definition and the link sends it, as in the Apple TV driver.** Rejected
  for this driver: the device manager decides which found values of the receiver count for the
  definitions, and the media player definition depends on many of them. Two senders could give
  the media player a definition that the manager refused. The rule, the unknown case and the
  keep through a restart are the ones of the Apple TV driver.
- **A check in each handler of a HEOS, source or power event.** Rejected: one rule kept by hand
  in many places; a new path would be missed.

## Consequences

**Positive**

- The repeat and shuffle buttons are shown only while HEOS plays in the main zone.
- A start is not slower: no query is added, and a start without HEOS in use sends nothing more.
- The check allocates nothing, and a definition is built only when the value changes.
- The features and the commands use one test of the receiver library.

**Negative / costs**

- An open media player screen shows the old buttons until it is opened again (fault of the
  Remote UI).
- An activity or a page that uses one of the two buttons shows no control for it while HEOS is
  not in use.
- Each change sends a new definition to the Remotes. A source switch to or from HEOS, a stop and
  a power change of the main zone are such changes. Without a hold, quick changes give quick
  definitions.
- The definition of the media player depends on the state of the receiver, not only on the
  configuration. The golden files pin the definition at the start; a test pins the two added
  features.
- While the HEOS state is not known, the features can be old: for example after the source
  changed during the standby of the Remote, until the driver has connected again.
- In the short time before HEOS gives the play mode of its player, play, pause, stop, next and
  previous can go to HEOS while the features still keep their old value. `repeat` and `shuffle`
  cannot: the receiver library refuses them until it has read the play mode.
- The actor and the manager share one more value, and each new place that builds the media
  player definition must take it.
