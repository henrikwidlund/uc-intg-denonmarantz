# Architecture Decision Records

An **ADR** records _one_ architectural or engineering decision, its context, and its consequences,
so that a later reader can find why the driver is built the way it is.

These are the project's **durable** decisions. They sit outside `openspec/` on purpose: a change is
transient (it archives), a decision is not. The OpenSpec `spec-driven-with-adr` schema writes and
reviews them here — its `adr` step follows the `Supersedes:` links before each change's design to know
what is currently in force. See [docs/workflow.md](../workflow.md) and
[openspec/README.md](../../openspec/README.md).

## Conventions

- **Path and name:** `docs/adr/NNNN-short-kebab-slug.md`, `NNNN` zero-padded. Each new number is
  one higher than the last. A number is never reused, and a file is never renamed after merge (they
  get linked).
- **One decision per record.** If it needs two decisions, it needs two ADRs.
- **Format:** title, a small status/date/supersedes header table, then Context / Decision /
  Consequences.
- **Immutable once accepted.** Do not change what a decided ADR says — record a **new** ADR whose
  `Status` is "accepted, supersedes ADR-NNNN" and whose `Supersedes:` field names the prior one;
  leave the old file unchanged.
- **Partial supersede.** A new ADR can replace only some parts of an old one. Its `Supersedes:`
  field then names them, for example "ADR NNNN, only item 2". The rest of the old ADR stays in
  force. The new ADR's `Status` then is, for example, "accepted, supersedes part of ADR NNNN".
- **Keep it short.** An ADR takes 10–20 minutes to write. If it takes much longer, it is probably a
  change, not an ADR.

## Index

| ADR                            | Title                                                               | Status   |
| ------------------------------ | ------------------------------------------------------------------- | -------- |
| [0001](0001-adopt-openspec.md) | Adopt OpenSpec (`spec-driven-with-adr`) as the spec-driven workflow | Accepted |
| [0002](0002-a-rust-driver-that-takes-over-python-receivers.md) | A Rust driver that takes over the receivers of the Python integration | Accepted |
| [0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md) | Run on the `ucr-integration` library and use it first | Accepted |
| [0004](0004-one-device-actor-per-receiver-on-one-thread.md) | One device actor per receiver, all tasks on one thread | Accepted |
| [0005](0005-log-through-the-library-logger.md) | Log through the library logger | Accepted |
| [0006](0006-what-the-log-may-hold.md) | What the log may hold | Accepted |
| [0007](0007-unwind-and-restart-a-receiver-after-a-panic.md) | Unwind and restart a receiver after a panic | Accepted |
| [0008](0008-config-json-stays-python-compatible-and-is-checked-on-load.md) | `config.json` stays Python-compatible and is checked on load | Accepted |
| [0009](0009-merge-a-stored-receiver-per-value.md) | Merge a stored receiver per value | Accepted |
| [0010](0010-mdns-announcement-through-the-library.md) | mDNS announcement through the library | Accepted; the reason for the feature `mdns` ("The Remote needs it to find the driver") superseded by 0067 |
| [0011](0011-setup-on-the-library-device-setup-flow.md) | The setup runs on the standard device setup flow of the library | Accepted |
| [0012](0012-no-setup-time-limit-by-default.md) | A setup has no time limit by default | Accepted; the sentence "A value that is not a number stops the start of the driver." superseded by 0068 |
| [0013](0013-probe-over-the-telnet-connection-of-the-driver.md) | The probe reads over the telnet connection of the driver | Accepted |
| [0014](0014-the-mac-address-is-the-device-key.md) | The MAC address is the device key | Accepted |
| [0015](0015-connect-only-receivers-that-a-remote-uses.md) | Connect only the receivers that a Remote uses | Accepted |
| [0016](0016-answer-a-command-at-once.md) | Answer an entity command at once | Accepted |
| [0017](0017-answer-ok-when-the-user-can-send-again.md) | Answer OK when the user can send the command again | Accepted |
| [0018](0018-keep-known-values-while-the-start-answers.md) | Keep known values while the start of a connection answers | Accepted |
| [0019](0019-show-unavailable-not-stale-values.md) | Show unavailable, not stale values | Accepted |
| [0020](0020-the-media-position-is-a-pair-filtered-in-one-place.md) | The media position is a pair, filtered in one place | Accepted |
| [0021](0021-heos-is-a-second-link-inside-the-device-actor.md) | HEOS is a second link inside the device actor | Accepted |
| [0022](0022-receiver-timing-comes-from-the-library.md) | Receiver timing comes from the library | Superseded by 0050 |
| [0023](0023-restart-a-slow-connect.md) | Start a slow connect again | Accepted |
| [0024](0024-a-receiver-gets-only-what-it-has.md) | A receiver gets only the entities, commands and buttons it has | Accepted |
| [0025](0025-simple-commands-are-typed-library-calls.md) | Simple commands are typed calls of the receiver library | Accepted |
| [0026](0026-remote-runs-end-at-the-next-command.md) | Remote runs end at the next command | Accepted |
| [0027](0027-press-and-hold-is-off-by-default-with-a-measured-pace.md) | Press-and-hold is off by default and repeats at a measured pace | Accepted |
| [0028](0028-entities-go-out-media-player-first.md) | The entities of a receiver go out media player first | Accepted |
| [0029](0029-the-remote-build-is-a-static-musl-binary.md) | The Remote build is a static musl binary | Accepted |
| [0030](0030-releases-come-from-tags-and-the-changelog.md) | Releases come from tags and the changelog | Superseded by 0049 |
| [0031](0031-ship-a-checked-third-party-license-list.md) | Ship a checked third-party license list | Accepted |
| [0032](0032-libraries-are-pinned-to-git-revisions.md) | The receiver library and the SDK are pinned to git revisions | Accepted |
| [0033](0033-ci-runs-on-every-release-target-with-time-limits.md) | CI runs on every release target, with time limits | Accepted |
| [0034](0034-device-tests-run-in-remote-sim-first.md) | Device tests run in remote-sim first | Accepted |
| [0035](0035-device-tests-protect-the-receiver-and-the-room.md) | Device tests protect the receiver and the room | Accepted |
| [0036](0036-test-waits-use-one-shared-limit.md) | Test waits use one shared limit | Accepted; that only `TestDriver::remote` builds a simulated Remote superseded by 0069 |
| [0037](0037-allocation-tests-guard-hot-paths.md) | Allocation tests guard hot paths | Accepted |
| [0038](0038-golden-files-pin-the-entity-definitions.md) | Golden files pin the entity definitions | Accepted; for the features of the media player, the reason "the Remote keeps the definition it got when the user added the entity ..." superseded by 0074 |
| [0039](0039-strict-lints-and-no-unsafe-code.md) | Strict lints and no unsafe code | Accepted |
| [0040](0040-the-probe-never-turns-the-receiver-on.md) | The probe never turns the receiver on | Accepted |
| [0041](0041-release-builds-use-one-pinned-rust-version.md) | Release builds use one pinned Rust version | Accepted; "and checks" for the comment wrap check superseded by 0057 |
| [0042](0042-backups-from-before-ucr-integration-cannot-be-restored.md) | Backups from before the move to `ucr-integration` cannot be restored | Accepted |
| [0043](0043-the-reconnect-wait-comes-from-ucr-integration.md) | The reconnect wait comes from ucr-integration | Superseded by 0051 |
| [0044](0044-single-typed-queries-only-for-values-the-receiver-may-have.md) | Single typed queries, only for values the receiver may have | Accepted |
| [0045](0045-a-repeated-sequence-repeats-as-a-whole.md) | A repeated sequence repeats as a whole | Accepted |
| [0046](0046-the-dev-version-fits-20-characters.md) | The dev version fits 20 characters | Accepted |
| [0047](0047-ci-and-the-build-both-run-on-main.md) | CI and the build both run on main | Accepted |
| [0048](0048-the-build-reads-each-archive-back-before-the-upload.md) | The build reads each archive back before the upload | Accepted |
| [0049](0049-releases-and-docker-images-need-a-changelog-section.md) | Releases and Docker images need a changelog section | Superseded by 0052 |
| [0050](0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md) | Receiver timing comes from the library, with a stable telnet time | Accepted, supersedes 0022; the sentence "Timing is not a setup option" and, for the signal check time, its rejected alternative superseded by 0053 |
| [0051](0051-the-reconnect-wait-comes-from-ucr-integration-at-most-5-s.md) | The reconnect wait comes from ucr-integration, at most 5 s | Accepted, supersedes 0043 |
| [0052](0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md) | Releases and Docker images need a valid tag and a changelog section | Accepted, supersedes 0049; in item 1, that a valid pushed version tag is enough, superseded by 0063 |
| [0053](0053-the-signal-check-time-is-a-setup-option.md) | The signal check time is a setup option | Accepted, supersedes part of 0050 |
| [0054](0054-the-spec-and-the-library-come-before-python-parity.md) | The spec and the library come before Python parity | Accepted |
| [0055](0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md) | Receiver quirks wait for device evidence, except a small safe fix | Accepted |
| [0056](0056-only-first-party-steps-run-with-the-attestation-token.md) | Only first-party steps run with the attestation token | Accepted |
| [0057](0057-comments-wrap-at-100-columns-with-nightly-rustfmt-of-a-fixed-date.md) | Comments wrap at 100 columns with nightly rustfmt of a fixed date | Accepted, supersedes part of 0041 |
| [0058](0058-entities-are-built-from-dirty-groups.md) | Entities are built from dirty groups | Accepted |
| [0059](0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md) | One press-and-hold switch for the remote entity and the media player | Accepted |
| [0060](0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md) | A value that a receiver may never answer is asked after the start | Accepted |
| [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md) | Speaker settings are not changed while a Dirac Live filter is active | Accepted; the sentence "The filter also counts as not known after a speaker preset change and after a telnet reconnect ..." superseded by 0062; the place of the rule (`changes_speakers`) superseded by 0064; the query form ("its name, at most one digit and `?`") superseded by 0070 |
| [0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md) | When the selected Dirac Live filter counts as not known | Accepted, supersedes part of 0061; the place of the rule (`selects_filter_slot`) superseded by 0064; the first speaker preset report in point 2, the source select in point 7 and the sentence "One function decides which commands these are ..." superseded by 0066; `turns_main_on` in `Related` superseded by 0070 |
| [0063](0063-a-release-and-the-docker-image-tags-need-a-passed-ci-run.md) | A release and the Docker image tags need a passed CI run of the tag commit | Accepted, supersedes part of 0052 |
| [0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md) | The receiver library decides which command changes a speaker setting | Accepted, supersedes part of 0061 and 0062; the driver rule `turns_main_on` superseded by 0070 |
| [0065](0065-a-command-that-is-not-possible-carries-a-typed-reason.md) | A command that is not possible carries a typed reason | Accepted |
| [0066](0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md) | The points that set the filter mark hold for every entity, and the start exception ends with the start | Accepted, supersedes part of 0062; the list of the entities of a source select in point 2 and the cost "A source select of the remote entity sets no mark ..." superseded by 0070 |
| [0067](0067-the-remote-build-has-no-mdns-announcement.md) | The Remote build has no mDNS announcement | Accepted, supersedes part of 0010 |
| [0068](0068-an-invalid-setup-timeout-does-not-stop-the-driver.md) | An invalid `UC_SETUP_TIMEOUT` does not stop the driver | Accepted, supersedes part of 0012 |
| [0069](0069-a-process-test-starts-the-built-driver.md) | A process test starts the built driver | Accepted, supersedes part of 0036 |
| [0070](0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md) | The receiver library decides which text can turn the main zone on | Accepted, supersedes part of 0061, 0062, 0064 and 0066 |
| [0071](0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md) | A standby that ended before the link saw it ends the runs that send and keeps the commands that wait | Accepted; the cost "A run that woke the Remote and whose steps started before the actor got `StandbyEnded` ends after the steps it has sent." superseded by 0073 |
| [0072](0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md) | The close of a failed connect that is retried at once keeps what waits | Accepted |
| [0073](0073-the-command-that-finds-the-end-of-a-standby-first-sends-standbyended-before-itself.md) | The command that finds the end of a standby first sends `StandbyEnded` before itself | Accepted, supersedes part of 0071 |
| [0074](0074-the-repeat-and-shuffle-features-follow-heos.md) | The repeat and shuffle features follow HEOS | Accepted, supersedes part of 0038 |
