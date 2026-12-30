# Design

## Context

Current State Analysis, measured at commit `d47dfd7` (`main`). See proposal.md, Why, for the
motivation.

The definition of the media player (`src/entities/media_player.rs`):

- `FEATURES` (`:618`) has the 21 features of every media player. `HEOS_FEATURES` (`:646`) has 4:
  `media_position`, `media_duration`, `repeat` and `shuffle`.
- `entity` (`:655`) builds the definition from the configuration and the press-and-hold switch.
  It adds the 4 HEOS features when `cfg.may_have_heos()` is true (`:665`;
  `src/config_store.rs:1069`). It reads no state of the receiver.
- `entity` has 3 callers: `add_entities` (`src/driver/entity_set.rs:87`), `redefine_kind`
  (`src/driver/entity_set.rs:246`) and the test helper `definition`
  (`src/entities/mod.rs:475`).
- The attributes `repeat` and `shuffle` come from the HEOS player while HEOS is in use, else
  they are off (`heos_play_attributes`, `:443`, `:470`-`:471`; `heos_player`, `:530`, calls
  `denon_marantz::heos_in_use`). The media player builds them only for a send of its media
  groups (`MEDIA_GROUPS`, `:313`: the player, the source, the power and four more;
  `reads_media`, `:326`).

Who sends a definition:

- Only the device manager does. `Manager::add` (`src/driver/manager.rs:387`) calls
  `add_entities` (`:399`). `Device::sync_entities` (`:136`) calls `entity_set::sync`
  (`src/driver/entity_set.rs:127`), which calls `redefine_kind` (`:237`) for each entity that
  stays; the media player arm is at `:245`-`:248`. `sync_entities` has 3 calls: a changed
  stored receiver (`updated`, `:334`, `:338`) and found values that can change the entities
  (`config_changed`, `:571`).
- The manager owns the configuration that the definitions are built from. Found values of the
  actor count only in part when they are older than the newest setup (`take_found`,
  `src/config_store.rs:1476`), and found values that fail the check are dropped
  (`src/driver/manager.rs:564`-`:567`).
- The link (`src/driver/link.rs`) calls `sync` only in its tests (`:1320`, `:1807`, `:1841`)
  and has no configuration. It handles 2 events of the actor, `Changes` and `Status` (`event`,
  `:334`), and it sees added and removed entities through a `watch` value of the manager
  (`:210`). `DeviceEvent` (`src/device/mod.rs:51`) has these 2 variants and a test variant.
- The actor reaches the manager through `EventSink::send_config` (`src/device/mod.rs:112`),
  which sends a `ConfigChanged` with the key instance of the actor. The manager drops one from
  an older actor (`src/driver/manager.rs:549`-`:555`).
- A restart after a panic keeps the entities and starts a new actor and a new link
  (`restart`, `src/driver/manager.rs:519`; `run_device`, `:437`; `ActorStart`, `:56`, built at
  `:450`).
- `EntityHandle::redefine` of the integration library keeps the attributes and the
  subscriptions and sends nothing for a definition that the entity has already (doc of `sync`,
  `src/driver/entity_set.rs:122`-`:123`). The library source was not read for this plan.

"HEOS in use" today:

- `heos::Link::in_use` (`src/device/heos.rs:71`) calls `denon_marantz::heos_in_use` with the
  state of the receiver and of the HEOS player. It is `false` also while the HEOS connection is
  closed or the player is not known. So `false` has two meanings: not in use, and not known.
- The command path uses it in 2 places: `heos_target` (`src/device/actor/heos_player.rs:234`,
  the test at `:238`) and `heos_transport` (`src/device/commands.rs:682`, the test at `:691`).
  Without HEOS in use, `repeat` and `shuffle` end as `Blocked` with "Repeat and shuffle work
  only while HEOS plays" (`src/device/commands.rs:872`-`:875`), which is answered OK.
- The actor already has a sign for "HEOS has given all values of its player": the play mode is
  known (`heos_pending`, `src/device/actor/heos_player.rs:149`, the test at `:162`). The first
  send of a connection on network audio waits for it, at most 1 second (`start_first_emit`,
  `src/device/actor/state.rs:104`; `FIRST_EMIT_LIMIT`, `:45`; ADR 0018).

The paths that can change "HEOS in use", and where each ends:

- A HEOS player event: `heos_changed` (`src/device/actor/heos_player.rs:266`) marks
  `Dirty::PLAYER` (`:293`) and arms the send (`:298`). A progress event with a position that
  did not move marks nothing; it changes no input of the rule.
- A HEOS link status: `heos_status_changed` (`:324`) calls `set_heos` (`:194`), which marks
  `Dirty::PLAYER` (`:201`).
- A telnet event or an HTTP read that changes the source or the power of the main zone:
  `changed` (`src/device/actor/state.rs:832`) calls `schedule_emit_for` (`:873`, `:581`). The
  source marks `Dirty::SOURCE`, the source names mark `Dirty::SOURCES` (`Setting::Sources`,
  `src/device/state.rs:88`) and the power marks all groups (`Dirty::of`,
  `src/device/state.rs:80`). Lost changes mark all groups (`changes_lost`,
  `src/device/actor/state.rs:929`).
- A connect, a close, a new configuration and `SendAll` of the link send all entities (`emit`,
  `src/device/actor/state.rs:82`; `first_send`, `:145`).
- Every one of these ends in `send_groups` (`src/device/actor/state.rs:207`). It has 2 callers:
  `emit_all` (`:91`) and `flush_emit` (`:362`), which runs 50 ms after the first mark
  (`EMIT_DELAY`, `:27`). `send_groups` already knows whether the send reads the media groups
  (`:208`).

Tests and docs:

- The 3 golden files (`src/entities/golden/`) each list `media_position`, `media_duration`,
  `repeat` and `shuffle` for the media player (`:30`-`:33`); all 3 configurations may have HEOS.
  `definitions_match_the_golden_definitions` (`src/entities/output_tests.rs:641`) compares
  them. `the_media_player_has_the_python_features` (`:585`) expects 23, 22 and 26 features.
- `src/entities/alloc_tests.rs` has 10 tests. They measure pure functions of `src/entities` on
  the test thread, not the actor.
- `README.md:60`-`:61` names repeat and shuffle for receivers with HEOS. The texts at `:342`-`:348`
  ("Update") and `:352`-`:354` ("Setup options") are about features after an update or a
  changed option; this change does not touch them. `docs/ARCHITECTURE.md:81`-`:84` and
  `:133`-`:135` describe the sync of the manager, `:406`-`:415` the state changes, `:403` the
  HEOS commands.
- The `heos` check of `tools/remote-sim` reads the feature list once, at its start, and uses
  only `media_position` of it (`tools/remote-sim/src/checks.rs:9767`-`:9788`, `:9985`).

## Goals / Non-Goals

**Goals:**

- The rules of ADR 0074: `repeat` and `shuffle` are listed while HEOS is in use, and change
  only on a known value.
- One place for the check, so that no event path is missed.
- One sender of the media player definition, so that a new name and a feature change cannot
  undo each other.
- A start is not slower, and a send without a change allocates nothing more.

**Non-Goals:**

- `media_position` and `media_duration`. They stay as they are (decision of the maintainer).
- A change of the commands, of the remote entity or of the selects.
- A hold against quick changes of the definition. One is added only if a device run shows a
  problem (ADR 0055).
- A fix of the Remote UI, which shows the change on an open media player screen only after the
  screen is opened again.
- The features of the media player that follow the configuration (the tuner, the sound modes).

## Decisions

1. **One pure rule with three answers.** `media_player::lists_repeat_shuffle(state, has_heos,
   heos)` in `src/entities/media_player.rs` returns `Some(true)` (list), `Some(false)` (do not
   list) or `None` (not known, keep). It reads the state of the receiver, whether the
   connection has HEOS, and the HEOS player state if the actor has one. In this order:
   - the receiver has no HEOS: `Some(false)`;
   - the power of the main zone is not known: `None`; it is not on: `Some(false)`;
   - the source of the main zone is not known (`state.zone(Zone::Main).source.is_none()`):
     `None`; it is not network audio: `Some(false)`. `main_playing_kind()` cannot be the test
     for "not known": it is `None` also for a known source without a playing kind, for example
     `BD`;
   - no HEOS player state (the HEOS link is not ready): `None`;
   - the player has given no play mode yet: `None`. This is the sign that the first send of a
     connection waits for (`heos_pending`);
   - else `Some(denon_marantz::heos_in_use(state, player))`.

   `Some(true)` comes only from `heos_in_use`, the library call of `heos::Link::in_use`, so the
   features and the commands use one test. The three `Some(false)` answers before it (no HEOS,
   the power, the source) are cases where `heos_in_use` is `false` too: the driver gives it a
   player only with HEOS, and its own rule needs a main zone that is on and plays network
   audio. A test pins that. The actor does not call the rule without a connection, which is
   the first "not known" case.
   - Alternative: use `heos::Link::in_use` as it is. Rejected: its `false` also means "not
     known", so each wake-up of the Remote would remove the features and add them again.
   - Alternative: make `Link::in_use` use the new rule. Rejected: play, pause, stop, next and
     previous would not go to HEOS in the time before HEOS gives the play mode.
   - Alternative: count a player without a play mode as known. Rejected: a player that just
     connected has no play state and no item, so the rule would say "not in use" for a moment.

   Fallback for the source step, used only if the actor test of task 2.10 fails. The order of
   the start reads against the first send is not checked. A receiver with a renamed network
   source could give `Some(false)` for a moment at a connect: the library keeps a source name
   that fits no source as another source until the names are read. Then a `Some(false)` from
   the source step counts as `None` while the answers of the start are not in (`start_wait`,
   `src/device/actor/mod.rs:342`; `start_answered`, `src/device/actor/state.rs:160`). This is
   a state test, not a time hold.
2. **The check sits in `send_groups`, for each send that reads the media groups.** Every path
   that can change an input of the rule marks a media group and ends there (see Context). The
   attributes `repeat` and `shuffle` are built from the same inputs in the same call. A send of
   the volume or the mute alone does not run the check: they are no input of the rule.
   `send_groups` calls the rule in the lock order of today: the HEOS player first, then the
   state. The check is one more lock call of the state per media send.
   - Alternative: a check in each handler (`heos_changed`, `heos_status_changed`, `changed`,
     the connect and close paths). Rejected: one rule kept by hand in many places; a new path
     would be missed without an error.
   - Alternative: the check at every send, also of the volume. Rejected: it adds two locks to
     each volume step for inputs that a volume step does not change. A missing group would
     already show a wrong `repeat` attribute today; for telnet lines the test of ADR 0058
     fails for it, and the actor tests of this change drive the HEOS paths.
3. **The actor keeps what the entity lists and reports only a change.** The actor has
   `repeat_shuffle: bool`, the value of the definition that the entity has. A new actor starts
   with `false`, or with the value of the manager after a restart (Decision 5). When the rule
   gives `Some(next)` and `next` differs, the actor sets the value, writes one info line
   (`[<name>] media player features: repeat and shuffle on`, or `off`) and sends one report to
   the manager. The compare is of two `bool` values. `None` and an equal value send nothing.
4. **The device manager stays the only sender of definitions.** The report goes on the channel
   that carries `ConfigChanged` (`EventSink`), as a second kind of message
   (`ActorReport::RepeatShuffle`, with the key instance of the actor), so the manager handles
   the reports and the found values of one actor in order. The manager drops a report of an
   older actor, as it does for `ConfigChanged`. It stores the value in `Device::repeat_shuffle`
   and gives the media player its definition from the configuration of the manager, the
   press-and-hold switch and this value (`entity_set::redefine_media_player`). `sync` and
   `redefine_kind` take the value too, so a new name or other found values build the media
   player with the features that it has. `add_entities` builds it without the two features.
   The link does not change; only the three calls of `sync` in its tests get the new value.
   - Alternative: the form of the Apple TV driver: the actor builds the definition and sends
     it to the link as a `DeviceEvent`, and the sync of the manager leaves the media player
     out. Rejected for this driver: the definition of the media player here depends on many
     values of the configuration (the tuner, the sound modes, HEOS, the simple commands), and
     the manager decides which found values count (`take_found`, the check). With two owners,
     the media player could get a definition from values that the manager refused, and the
     actor would need the press-and-hold switch. The rule, the unknown case and the keep
     through a restart are the ones of the Apple TV driver.
   - Alternative: a small event to the link. Rejected: the link has no configuration and
     cannot build a definition.
5. **The value lives in the manager and survives a restart.** `ActorStart` gets
   `repeat_shuffle` from `Device::repeat_shuffle`. A new actor after a panic starts with the
   value that the entity has, so it sends no report for the restart alone and removes nothing
   while the state is not known. A receiver that is removed and added again is a new `Device`
   and starts with `false`.
6. **Two feature lists.** `HEOS_FEATURES` is split into the position features
   (`media_position`, `media_duration`), which follow `may_have_heos` as today, and the mode
   features (`repeat`, `shuffle`), which `entity` adds after them when it is asked to. `entity`
   does not test `may_have_heos` again for them: the rule gives `true` only for a receiver
   with HEOS. The
   order of the features stays, so the definition while HEOS is in use is the definition of
   today.
7. **The commands and the attributes do not change.** `heos_target`, `heos_transport` and the
   `Blocked` answer stay as they are. A `repeat` or `shuffle` command that comes while the
   feature is not listed takes the same path as today. The attributes `repeat` and `shuffle`
   are sent as today, also while the features are not listed: a receiver with HEOS always has
   them (`src/entities/media_player.rs:391`-`:393`, `:470`-`:471`). Not checked: that the
   integration library and the Remote take an attribute whose feature is not listed. Task 2.8
   reads the entity state for it.
8. **No hold against quick changes.** Each change is one report and one definition. The info
   line of Decision 3 has the time of each change, so a device run shows how often they come.

What a start costs:

- Driver start and a new receiver: the definition has 2 features less. Nothing else changes.
  No query is added to a connect.
- A receiver without HEOS: the rule ends at its first test with `Some(false)`, which is the
  start value. No report, no definition.
- HEOS not in use at the connect (a usual source): the rule gives `None` until the power and
  the source are known, then `Some(false)`, which is the start value. No report, no
  definition.
- HEOS in use at the connect: the first send waits for HEOS as today (ADR 0018, at most
  1 second). The rule gives `Some(true)` in that send. The actor queues one report and goes on
  with the send; it does not wait for the manager. The manager then builds one definition and
  the Remotes get one `entity_available` event. The first states and the shown connection are
  not later than today.
- A wake-up of the Remote while HEOS still plays, with the features listed: `None` until HEOS
  has answered, then `Some(true)`, which is the value of the actor. No report.

## Risks / Trade-offs

Bounds: none new. The reports use the unbounded channel that carries `ConfigChanged` today. A
send can give at most one report, and a report needs a known value that differs from the value
of the actor. No timer, retry or cache is added.

Allocations (ADR 0037): the rule reads borrowed state and returns an `Option<bool>`; it
allocates nothing. A new test with the exact count 0 covers it
(`alloc_repeat_shuffle_rule` in `src/entities/alloc_tests.rs`). A send without a change builds
no definition: the definition is built only in the manager, and only for a report. Actor tests
check that a send without a change gives no report. One definition is built per change, not
per event.

Failure Mode Analysis (the entities and messages the Remote gets, the connection to the
receiver, standby of the Remote):

- [An event path changes "HEOS in use" and the features do not follow] → one check in
  `send_groups`; the actor tests drive each path (HEOS player, HEOS status, source, power,
  connect, close).
- [The features are removed and added again at each wake-up of the Remote] → the rule gives
  `None` without a connection, without a known power or source, and before HEOS has answered;
  test `a_wake_up_while_heos_still_plays_reports_nothing`.
- [The features and the commands differ] → both use `denon_marantz::heos_in_use`; tests
  `the_rule_agrees_with_heos_in_use` and `the_listed_features_and_the_heos_commands_agree`.
  In the short time before HEOS gives the play mode, play, pause, stop, next and previous can
  already go to HEOS while the features still keep their old value. `repeat` and `shuffle`
  cannot: the library refuses them until it has read the play mode (`set_mode_part`,
  `crates/denon-marantz/src/heos_link.rs:410`-`:447` of the receiver library).
- [HEOS never gives the play mode, so the features are never listed] → the HEOS crate of the
  receiver library asks for the play mode once per HEOS connection, after it has the players
  (`crates/denon-marantz-heos/src/worker.rs:818`-`:826`). A failed command is not asked again
  (`:757`-`:766`), and a play mode that cannot be read is only logged (`:872`-`:874`). The
  player has a play mode only with both parts (`crates/denon-marantz-heos/src/state.rs:173`-`:178`).
  The first send of a connection relies on the same sign today. Not seen on a device. The sim
  step reads the features while HEOS plays radio or AirPlay. If a device shows it, the rule
  gets a second sign (ADR 0055).
- [The HEOS connection of the library is lost and opened again, and the player state of the
  old connection gives a wrong known answer] → the library keeps the player state over its own
  reconnect (`crates/denon-marantz-heos/src/worker.rs:262`-`:297`) and is ready as soon as it
  is connected and has the player (`crates/denon-marantz/src/heos_link.rs:1112`-`:1128`). The
  commands use the same state today. No hold (Decision 8); the sim step watches the info
  lines.
- [A renamed network source reads as another source at a connect, so a wake-up removes the
  features for a moment] → not checked that it can happen; the actor test of task 2.10 drives
  it in telnet mode and in HTTP mode. If it fails, the fallback of Decision 1 is used.
- [The HEOS connection cannot be opened, for example behind a firewall] → the features keep
  their value; at a start they stay off. The commands do nothing in that state anyway.
- [A new name removes the features, or a feature change sends the old name] → only the manager
  sends the definition, from its configuration and `Device::repeat_shuffle`; tests
  `a_new_name_keeps_repeat_and_shuffle` and `found_values_keep_repeat_and_shuffle`.
- [A panic of the actor loses the value] → the manager has it and gives it to the new actor;
  test `a_restart_after_a_panic_keeps_repeat_and_shuffle`.
- [A report of an old actor changes the features after a restart] → the manager drops a report
  with another key instance; test `a_report_of_an_old_actor_is_dropped`.
- [A report is lost when the actor panics right after it sent it] → the manager and the entity
  keep the old value, and the new actor starts with it. The next send with a known value
  reports again.
- [The integration library refuses a `repeat` command while the feature is not listed] → not
  read in the library source; the Apple TV driver answers such commands itself. Test
  `a_repeat_command_while_not_listed_is_answered_ok` sends it through the library.
- [The manager is busy with a write of `config.json` when a report comes] → the definition is
  some milliseconds late. The attributes and the commands do not wait for it.
- [HEOS stops and plays again between two tracks, so the definition changes twice] → no hold
  (Decision 8). The info lines and the sim step show it; a hold follows only with device data.
- [An open media player screen shows the old buttons] → fault of the Remote UI; the screen
  shows the change after it is opened again. A press on an old button is answered OK and sends
  nothing, as today.
- [An activity or a page uses `repeat` or `shuffle` while HEOS is not in use] → the Remote
  shows no control for it; the command, if it is sent, is answered OK as today.
- [The golden files do not pin the definition with the two features] → test
  `the_definition_lists_repeat_and_shuffle_only_on_request` pins it as the golden definition
  plus `repeat` and `shuffle` after `media_duration`.

## Migration Plan

Nothing to migrate: no stored data changes, and the entity ids and the simple command names stay.
A Remote that has the media player takes the new feature list without a new add of the entity
(tested by the maintainer with the Apple TV driver on a Remote with firmware 2.15.0).

Verification target: unit tests of the rule and of the definition; actor tests against the fake
telnet, HTTP and HEOS receiver (`src/device/actor/heos_player_tests.rs`); end-to-end tests that
drive the driver as a Remote with `TestDriver` (`src/driver/manager/tests.rs`,
`src/driver/handlers/tests.rs`, `src/driver/entity_set.rs`); built with the default features,
without them and with `sensitive-logs`. Then `tools/remote-sim --only heos` with a real
receiver, which is the last device task. There is no `tools/manual_test.sh` step with a real
Remote: what the UI of the Remote shows is not part of the driver and is not checked.

Rollback: revert the commit. The media player then lists both features again at the next start
of the driver.

## Open Questions

None. The maintainer answered both questions on 2026-12-30:

1. **The main zone in standby.** A main zone that is off or in standby, on a connected receiver,
   is a known state: HEOS is not in use, so the two features are removed (scenario "The main
   zone is turned off"). The features follow `heos_in_use` exactly, so the features and the
   commands have one rule. The alternative, a main zone that is not on counts as not known, was
   rejected: it needs its own rule beside the command path.
2. **Who sends the definition.** The device manager stays the only sender (Decision 4). The
   `DeviceEvent` form of the Apple TV driver was rejected: the media player definition would
   have two owners.
