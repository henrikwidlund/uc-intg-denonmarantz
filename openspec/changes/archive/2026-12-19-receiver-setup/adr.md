# ADR Review Manifest

## ADR Review Completed

- Date: 2026-12-19
- Reviewer: Claude Opus 5.5, for the maintainers
- Change: receiver-setup

## In-Force ADR Context Reviewed

- docs/adr/0001-adopt-openspec.md - the workflow this backfill follows.
- docs/adr/0002-a-rust-driver-that-takes-over-python-receivers.md - receivers set up with the Python integration load without a new setup and keep the serial number as their key.
- docs/adr/0003-run-on-the-ucr-integration-library-and-use-it-first.md - the setup uses the flow and the store of the library.
- docs/adr/0004-one-device-actor-per-receiver-on-one-thread.md - the probe of a configured receiver runs in its device actor.
- docs/adr/0007-unwind-and-restart-a-receiver-after-a-panic.md - a saved setup starts a receiver again that was given up after panics.
- docs/adr/0008-config-json-stays-python-compatible-and-is-checked-on-load.md - the setup keeps the field names of the Python integration; `id_kind` is written only for a MAC address key, so a file of the Python integration stays the same.
- docs/adr/0009-merge-a-stored-receiver-per-value.md - the setup keeps the values and the newer probe that the driver stored while a page was shown.
- docs/adr/0015-connect-only-receivers-that-a-remote-uses.md - a receiver that no Remote uses and that is not connected has no telnet connection, so the setup probes it on its own connection.
- docs/adr/0021-heos-is-a-second-link-inside-the-device-actor.md - HEOS opens with the start of each receiver connection of the driver; the own connection of the setup probe has no start and opens HEOS itself, for the HEOS version.
- docs/adr/0024-a-receiver-gets-only-what-it-has.md - the absent values of the probe decide which entities, commands and buttons a receiver gets.

## Repository-Level ADRs Created

- docs/adr/0011-setup-on-the-library-device-setup-flow.md - the setup runs on `DeviceSetupFlow` and `DeviceStore`; the driver adds the search, the options, the probe and _Configure a receiver_.
- docs/adr/0012-no-setup-time-limit-by-default.md - no setup time limit unless `UC_SETUP_TIMEOUT` sets one.
- docs/adr/0013-probe-over-the-telnet-connection-of-the-driver.md - the probe runs on the telnet connection of the running driver when it has one.
- docs/adr/0014-the-mac-address-is-the-device-key.md - the MAC address is the device key; old receivers and receivers from the Python integration use the serial number.
- docs/adr/0040-the-probe-never-turns-the-receiver-on.md - the driver sends no power command for a probe; with the main zone off, the user turns the receiver on or skips the check.

## Notes

Backfill: the decisions were made before OpenSpec was adopted and are recorded on the adoption
day.
