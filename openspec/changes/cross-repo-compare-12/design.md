# Design

## Context

Current State Analysis, measured at commit `d224834` (`main`):

- Version. `build.rs:15` lists 7 build inputs, without `locales`. `is_git_dirty`
  (`build.rs:122`) reads the dirty flag with `git diff --quiet HEAD` (`:127`), so a file that git
  does not track does not count.
  `src/startup.rs:20` adds `-dirty`. No code checks the length: a dev build has a version such as
  `0.0.9-pre10-30-gfaa9c31-dirty` (29 characters), and the integration library warns at each
  start. Only the workflow step "Set the version" makes a version of 20 characters, for the Remote
  package (ADR 0046). `tools/remote-sim` lists that warning as 1 of 3 expected warnings.
- Remote entity. `src/entities/remote.rs:26` allows 100 commands in a sequence, and the repeat
  can be 20. `send_sequence` (`:306`) does not limit the product: one command can ask for 2,000
  presses.
- Error texts. `src/errors.rs:41` has the prefix `Not possible now: `. The texts that the driver
  writes start with a small letter (`the receiver is not available`), the ones of the libraries
  with a capital letter. The debug text of `ServiceError` is derived: it is raw and can have line
  breaks.
- Media player. `src/entities/media_player.rs:690` and `:729` answer a repeat mode or a command
  that the driver does not know, and a digit above 9, with 501. The other commands without a
  receiver command answer OK. A simple command `send_cmd` is sent to the receiver as text; the
  same name in `send_cmd` of the remote entity is blocked.
- Select options. `shown_source_label` (`src/entities/select.rs:619`) and `dirac_labels` (`:572`)
  add the text in parentheses once. A name that is equal to another name with its text gives two
  equal options. The Dirac match (`:705`) takes the first slot whose name is equal without the
  case, so `Cinema` can select a slot named `cinema`.
- Setup. `parse_address` (`src/setup/mod.rs:145`) removes square brackets around any text, so
  `[avr.local]` is stored as `avr.local`. `resolve` (`src/device/discovery.rs:89`) returns the
  link-local IPv6 addresses of a name. Such an address needs a scope id, and `config.json` has
  none.
- Command queue. `src/device/actor/command.rs:798` answers a full queue with the
  `ServiceUnavailable` kind and a fixed text (`:47`).
- Tools. Stable rustfmt does not wrap comments, and no check does. `tools/openspec-version.py:36`
  reads only tracked files and only `<package>@<version>` forms. `src/wait_limit_tests.rs:64`
  knows a `pause(` helper that no test uses. The `states` step of `tools/remote-sim`
  (`src/checks.rs:1285`) sends `connect` before it subscribes; a Remote subscribes first.

## Goals / Non-Goals

**Goals:**

- Every build has a version that the Remote accepts.
- One command of the Remote cannot send an unbounded number of presses.
- Each select option can be selected, and it selects what its name says.
- One style for the error texts of the driver, the same as in the Apple TV driver.
- Commands without a receiver command get the same answer.

**Non-Goals:**

- A change of `config.json`, the entity ids or the simple command names.
- A change of the texts of the libraries.
- The comment reformat of the whole code: it is its own commit (task 5.1).

## Decisions

1. **`build.rs` makes the version with the rule of the Remote package build.** The rule is in
   `build_version.rs`, which `build.rs` uses and the driver tests include. `git describe` runs
   with `--long --always`, so the parts can be split also when a tag has `-g` in it. The lengths
   are bytes: a version tag is ASCII.
   - Alternative: keep the plain `git describe` version and the warning. Rejected: a dev build
     from a computer cannot be installed on a Remote.
2. **The dirty mark is `+d`.** It is 2 bytes, and it is build metadata in a semantic version. It
   takes the room of hash characters. It is left out when fewer than 4 hash characters would be
   left: the commit matters more than the mark.
   - Alternative: `-dirty`. Rejected: 6 bytes do not fit after a pre-release tag.
3. **The dirty flag reads `git status --porcelain --untracked-files=normal`** for the build
   inputs. A new file in `src` changes the build, so it counts. Ignored files do not count.
   `.gitignore` and `.git/info/exclude` are rerun triggers of the build script.
4. **A sequence run has at most 200 presses** (`MAX_PRESSES`): the commands times the repeat count
   after its limits. 200 allows 100 commands twice and 10 commands 20 times. More is a bad request
   (400), like a sequence of more than 100 commands, and nothing is sent.
   - Alternative: cut the repeat to fit. Rejected: the run would do less than asked, with no
     sign for the user.
5. **Error texts of the driver start with a capital letter and have no period.** The prefix of a
   blocked command is `Not possible: `. Texts of the libraries are not changed.
6. **Each media player command without a receiver command is `Blocked`**: OK and a log line (ADR
   0017). This includes a digit above 9, a repeat mode and a library command that the driver does
   not know, and the three command names of the remote entity as a simple command. A library
   command that the driver does not know is `Blocked` for the remote, select, switch and number
   entities too, with the same text (`no_command` in `src/entities/mod.rs`). 501 stays for a
   command id that the library does not know (the library answers it), for text that cannot be
   sent, and for a hold, release or stop of a remote entity without press-and-hold (ADR 0026); the
   library gives the driver a hold and a release only for an entity with press-and-hold.
   The text of a 501 answer of the driver is `Unknown command: ` and the name.
7. **One helper makes labels differ** (`make_unique` in `src/entities/select.rs`), for quick
   selects, Dirac filters and sources. Each label that is equal to another gets its own text in
   parentheses, and this runs again while two labels are equal. Nothing is allocated while all
   labels differ.
8. **A Dirac option selects by the exact shown name first**, then by the name of the Python
   integration (`Slot n`), then by the shown name without the case of ASCII letters.
9. **Square brackets only around an IPv6 address.** Other text with `[` or `]` is refused with
   the text for a port or a path.
10. **`resolve` leaves out link-local IPv6 addresses.** A name with only such addresses is
    handled like a name that cannot be resolved. A link-local IPv6 address that the user enters
    needs a zone (`fe80::1%eth0`): without one, `parse_address` refuses it with its own text,
    because it cannot connect. Both use `is_link_local` of `src/device/discovery.rs`. A stored
    address is not checked when `config.json` is read, so a stored one still loads.
11. **`ServiceError::TooManyWaiting`** is its own kind with the same answer (OK) and the same log
    level (warning). `ServiceError` writes its own debug text through `RemoteError`.
12. **The comment wrap check uses nightly rustfmt of a fixed date**, set in
    `tools/fmt-comments.sh` (ADR 0057). The lint job runs it; the hook in `.githooks` runs it
    before a commit when a developer turns it on. The nightly rustfmt formats only: the pinned
    version in `rust-toolchain.toml` still builds and checks everything else (ADR 0041).
    - Alternative: no check. Rejected: comment widths differ between files and reviews ask for
      wraps by hand.
13. **The press-and-hold switch is a parameter**, from `main` to the manager and the entity set.
    No global value, so a test can build a remote entity with and without the feature.
14. **Cleanups with no behavior change.**
    - `schedule_reconnect` in `src/device/actor/connect.rs` does not call `cancel_timers`, and
      that function is removed. Its only caller, `connect_failed`, closes the connection first,
      and the close cancels the timers of the connection. A `debug_assert!` states that no
      reconnect timer is set.
    - `started` in `src/device/actor/mod.rs` does not set `keep_state` to `false`: the
      constructor sets it, and nothing changes it before `started` runs.
    - `OwnAddr::alive` is removed: a message to an address whose actor is dropped fails by
      itself, and `send_again` handles that failure.
    - `Position` and `PlayerChange` are in `src/entities/media_player.rs`, not in
      `src/driver/position.rs`: they describe a change of the media player entity, and the
      filter in `src/driver/position.rs` uses them.
    - The debug lines of `src/device/discovery.rs` for values that could not be read start with
      the host in square brackets, so that a line names its receiver.

15. **In a sequence, an error that the Remote gets wins.** A name that is answered with 400 or
    501 wins over a name without a receiver command, in any order of the names. A typing error
    then shows on the Remote and is not hidden by an OK answer.
16. **The OpenSpec version workflow has no path filter.** The check reads every file that git
    does not ignore, so it runs on each pull request and push to `main`. It takes seconds.
17. **The `debug_log` step of the simulator does not check the logger of the SDK.** The checks
    for "no debug lines with no chosen level" and "debug lines after a new start" are removed.
    The step still checks that the driver names its log targets.

Bounds:

- Version: 20 bytes. A longer version, or an empty one, stops the build.
- Hash in a version after a tag: at least 4 characters. Fewer stops the build; the dirty mark is
  left out first.
- Sequence run: 200 presses. More is answered with 400 and nothing is sent.
- Label rounds: at most one round for each label; then all labels differ.

## Risks / Trade-offs

Failure Mode Analysis (entities and messages the Remote gets, receiver commands, setup flow):

- [An activity has a sequence with more than 200 presses] → the answer is 400 with the count and
  the limit; the `CHANGELOG.md` names the limit.
- [An activity stored a source or Dirac option name that changes] → only names that were equal to
  another option change, and one of those could not be selected before. An unknown option sends
  nothing, answers OK and is logged.
- [A Dirac option in another letter case selects another slot than before] → only when two names
  differ only in the case; the exact name wins.
- [A wrong media player command answers OK, so a builder of activities sees no error] → the log
  line says that the receiver has no command for it, as for `fast_forward`.
- [A user entered `[host]` before] → the page shows the error text; the stored address of a
  configured receiver is not changed.
- [A host name has only link-local addresses] → the receiver is asked by the name, and the name is
  stored as the address.
- [A `UC_VERSION` or a tag is too long] → the build stops and names the version;
  `tools/release.sh` refuses such a tag before it is made.
- [A tool matches the old error texts or `-dirty`] → listed as changed in `CHANGELOG.md`.
- [The comment wrap check fails until the code is reformatted] → the reformat commit (task 5.1)
  comes right after the commit of this change, and both go out in one push. CI then runs only on
  the reformatted code.
- [A new nightly rustfmt wraps in another way] → the date is fixed; a change of it is its own
  commit.

## Migration Plan

Nothing to migrate: `config.json` and the entity ids stay. Verification target: unit tests (the
version rule, the limits, the labels, the address field, the error texts), end-to-end tests with
`TestDriver` (the entity definitions, the queue limit), built with the default features, without
them and with `sensitive-logs`; then `tools/remote-sim` with a real receiver for the `states`
step and the log check. No check needs a real Remote.

## Open Questions

None.
