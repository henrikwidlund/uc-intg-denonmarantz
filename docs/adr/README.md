# Architecture Decision Records

An **ADR** records _one_ architectural or engineering decision, its context, and its consequences,
so that a later reader can find why the driver is built the way it is.

These are the decisions of the project that stay in force. They are outside `openspec/` on purpose.
An OpenSpec change describes work. When the work is merged, the change is moved to the archive. A
decision stays in force until a new ADR replaces it. The OpenSpec `spec-driven-with-adr` schema
writes and reviews the ADRs here. Its `design` and `adr` steps follow the `Supersedes:` links to
find the decisions that are in force. See [docs/workflow.md](../workflow.md) and
[openspec/README.md](../../openspec/README.md).

## How to read an ADR

- **Start at the [index](#index).** The `Status` line inside an ADR file is never updated. Only the
  row of the ADR in the index says whether a later ADR replaced the ADR or a part of it.
- **Header table.** `Supersedes` names the older ADRs, or the parts of them, that this ADR replaces.
  `Related` names the OpenSpec change, commits, files and other ADRs that belong to the decision.
- **Sections.** Context, Decision and Consequences. The rejected options are under "Alternatives
  considered" in the Decision section.
- **`name "Text"`**, for example `logging "The user picks the log level in the advanced setup"`,
  cites a requirement. `name` is the folder of a spec, and the text is the title of the requirement
  in `openspec/specs/<name>/spec.md`.
- **change `<slug>`** names an OpenSpec change. After the change is archived, its folder is
  `openspec/changes/archive/<date>-<slug>/`; before that, `openspec/changes/<slug>/`.
- **"reconstructed"** marks a reason that was not written down when the decision was made. It was
  written later.
- **Terms.** The words that the ADRs use for the parts of the driver are explained in the
  [terms list](../ARCHITECTURE.md#terms).

## Conventions

These rules hold for new ADRs. Older ADRs are not changed to meet them.

- **Path and name:** `docs/adr/NNNN-short-kebab-slug.md`, `NNNN` zero-padded. Each new number is
  one higher than the last. A number is never reused, and a file is never renamed after merge (they
  get linked).
- **One decision per record.** If it needs two decisions, it needs two ADRs. A title with "and" or
  "with" can be a sign that the record holds two decisions. Check it, and split the record if it
  does.
- **Format:** title, a small status/date/supersedes header table, then Context / Decision /
  Consequences.
- **Immutable once accepted.** Do not change what a decided ADR says — record a **new** ADR whose
  `Status` is "accepted, supersedes ADR-NNNN" and whose `Supersedes:` field names the prior one;
  leave the old file unchanged. The `Status` line of the old file is not updated either: add the
  supersede to the rows of both ADRs in the [index](#index).
- **Partial supersede.** A new ADR can replace only some parts of an old one. Its `Supersedes:`
  field then names them, for example "ADR NNNN, only item 2". The rest of the old ADR stays in
  force. The new ADR's `Status` then is, for example, "accepted, supersedes part of ADR NNNN".
- **A reference to an ADR is a link** to the file of that ADR, in `Supersedes`, in `Related` and
  in the text. The `Status` line has the number only.
- **An ADR of another repository** is cited with the name of the repository and a full link, never
  as a bare "ADR NNNN".
- **Cite the commit or the name of the change**, not `[Unreleased]` of `CHANGELOG.md`: a release
  moves that section to its version.
- **Full words.** State each reason and each rejected option in full words. Do not point to
  option labels, to notes of a talk or to finding ids that are not in the repository.
- **Index.** Add each new ADR to the table and to at least one topic in the [index](#index).
- **Keep it short.** An ADR takes 10–20 minutes to write. If it takes much longer, it is probably a
  change, not an ADR.

## Index

The `Status` line inside an ADR file is never updated. The row in this index says whether a later
ADR replaced the ADR or a part of it. Read the row before you rely on an ADR.

### By topic

Each ADR is in at least one topic. "(superseded)" marks an ADR that a later ADR replaced in full.

- **Driver base and libraries:**
  [0002](0002-a-rust-driver-that-takes-over-python-receivers.md),
  [0003](0003-run-on-the-ucr-integration-library-and-use-it-first.md),
  [0010](0010-mdns-announcement-through-the-library.md),
  [0032](0032-libraries-are-pinned-to-git-revisions.md),
  [0054](0054-the-spec-and-the-library-come-before-python-parity.md),
  [0067](0067-the-remote-build-has-no-mdns-announcement.md)
- **Device actor and panics:**
  [0004](0004-one-device-actor-per-receiver-on-one-thread.md),
  [0007](0007-unwind-and-restart-a-receiver-after-a-panic.md)
- **Logging:**
  [0005](0005-log-through-the-library-logger.md),
  [0006](0006-what-the-log-may-hold.md)
- **Configuration and device key:**
  [0008](0008-config-json-stays-python-compatible-and-is-checked-on-load.md),
  [0009](0009-merge-a-stored-receiver-per-value.md),
  [0014](0014-the-mac-address-is-the-device-key.md),
  [0042](0042-backups-from-before-ucr-integration-cannot-be-restored.md)
- **Setup and probe:**
  [0011](0011-setup-on-the-library-device-setup-flow.md),
  [0012](0012-no-setup-time-limit-by-default.md),
  [0013](0013-probe-over-the-telnet-connection-of-the-driver.md),
  [0040](0040-the-probe-never-turns-the-receiver-on.md),
  [0053](0053-the-signal-check-time-is-a-setup-option.md),
  [0068](0068-an-invalid-setup-timeout-does-not-stop-the-driver.md)
- **Connection and start:**
  [0015](0015-connect-only-receivers-that-a-remote-uses.md),
  [0022](0022-receiver-timing-comes-from-the-library.md) (superseded),
  [0023](0023-restart-a-slow-connect.md),
  [0043](0043-the-reconnect-wait-comes-from-ucr-integration.md) (superseded),
  [0044](0044-single-typed-queries-only-for-values-the-receiver-may-have.md),
  [0050](0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md),
  [0051](0051-the-reconnect-wait-comes-from-ucr-integration-at-most-5-s.md),
  [0053](0053-the-signal-check-time-is-a-setup-option.md),
  [0060](0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md),
  [0072](0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md)
- **Commands and answers:**
  [0016](0016-answer-a-command-at-once.md),
  [0017](0017-answer-ok-when-the-user-can-send-again.md),
  [0025](0025-simple-commands-are-typed-library-calls.md),
  [0065](0065-a-command-that-is-not-possible-carries-a-typed-reason.md)
- **Remote runs and standby:**
  [0026](0026-remote-runs-end-at-the-next-command.md),
  [0045](0045-a-repeated-sequence-repeats-as-a-whole.md),
  [0071](0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md),
  [0072](0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md),
  [0073](0073-the-command-that-finds-the-end-of-a-standby-first-sends-standbyended-before-itself.md)
- **Press-and-hold:**
  [0027](0027-press-and-hold-is-off-by-default-with-a-measured-pace.md),
  [0059](0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md)
- **Entities and state:**
  [0018](0018-keep-known-values-while-the-start-answers.md),
  [0019](0019-show-unavailable-not-stale-values.md),
  [0024](0024-a-receiver-gets-only-what-it-has.md),
  [0028](0028-entities-go-out-media-player-first.md),
  [0058](0058-entities-are-built-from-dirty-groups.md),
  [0060](0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md),
  [0074](0074-the-repeat-and-shuffle-features-follow-heos.md)
- **HEOS and media:**
  [0020](0020-the-media-position-is-a-pair-filtered-in-one-place.md),
  [0021](0021-heos-is-a-second-link-inside-the-device-actor.md),
  [0074](0074-the-repeat-and-shuffle-features-follow-heos.md)
- **Dirac Live and speaker settings:**
  [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md),
  [0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md),
  [0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md),
  [0066](0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md),
  [0070](0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md).
  Read them in this order: each later one replaces parts of earlier ones. The rule as it is now
  stands in the requirement "Speaker settings are not changed while a Dirac Live filter is active"
  of [openspec/specs/command-execution/spec.md](../../openspec/specs/command-execution/spec.md) and
  in [docs/ARCHITECTURE.md](../ARCHITECTURE.md#dirac-live).
- **Receiver quirks:**
  [0055](0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md)
- **Releases:**
  [0030](0030-releases-come-from-tags-and-the-changelog.md) (superseded),
  [0046](0046-the-dev-version-fits-20-characters.md),
  [0048](0048-the-build-reads-each-archive-back-before-the-upload.md),
  [0049](0049-releases-and-docker-images-need-a-changelog-section.md) (superseded),
  [0052](0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md),
  [0056](0056-only-first-party-steps-run-with-the-attestation-token.md),
  [0063](0063-a-release-and-the-docker-image-tags-need-a-passed-ci-run.md)
- **Build and CI:**
  [0029](0029-the-remote-build-is-a-static-musl-binary.md),
  [0033](0033-ci-runs-on-every-release-target-with-time-limits.md),
  [0039](0039-strict-lints-and-no-unsafe-code.md),
  [0041](0041-release-builds-use-one-pinned-rust-version.md),
  [0047](0047-ci-and-the-build-both-run-on-main.md),
  [0056](0056-only-first-party-steps-run-with-the-attestation-token.md),
  [0057](0057-comments-wrap-at-100-columns-with-nightly-rustfmt-of-a-fixed-date.md),
  [0067](0067-the-remote-build-has-no-mdns-announcement.md)
- **Dependencies and licenses:**
  [0031](0031-ship-a-checked-third-party-license-list.md),
  [0032](0032-libraries-are-pinned-to-git-revisions.md)
- **Tests and test tools:**
  [0034](0034-device-tests-run-in-remote-sim-first.md),
  [0035](0035-device-tests-protect-the-receiver-and-the-room.md),
  [0036](0036-test-waits-use-one-shared-limit.md),
  [0037](0037-allocation-tests-guard-hot-paths.md),
  [0038](0038-golden-files-pin-the-entity-definitions.md),
  [0069](0069-a-process-test-starts-the-built-driver.md)
- **Docs and workflow:**
  [0001](0001-adopt-openspec.md)

### By number

The `Status` column uses these forms:

- "Accepted": the whole ADR is in force.
- "Superseded by": the named ADR replaced the whole ADR.
- "Part superseded by": the named ADR replaced a part. The `Supersedes` field of the named ADR
  says which part. The rest is in force.
- "Supersedes" and "supersedes part of": the ADR replaced the named ADR, or a part of it.
- "See also": the named ADR makes an exception to the ADR or adds a rule to it. The ADR itself is
  not changed.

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
| [0010](0010-mdns-announcement-through-the-library.md) | mDNS announcement through the library | Accepted; part superseded by [0067](0067-the-remote-build-has-no-mdns-announcement.md) |
| [0011](0011-setup-on-the-library-device-setup-flow.md) | The setup runs on the standard device setup flow of the library | Accepted |
| [0012](0012-no-setup-time-limit-by-default.md) | A setup has no time limit by default | Accepted; part superseded by [0068](0068-an-invalid-setup-timeout-does-not-stop-the-driver.md) |
| [0013](0013-probe-over-the-telnet-connection-of-the-driver.md) | The probe reads over the telnet connection of the driver | Accepted |
| [0014](0014-the-mac-address-is-the-device-key.md) | The MAC address is the device key | Accepted |
| [0015](0015-connect-only-receivers-that-a-remote-uses.md) | Connect only the receivers that a Remote uses | Accepted |
| [0016](0016-answer-a-command-at-once.md) | Answer an entity command at once | Accepted |
| [0017](0017-answer-ok-when-the-user-can-send-again.md) | Answer OK when the user can send the command again | Accepted |
| [0018](0018-keep-known-values-while-the-start-answers.md) | Keep known values while the start of a connection answers | Accepted. See also [0060](0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md): the 30 second bound of this ADR does not apply to some entities |
| [0019](0019-show-unavailable-not-stale-values.md) | Show unavailable, not stale values | Accepted. See also [0060](0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md): some entities keep an old value |
| [0020](0020-the-media-position-is-a-pair-filtered-in-one-place.md) | The media position is a pair, filtered in one place | Accepted |
| [0021](0021-heos-is-a-second-link-inside-the-device-actor.md) | HEOS is a second link inside the device actor | Accepted |
| [0022](0022-receiver-timing-comes-from-the-library.md) | Receiver timing comes from the library | Superseded by [0050](0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md) |
| [0023](0023-restart-a-slow-connect.md) | Start a slow connect again | Accepted |
| [0024](0024-a-receiver-gets-only-what-it-has.md) | A receiver gets only the entities, commands and buttons it has | Accepted |
| [0025](0025-simple-commands-are-typed-library-calls.md) | Simple commands are typed calls of the receiver library | Accepted |
| [0026](0026-remote-runs-end-at-the-next-command.md) | Remote runs end at the next command | Accepted |
| [0027](0027-press-and-hold-is-off-by-default-with-a-measured-pace.md) | Press-and-hold is off by default and repeats at a measured pace | Accepted. See also [0059](0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md): the rules of this ADR also hold for the media player |
| [0028](0028-entities-go-out-media-player-first.md) | The entities of a receiver go out media player first | Accepted |
| [0029](0029-the-remote-build-is-a-static-musl-binary.md) | The Remote build is a static musl binary | Accepted. See also [0067](0067-the-remote-build-has-no-mdns-announcement.md): adds one build setting |
| [0030](0030-releases-come-from-tags-and-the-changelog.md) | Releases come from tags and the changelog | Superseded by [0049](0049-releases-and-docker-images-need-a-changelog-section.md) |
| [0031](0031-ship-a-checked-third-party-license-list.md) | Ship a checked third-party license list | Accepted |
| [0032](0032-libraries-are-pinned-to-git-revisions.md) | The receiver library and the SDK are pinned to git revisions | Accepted |
| [0033](0033-ci-runs-on-every-release-target-with-time-limits.md) | CI runs on every release target, with time limits | Accepted |
| [0034](0034-device-tests-run-in-remote-sim-first.md) | Device tests run in remote-sim first | Accepted |
| [0035](0035-device-tests-protect-the-receiver-and-the-room.md) | Device tests protect the receiver and the room | Accepted. See also [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md): adds a rule for the test tools |
| [0036](0036-test-waits-use-one-shared-limit.md) | Test waits use one shared limit | Accepted; part superseded by [0069](0069-a-process-test-starts-the-built-driver.md) |
| [0037](0037-allocation-tests-guard-hot-paths.md) | Allocation tests guard hot paths | Accepted |
| [0038](0038-golden-files-pin-the-entity-definitions.md) | Golden files pin the entity definitions | Accepted; part superseded by [0074](0074-the-repeat-and-shuffle-features-follow-heos.md) |
| [0039](0039-strict-lints-and-no-unsafe-code.md) | Strict lints and no unsafe code | Accepted |
| [0040](0040-the-probe-never-turns-the-receiver-on.md) | The probe never turns the receiver on | Accepted |
| [0041](0041-release-builds-use-one-pinned-rust-version.md) | Release builds use one pinned Rust version | Accepted; part superseded by [0057](0057-comments-wrap-at-100-columns-with-nightly-rustfmt-of-a-fixed-date.md) |
| [0042](0042-backups-from-before-ucr-integration-cannot-be-restored.md) | Backups from before the move to `ucr-integration` cannot be restored | Accepted |
| [0043](0043-the-reconnect-wait-comes-from-ucr-integration.md) | The reconnect wait comes from ucr-integration | Superseded by [0051](0051-the-reconnect-wait-comes-from-ucr-integration-at-most-5-s.md) |
| [0044](0044-single-typed-queries-only-for-values-the-receiver-may-have.md) | Single typed queries, only for values the receiver may have | Accepted. See also [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md): an exception for one query |
| [0045](0045-a-repeated-sequence-repeats-as-a-whole.md) | A repeated sequence repeats as a whole | Accepted |
| [0046](0046-the-dev-version-fits-20-characters.md) | The dev version fits 20 characters | Accepted |
| [0047](0047-ci-and-the-build-both-run-on-main.md) | CI and the build both run on main | Accepted |
| [0048](0048-the-build-reads-each-archive-back-before-the-upload.md) | The build reads each archive back before the upload | Accepted |
| [0049](0049-releases-and-docker-images-need-a-changelog-section.md) | Releases and Docker images need a changelog section | Superseded by [0052](0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md); supersedes [0030](0030-releases-come-from-tags-and-the-changelog.md) |
| [0050](0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md) | Receiver timing comes from the library, with a stable telnet time | Accepted; part superseded by [0053](0053-the-signal-check-time-is-a-setup-option.md); supersedes [0022](0022-receiver-timing-comes-from-the-library.md) |
| [0051](0051-the-reconnect-wait-comes-from-ucr-integration-at-most-5-s.md) | The reconnect wait comes from ucr-integration, at most 5 s | Accepted; supersedes [0043](0043-the-reconnect-wait-comes-from-ucr-integration.md) |
| [0052](0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md) | Releases and Docker images need a valid tag and a changelog section | Accepted; part superseded by [0063](0063-a-release-and-the-docker-image-tags-need-a-passed-ci-run.md); supersedes [0049](0049-releases-and-docker-images-need-a-changelog-section.md) |
| [0053](0053-the-signal-check-time-is-a-setup-option.md) | The signal check time is a setup option | Accepted; supersedes part of [0050](0050-receiver-timing-comes-from-the-library-with-a-stable-telnet-time.md) |
| [0054](0054-the-spec-and-the-library-come-before-python-parity.md) | The spec and the library come before Python parity | Accepted |
| [0055](0055-receiver-quirks-wait-for-device-evidence-except-a-small-safe-fix.md) | Receiver quirks wait for device evidence, except a small safe fix | Accepted |
| [0056](0056-only-first-party-steps-run-with-the-attestation-token.md) | Only first-party steps run with the attestation token | Accepted |
| [0057](0057-comments-wrap-at-100-columns-with-nightly-rustfmt-of-a-fixed-date.md) | Comments wrap at 100 columns with nightly rustfmt of a fixed date | Accepted; supersedes part of [0041](0041-release-builds-use-one-pinned-rust-version.md) |
| [0058](0058-entities-are-built-from-dirty-groups.md) | Entities are built from dirty groups | Accepted |
| [0059](0059-one-press-and-hold-switch-for-the-remote-entity-and-the-media-player.md) | One press-and-hold switch for the remote entity and the media player | Accepted |
| [0060](0060-a-value-that-a-receiver-may-never-answer-is-asked-after-the-start.md) | A value that a receiver may never answer is asked after the start | Accepted |
| [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md) | Speaker settings are not changed while a Dirac Live filter is active | Accepted; part superseded by [0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md), [0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md), [0070](0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md) |
| [0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md) | When the selected Dirac Live filter counts as not known | Accepted; part superseded by [0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md), [0066](0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md), [0070](0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md); supersedes part of [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md) |
| [0063](0063-a-release-and-the-docker-image-tags-need-a-passed-ci-run.md) | A release and the Docker image tags need a passed CI run of the tag commit | Accepted; supersedes part of [0052](0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md) |
| [0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md) | The receiver library decides which command changes a speaker setting | Accepted; part superseded by [0070](0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md); supersedes part of [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md), [0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md) |
| [0065](0065-a-command-that-is-not-possible-carries-a-typed-reason.md) | A command that is not possible carries a typed reason | Accepted |
| [0066](0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md) | The points that set the filter mark hold for every entity, and the start exception ends with the start | Accepted; part superseded by [0070](0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md); supersedes part of [0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md) |
| [0067](0067-the-remote-build-has-no-mdns-announcement.md) | The Remote build has no mDNS announcement | Accepted; supersedes part of [0010](0010-mdns-announcement-through-the-library.md) |
| [0068](0068-an-invalid-setup-timeout-does-not-stop-the-driver.md) | An invalid `UC_SETUP_TIMEOUT` does not stop the driver | Accepted; supersedes part of [0012](0012-no-setup-time-limit-by-default.md) |
| [0069](0069-a-process-test-starts-the-built-driver.md) | A process test starts the built driver | Accepted; supersedes part of [0036](0036-test-waits-use-one-shared-limit.md) |
| [0070](0070-the-receiver-library-decides-which-text-can-turn-the-main-zone-on.md) | The receiver library decides which text can turn the main zone on | Accepted; supersedes part of [0061](0061-speaker-settings-are-not-changed-while-a-dirac-live-filter-is-active.md), [0062](0062-when-the-selected-dirac-live-filter-counts-as-not-known.md), [0064](0064-the-receiver-library-decides-which-command-changes-a-speaker-setting.md), [0066](0066-the-points-that-set-the-filter-mark-hold-for-every-entity.md) |
| [0071](0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md) | A standby that ended before the link saw it ends the runs that send and keeps the commands that wait | Accepted; part superseded by [0073](0073-the-command-that-finds-the-end-of-a-standby-first-sends-standbyended-before-itself.md) |
| [0072](0072-the-close-of-a-failed-connect-that-is-retried-at-once-keeps-what-waits.md) | The close of a failed connect that is retried at once keeps what waits | Accepted |
| [0073](0073-the-command-that-finds-the-end-of-a-standby-first-sends-standbyended-before-itself.md) | The command that finds the end of a standby first sends `StandbyEnded` before itself | Accepted; supersedes part of [0071](0071-a-standby-that-ended-before-the-link-saw-it-ends-the-runs-that-send.md) |
| [0074](0074-the-repeat-and-shuffle-features-follow-heos.md) | The repeat and shuffle features follow HEOS | Accepted; supersedes part of [0038](0038-golden-files-pin-the-entity-definitions.md) |
