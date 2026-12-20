# Design

## Context

Current State Analysis, measured at commit `088164f` (`main`, `ucr-integration` pin `a27ce7a`):

- `main` builds the driver with `Integration::builder(metadata)` (`src/main.rs:73`), and
  `TestDriver::start_with` builds its own (`src/test_support.rs:146`). No setting is shared.
- Each command handler queues the command to the receiver actor and answers at once (ADR 0016,
  `src/driver/handlers.rs`). The actor starts a connect if needed and waits for a running connect
  until 1 second before the deadline of the command (`command_link`,
  `src/device/actor/command.rs:111`).
- The device link reports the connection of each receiver to the library with
  `DeviceHandle::set_connection`: `Connected`, `Unreachable` and `Disconnected`, never
  `Connecting` (`connection`, `src/driver/link.rs:59`). So the library wait applies to a command
  that ends the standby of a Remote while the receiver is not connected.
- The manager follows the device store (`DeviceChanges`, `src/driver/manager.rs:235`) and asks
  for the next change after it applied one.

Each commit of `ucr-integration` from `a27ce7a` to `a28f03b` and what it means for the driver
(numbers are SDK issues, `PR` marks a pull request without an issue):

| SDK change | Effect on the driver | Where it is handled |
| --- | --- | --- |
| A command waits while its device connects (#192) | A command that ends a standby would wait up to 1.5 s. Also with the wait off, the wake reaches the driver before the command; the actor handles both orders | Off: decision 1, `command-execution` delta |
| `DeviceHandle::set_connect_wait` (#208) | None, the wait is off | Non-Goals |
| `DeviceStore::settled`, the setup ends after the driver applied the list (#183) | A setup that adds a receiver ends with its entities, at most 5 s later | `setup-flow` delta, manager test, CHANGELOG |
| `mdns_sd` level never above the user level (#185) | At warn or error, no info lines of `mdns_sd` | `logging` delta, README, CHANGELOG |
| Long simple command names logged once (#184) | The warning for the simple command names over 20 characters (such as `TACTILE_TRANSDUCER_TOGGLE`) comes once per entity, and again only when the names change | CHANGELOG, the warning text in `tools/remote-sim` |
| Journal records without copies (#186), command params moved (#187) | Fewer allocations | None |
| `RetryPolicy` setters (PR #213), `random_delay` (#191) | None, the default policy is unchanged | Non-Goals |
| `DeviceSetup::action_applies` (#194) | None, the own action applies to every receiver | Non-Goals |
| `ArtworkStore::keep` (#193) | None, the driver builds without `artwork` | — |
| `RemoteSimulator` is `TestRemote` (#182) | The old names are deprecated | Test rename, `test-conventions` delta |
| Full `LICENSE-MIT` (PR #209) | New checksum | `about.toml`, `THIRD-PARTY-LICENSES.md` |
| OpenSpec 2.4.1, CI action bump, plan and archive commits, SDK test fix (PR #206) | None | — |

## Goals / Non-Goals

**Goals:**

- Run on the same `ucr-integration` pin as the Apple TV driver.
- Keep one wait for the connection of a command: the actor's.

**Non-Goals:**

- A connect wait per receiver (`DeviceHandle::set_connect_wait`): with the library wait off there
  is nothing to set.
- Own reconnect settings (`RetryPolicy` setters). A shorter maximum wait is a separate change.
- `action_applies`: the driver has no own menu action for some receivers only.
- `random_delay`: `reconnect_wait` takes the jitter sample as a parameter, so its tests can give
  a fixed one; `random_delay` draws the sample itself.

## Decisions

1. **The library connect wait is off (`Duration::ZERO`).** The actor already holds a command
   while a connect runs, up to its deadline, and the handler answers at once (ADR 0016). The
   library wait would delay that answer by up to 1.5 seconds. The 9 seconds of a command start
   when the handler gets it (`src/device/mod.rs:285`), so a send could come up to 10.5 seconds
   after the press, and the later commands of that receiver, HEOS included, would wait behind it
   in the library. The Apple TV driver made the same choice.
   - Alternative: keep the library default. Rejected: two waits for one connect; the answer to
     a button press that wakes the Remote comes later.
2. **One builder function, `configuration::builder`, sets it for the driver and its tests.** A
   test then runs with the setting of the driver, and the new test fails when the setting is
   removed.
3. **The tests use the new names, not the deprecated aliases.** Clippy runs with warnings as
   errors, and the aliases go away in a later release.

## Risks / Trade-offs

Failure Mode Analysis (what the Remote gets, the receiver connection):

- [A command that wakes the Remote reaches the actor before the connect started] → the handler
  answers at once as before; the actor starts the connect itself (`command_link`).
- [The setup end waits up to 5 seconds for the manager] → the manager applies a change in its
  loop and asks for the next one; a slow add delays only the end of that setup. After 5 seconds
  the library ends the setup all the same and logs a warning; the entities then come later.

## Migration Plan

No stored data or setting changes. Verification target: unit tests and the new handler test with
the test Remote of the library, default features; `tools/remote-sim` with a real receiver,
default features: a wake with a command while the receiver is not connected, and a setup that
adds a receiver.

## Open Questions

None.
