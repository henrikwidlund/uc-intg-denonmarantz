# Changelog

All notable changes to this project are listed in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

A version tag creates a GitHub release. The release notes are the section of the tag in this file,
so add the section before you push the tag.

## [0.0.1-pre15] - 2026-12-04

### Changed

- The tuner setup option of a Denon `AVC` model is "No" by default when the receiver does not say
  if it has a tuner. Such a receiver taken over from the Python integration loses the tuner
  entities at the first connect. A receiver that was set up before keeps its saved option: change
  it in the setup.
- Shorter label of the tuner setup option when the driver cannot find out if there is a tuner.

## [0.0.1-pre14] - 2026-12-04

### Added

- Telnet keep-alive of 10 s: a silent connection is found after about 20 s.
- Subwoofer level adjust commands (on, off, toggle).
- The setup probes which settings the receiver has. A configured receiver can be probed again.
  Reads leave out the values that the receiver does not have.
- On the HD Radio source, channel up and down step through the HD Radio presets.
- More sources are known as playing sources.
- The log says when the media player and remote entities must be added again on the Remote, for
  example after a new probe.

### Changed

- The sound mode select offers only sound mode groups that the receiver can select.
- Auro settings are only sent in an Auro sound mode.
- Stop is offered on all receivers, also on Marantz receivers.
- Pause state, codec reads and the tuner preset and favorite lists follow only main zone changes.
- A remote command run (a sequence or a repeated command) ends when the connection to the
  receiver is closed, for example at standby or when the connection is lost. A new run ends
  the run in progress: one run at a time for each receiver.
- A media player, remote or sensor command that is not valid is refused at once and does not
  connect to the receiver.
- Entity commands get an answer within 9 s. A command that timed out, or that came while the
  receiver was not connected, gets the answer OK and the log has a warning: the user can send it
  again, and the Remote shows no error that must be closed.
- A select option that is not in the list gets the answer OK and a line in the log. Nothing is
  sent. A media player source that is not in the list also sends no power on.
- `select_next` and `select_previous` at the end of the list without `cycle`, and the select step
  commands on an empty list, get the answer OK and a line in the log. Nothing is sent.
- A command name of the Remote that the receiver has no command for, for example `fast_forward`
  or `stop_send` inside `send_cmd`, is not sent to the receiver as text: the answer is OK, with a
  line in the log. A sequence with such a name sends none of its commands.
- A switch toggle sends nothing while the state of the switch is not known: the answer is OK, with
  a line in the log.
- Bass and treble: an increment or decrement with a step of 1 lets the receiver count the step. A
  larger step sends nothing while the level is not known.
- The remote entity shows `UNKNOWN` while the power of the receiver is not known.
- A HEOS command that the device refuses because it is busy is sent once more after 0.25 seconds. A
  later HEOS command waits until it is done, so HEOS commands keep their order. If the device is
  still busy, the answer is OK and the log has a warning.
- In the main zone, a source with the select text `SOURCE` cannot be selected: the select is refused
  and nothing is sent to the receiver.
- Only WebSocket messages that are not a JSON object count as bad: 5 within 60 s close the
  connection. Unknown JSON messages are skipped, and a request with an id gets 400 "Unknown message".
- Connect, standby and disconnect of the Remote decide which receivers stay connected. The driver
  does not change subscriptions.
- Answers to requests are sent before later events. The answer to an entity command and error
  answers are sent when they are ready, so they can come after a later event.
- The id of a Remote connection in the log is `ip:port#number`, so each connection has its own id.
- Text of the Remote in a log line or in an error answer is cut and its control characters are
  escaped: the name of a message, request, event or entity id that the driver does not know (in
  quotes, at most 100 characters), the text of a JSON error (at most 100 characters), and a
  refused setup address (in quotes, at most 60 characters).
- The log has the version data of the Remote at each connect.
- A start error, for example a port that is in use, is also in the log.
- The setup writes `config.json` first and changes the running values only after a good write.
- A command is sent once more when it was surely not sent.
- A command in the wait before a disconnect keeps the connection.
- A command during the first connect waits until the connect ends.
- Receivers and entity states have a fixed order: media players first, then remotes, then the rest.
- The setup keeps an entered host name. The connect tries the stored IP address first, then the
  host name, then a network search.
- Logging uses `tracing-subscriber`. Library lines show their context, and on Linux the journal
  gets log levels.
- Refused commands and requests are logged at info, other errors at warn.
- A connect event of the Remote wakes the driver like `exit_standby`.
- `config.json` is moved away on any read error except a missing file.
- `stop_send` also stops remote command runs that wait for the command lock, the delay or the
  connect.
- `get_available_entities` lists the entities of all receivers in one order: media players, then
  remotes, then the rest.
- When a request of the Remote ends standby, `device_state` comes before the states that changed
  during standby. A `get_entity_states` request sends no extra `entity_change` events: its answer
  holds the states.
- Two quick selects with the same name get their slot in the option text, so each one can be
  selected.
- A remote command that cannot be read is written to the log.
- The first setup page says when the setup replaces configured receivers.
- The setup shows the page again for an address with a port, a URL or more than 253 bytes.
- A changed IP address of a configured receiver is checked once, for at most 2 seconds. If another
  receiver answers there, the setup shows the page again.
- `config.json`: a receiver with an empty id, or with the id of a receiver before it, is skipped
  with a log line. A wrong value in `host`, `is_dirac_supported`, `signal_poll_secs`,
  `tuner_preset_names` or `network_favorite_names` reads as not set, and the file still loads.
- A value of `UC_INTEGRATION_HTTP_PORT` that is not a port is logged. An empty value, or one of
  only white space, counts as not set.
- Dependency updates.

### Removed

- The remote entity does not offer `volume`, `select_source` and `select_sound_mode` as simple
  commands. The media player has them.
- The `dhat-heap` feature. The allocation tests run with the other tests.

### Fixed

- A short error answer of the receiver at connect does not change a stored receiver to the older
  HTTP interface.
- Without telnet, the sound mode is read with the source after a source select or a quick select of
  the main zone.
- HEOS players are read again after a read that failed.
- When a receiver is added, the setup saves the Dirac option that the user chose. With more than one
  receiver to choose from, a page after the choice shows the options of the chosen receiver.
- Without a sound mode list from the receiver, the media player and the sound mode select show
  Neural, Multi In + Neural:X and Multi In + Virtual:X as DTS Surround. Unknown modes with Neural or
  Virtual:X in the name are DTS Surround too, unless the name has Dolby.
- Entities of a receiver that was not connected stay unavailable after standby of the Remote. They
  do not show old values.
- The setup page keeps the Dirac and tuner values that the receiver reported when it is shown again
  after invalid input.
- A write of `config.json` is good when the file is in place. A failed sync of its folder is only
  logged, so the setup and the file agree.
- The receiver is searched again after three failed reads in a row of one connection. Failed reads
  of an earlier connection do not count.
- Text for the receiver with the DEL character is refused.
- HEOS items with text fields without a value are shown.
- A blank sound mode from the receiver keeps the sound mode that was shown.
- Without a sound mode list from the receiver, the media player and the sound mode select show
  `PL DSX` as Dolby Digital, `PL2 M DSX` and `NEO:6 M DSX` as Music, `NEO:6 C DSX` as Movie and
  `PL2 G DSX` as Game.
- A setup that the Remote starts right after it aborted a setup is not aborted.

### Development

- `tools/remote-sim` has many new checks and sets back the receiver settings it changed.
- CI checks the docs, the builds without default features and with `sensitive-logs`, the line
  coverage, and runs `cargo deny` and `cargo audit` for `tools/remote-sim` too.
- Property tests for the parsers of untrusted input.
- The release notes come from this file.
- A release needs a tag on `main`. The version of a release comes from the pushed tag. The build
  provenance is attested in its own job before the release is made.
- `tools/remote-sim` handles Ctrl-C: it stops the checks and sets back power, mute and volume.
- `tools/manual_test.sh` starts the driver without `sudo`.

## [0.0.1-pre13] - 2026-11-23

### Changed

- Signal reads wait for an HTTP read after the telnet connection drops.
- The poll, signal and reconnect reads of a removed receiver stop at once.

## [0.0.1-pre12] - 2026-11-22

### Changed

- The signal check runs every 5 s. In HTTP mode, the signal pages are read in their own task.

## [0.0.1-pre11] - 2026-11-22

### Added

- Sound mode category sensor, with telnet if the receiver lists it.

### Changed

- Commands and entities follow what `Deviceinfo.xml` of the receiver lists.
- Zone 2 and zone 3 are not asked on receivers without that zone.
- HTTP sources that the receiver does not have are stored, and the next connect does not ask them.
- Settings that only telnet gave are read over HTTP when telnet is down.
- The config fields `hdmi_output_over_http` and `listed_queries` are removed. Old files still load.
- Dependency updates.

### Fixed

- Old config events are dropped after a setup. Learned names are kept.

## [0.0.1-pre10] - 2026-11-21

### Added

- Bluetooth level sensor and commands, LFE level of the 7.1 input, tactile channel commands.

### Changed

- The video signal is read after hints of a signal change. A retry reads the signal pages over
  HTTP.
- Features and ranges come from `Deviceinfo.xml`. Queries of missing features are skipped.
- Dirac commands and buttons only with Dirac. The Remote volume is capped at the receiver scale.
- Only receivers with entities that an awake Remote subscribed are connected.
- Faster connect after wake-up.

## [0.0.1-pre09] - 2026-11-20

### Added

- IPv6 addresses.

### Changed

- Telnet queries without an answer are asked once more.
- A failed first HEOS connect is tried again. No `CommApiVers` means no HEOS.
- Fixes in setup, subscriptions, WebSocket handling and sources.
- Dependency updates.

## [0.0.1-pre08] - 2026-11-19

### Changed

- The second read of the video signal page at the start is logged.

## [0.0.1-pre07] - 2026-11-19

### Added

- Tuner setup option. Tuner parts are hidden without a tuner.
- Tuner preset and network favorite names are stored and read once per connection.

### Changed

- The start reads the video signal page first. AppCommand0300 is sent in two requests.

## [0.0.1-pre06] - 2026-11-19

### Added

- Commands, sensors and selects of older receivers, by generation.
- Input mode and Dolby Atmos commands.
- Tuner preset form.

### Changed

- Names are read again after a raw save.
- Telnet opens again after a failed start. HEOS retries faster after a network error.

## [0.0.1-pre05] - 2026-11-18

### Changed

- A stalled connect starts again (at most 2 times). There is no parallel second connect.
- Early commands are sent again while the connection cannot open, within one connect attempt.

## [0.0.1-pre04] - 2026-11-18

### Changed

- Changed receiver values are sent before the start ends.
- The connect uses the stored receiver values. The custom volume step is removed.

## [0.0.1-pre03] - 2026-11-18

### Added

- HEOS repeat and shuffle.

### Changed

- A new HEOS connection after standby, and a faster stalled connect.

## [0.0.1-pre02] - 2026-11-17

Same code as 0.0.1-pre01.

## [0.0.1-pre01] - 2026-11-17

### Added

- First pre-release.
- HEOS media info and transport commands.

[Unreleased]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre14...HEAD
[0.0.1-pre14]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre13...v0.0.1-pre14
[0.0.1-pre13]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre12...v0.0.1-pre13
[0.0.1-pre12]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre11...v0.0.1-pre12
[0.0.1-pre11]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre10...v0.0.1-pre11
[0.0.1-pre10]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre09...v0.0.1-pre10
[0.0.1-pre09]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre08...v0.0.1-pre09
[0.0.1-pre08]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre07...v0.0.1-pre08
[0.0.1-pre07]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre06...v0.0.1-pre07
[0.0.1-pre06]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre05...v0.0.1-pre06
[0.0.1-pre05]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre04...v0.0.1-pre05
[0.0.1-pre04]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre03...v0.0.1-pre04
[0.0.1-pre03]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre02...v0.0.1-pre03
[0.0.1-pre02]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.1-pre01...v0.0.1-pre02
[0.0.1-pre01]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.1-pre01
