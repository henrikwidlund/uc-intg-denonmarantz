# Proposal

## Why

A remote sequence, a repeat or the repeat of a held button (`UC_PRESS_AND_HOLD`) can go on after
a standby of the Remote. The driver on the Remote is suspended together with the Remote. When it
goes on, the link of the receiver can find the standby and its end together. The link waits for
the value "not wanted" (`Wanted::wait_for(false)`), and the value is already "wanted" again. So
the link sends no `Disconnect`, the actor never ends the runs, and a run from before the standby
sends its next steps after the wake. For a held `volume_up`, the volume would rise with nobody
at the Remote. `docs/ARCHITECTURE.md` says that a standby ends a run and a repeat.

The Apple TV driver had the same gap and closed it in two steps (its changes `sdk-bump-ae9b67e`
and `release-with-wake-keeps-commands`). A compare of the two drivers found the gap here. The first
step alone, `Disconnect` and then `Connect` for such a standby, would drop the
button press that woke the Remote: a `Disconnect` stops each command that waits for the connect.
This change takes both steps at once.

## What Changes

- The link counts each release of the receiver (`Wanted::released` of `ucr-integration`), also
  when a Remote uses the receiver again before the link looks.
- When the link finds a release together with its wake, and the receiver is wanted, it sends one
  new message `StandbyEnded` to the actor, in place of `Disconnect` and `Connect`. When the
  actor is connected, it also sends `RefreshPosition`, as for a wake.
- The actor then ends the remote runs that send and the repeat of a held button. A hold that
  has not ended its first send is kept with its repeat: it is sent and repeats until its
  release.
- The actor keeps each command and each remote run that waits for the connect or for the command
  before it, so the press that woke the Remote is sent.
- The actor closes nothing, stops no running connect and counts no disconnect. It then does what
  `Connect` does.
- A standby that the link sees before its end works as today: `Disconnect`, and later `Connect`.
- A release from before the `Connect` of the link disconnects nothing.
- `tools/remote-sim` gets a step `suspended_wake`, which pauses the driver process during a
  standby and its end.

Integration API messages: `enter_standby`, `exit_standby` and `entity_command` (`send_cmd`,
`send_cmd_sequence` and the press-and-hold commands of the remote entity and the media player).
No new message and no new entity feature.

Receiver commands: none new. The change decides which commands that change the receiver state
are sent after such a standby: the next steps of a run that sends and the repeats of a held
button (for example `MVUP`) are not sent; a command that waits is sent once, and a hold that
waits is sent and repeats until its release.

No change to `config.json`. No new dependency: `Wanted::released` is in the pinned revision of
`ucr-integration`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `remote-entity`: a standby that ended before the driver saw it ends a run that sends and
  keeps a run that waits.
- `press-and-hold`: such a standby ends the repeat of a hold, and a hold that waits is sent
  and repeats until its release.
- `receiver-connection`: such a standby keeps the connection and a running connect.
- `command-execution`: such a standby keeps a single command that waits.
- `remote-simulator`: the new step `suspended_wake` checks such a standby on a real receiver.

## Impact

- Driver: `src/driver/link.rs` (the loop, `release`, `wake`), `src/device/mod.rs`
  (`DeviceMsg::StandbyEnded`), `src/device/actor/mod.rs` (the dispatch, the field `send_stop`),
  `src/device/actor/command.rs` (`stop_sends`, `stop_runs`, `spawn_run`, `spawn_repeat`),
  `src/device/commands.rs` (`run_steps`), `src/device/actor/connect.rs` (`standby_ended`).
- Tests: `src/driver/link.rs`, `src/device/actor/command_tests.rs`,
  `src/device/command_tests.rs`.
- Test tool: `tools/remote-sim` (the step `suspended_wake` and its README).
- Docs: `docs/ARCHITECTURE.md`, `CHANGELOG.md`, the new ADR 0071 and the index in
  `docs/adr/README.md`. `README.md` needs no change: it says that standby of the Remote ends a
  sequence, a repeat and a held button, which this change makes true for this case.
- Users: a sequence, a repeat or a held button that ran when the Remote went to standby ends,
  also when the driver was suspended with the Remote. A held button that wakes the Remote from
  such a standby is sent and repeats until its release.
