# Changelog

All notable changes to this project are listed in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

A version tag creates a GitHub release. The release notes are the section of the tag in this file,
so add the section before you push the tag. `tools/release.sh` does both, see [Release](docs/development.md#release).
A section without text stops the release.

## [Unreleased]

## [0.0.9-pre15] - 2027-01-01

### Changed

- The Audio Output sensor shows the normal name of a known sound mode (for example `Stereo`) also
  while the receiver has not sent its sound mode list, for example for about 9 s after the Remote
  wakes up. It showed the text of the receiver in capitals (`STEREO`). `MCH STEREO` shows
  `Multi Ch Stereo`, the name of the sound mode list.
- While the receiver reports the sound mode `DOLBY ATMOS` and its sound mode list has other
  modes but no `Dolby Atmos`, the sound mode select keeps its last option. It showed the first
  Dolby mode of the list, for example `Dolby Surround`, which is another mode.

### Fixed

- The sound mode `Dolby Atmos` of the sound mode list can be selected. The Remote showed an error
  (400), and the receiver got no command.

## [0.0.9-pre14] - 2026-12-31

### Changed

- While the receiver sends no audio information, the Audio Output sensor shows the name of the
  receiver's sound mode list (for example `Dolby Atmos`) for the mode that the receiver reports in
  capitals (`DOLBY ATMOS`), when the list has a name with the same words.
- The names of the speaker group and playback transfer commands of the Integration API (`join`,
  `unjoin`, `set_group`, `group_volume`, `group_volume_up`, `group_volume_down`,
  `group_mute_toggle`, `group_mute`, `group_unmute`, `transfer_playback`) are not sent to the
  receiver as text.
- The command names `join`, `set_group`, `group_volume`, `seek` and `play_media` of the remote
  entity send nothing, answer OK and write a line to the log, as each other command name that the
  receiver has no command for. They answered with an error (400).
- A held button (`UC_PRESS_AND_HOLD`) whose release got lost stops repeating 500 ms after the
  last request of the Remote. It was 300 ms.
- The media player shows the repeat and shuffle buttons only while HEOS plays in the main zone.
  They were always shown on a receiver that may have HEOS. An open media player screen shows the
  change after it is opened again. The commands are still accepted.

### Fixed

- A log at the level trace no longer holds the full WebSocket messages between the Remote and
  the driver, with the setup values and the backup data in them. `RUST_LOG` with
  `tungstenite=trace`, for example `RUST_LOG=info,tungstenite=trace`, still logs them.
- A remote sequence, a repeat or a held button (`UC_PRESS_AND_HOLD`) that ran when the Remote
  went to standby ends also when the standby is over before the driver sees it, for example
  because the driver was suspended with the Remote. It went on after the wake. The press that
  wakes the Remote is sent in full.
- A remote sequence, a repeat or a held button (`UC_PRESS_AND_HOLD`) that the user starts right
  after the Remote woke is not lost when one try to connect to the receiver fails and the next
  one works. The sequence and the repeat were not sent, and the held button was sent once and
  did not repeat.

## [0.0.9-pre13] - 2026-12-24

### Added

- With `UC_PRESS_AND_HOLD`, the media player has the feature `press_and_hold` too: a held volume,
  level or cursor button of the media player repeats until the release, as on the remote entity.
- Switches for the subwoofer (one for all subwoofers), subwoofer level adjust, Cinema EQ, loudness
  management, speaker virtualizer, Neural:X, center spread, Audyssey LFC, graphic EQ, headphone EQ,
  dialog level adjust, front height, auto flag detect, tactile transducer and IMAX subwoofer mode.
  They need telnet.
- Numbers for the levels of subwoofer 1 to 4, the center level, the dialog level, the dialog
  control, the LFE level, the bass sync and the audio delay. They need telnet. The level of
  subwoofer 2, 3 or 4 is offered after the receiver reported a level for that subwoofer or a higher
  one; the driver stores the highest one as `reported_subwoofers` in `config.json`. The center
  level, the dialog control, the LFE level and the bass sync are each offered after the receiver
  has answered the query of the value once; the driver stores these queries as `answered_queries`
  in `config.json`. A subwoofer or dialog level change turns its level adjust on first when the
  receiver has reported it off.
- `UC_INTEGRATION_WEBSOCKET_TOKEN`: a token that a Remote must send before it can use a driver
  that runs on a computer.

### Changed

- The version of every build fits the 20 characters that the Remote allows. A commit after a tag
  gets `<tag>g<hash>` (pre-release tag) or `<tag>-g<hash>` (stable tag). A longer version stops
  the build.
- A build with changes that are not committed ends with `+d` in place of `-dirty`. Changes in
  `locales` and files that git does not track count too.
- A command sequence of the remote is refused when its commands times the repeat count are more
  than 200.
- Only for receivers with Dirac Live: a command that changes a speaker setting sends nothing and
  is answered OK while a Dirac Live filter is active, or while the receiver has not reported its
  filter. This holds for subwoofer off, the subwoofer levels and level adjust, the channel
  levels (not the tactile channel), the center level, front height, the surround back mode, bass
  sync, the dialog level and dialog level adjust, as switches, numbers, simple commands and text
  for the receiver. The same holds for a short time after a speaker preset change, after the
  driver selects a filter slot, after a telnet reconnect, after the main zone goes on and after
  the driver sends power on, the power toggle or a source select (media player, input source
  select, the source commands `INPUT_PHONO` to `INPUT_HD_RADIO` or text like `SITV`), until the
  receiver has reported its filter again. Text of these settings with a value in front of the
  `?`, for example `PSBSC 8?`, counts as a command, not as a query. A command that is not sent
  ends its sequence. The log has the reason at info level. In HTTP mode the filter is never
  reported, so these commands are never sent there. See "Speaker settings and Dirac Live" in the
  README.
- A command that the receiver has no command for, or that the driver does not know, is always
  answered OK and logged, for every entity (before: an error for some).
- An error answer for a command that is not supported (501) has the text `Unknown command: ` and
  the name.
- Error texts sent to the Remote start with a capital letter.
- The text of the first setup page says "receivers" and "the Remote" (before: "Receivers" and
  "the remote").
- With `UC_PRESS_AND_HOLD`, the remote entity has the feature `press_and_hold` (before:
  `stop_send`), the name in Integration API 0.22. A Remote with firmware 2.15.0 or older does not
  know this feature and sends a held button as repeats.
- The warning for a value of `UC_PRESS_AND_HOLD` that the driver does not know names the values
  for on and for off.
- The log has no warning for simple command names over 20 characters: the Integration API
  allows 60.
- A `UC_SETUP_TIMEOUT` that is not a whole number of seconds does not stop the driver. It is
  logged as an error and counts as not set.
- Several messages of one step, such as the changes of many entities, reach the Remote without
  a wait of about 40 ms after the first.
- The package for the Remote is built without the mDNS announcement of the driver. The Remote
  turns the announcement off for a driver that it runs, so nothing changes there. The other
  binaries and the Docker image still announce the driver.

### Fixed

- A backup restore with a lower count of reported quick selects keeps the quick selects that
  the receiver reported, and their entities keep their values (before: they were missing until
  the next start of the driver).
- Select options with the same name (input sources, Dirac filters) always get different names,
  and a Dirac filter option selects the slot with exactly that name.
- The media player simple commands `send_cmd` and `send_cmd_sequence` are not sent to the
  receiver as text. The media player command `stop_send` gets an error answer (501).
- Setup: an address in square brackets is accepted only if it is an IPv6 address. Other text
  with "[" or "]" is refused.
- Setup: a host name that resolves only to IPv6 link-local addresses (`fe80::/10`) is not stored
  as such an address: these addresses cannot connect without a scope id.
- Setup: an IPv6 link-local address (`fe80::/10`) without a zone is refused with a text that
  asks for a zone, for example `fe80::1%eth0`.

## [0.0.9-pre12] - 2026-12-21

### Changed

- The options pages of the setup say that the main zone must be on for the check with telnet.

## [0.0.9-pre11] - 2026-12-21

### Added

- The release archives and the Docker image contain the licenses of the third-party software in the
  driver.
- The remote entity has `channel_up` and `channel_down` as simple commands.
- `UC_MDNS_LOCAL_HOSTNAME` sets the host name that mDNS announces.
- `UC_PRESS_AND_HOLD` (`1` or `true`) turns on press-and-hold for the remote entity: a held volume, level,
  tone or cursor button repeats until the release. Each other command is sent once. Off by default.

### Changed

- When the driver connects again for a setup change, new receiver values or a web interface port that does not
  answer, the entities keep their state on the Remote. They become unavailable only if that connect fails.
- After a failed connect, the next try starts 0.5 seconds after the start of the failed one, or 0.05 seconds after
  its end if it took longer. Each further wait is twice as long, at most 5 seconds. Each wait is up to a fifth
  shorter at random.
- When the Remote wakes while the driver connects and that connect fails, the driver tries again at once.
- When a Remote wakes while the driver stayed connected in telnet mode, for example for a second Remote, and
  the driver counts the telnet link as lost or could not open it, the driver tries telnet again soon, without
  the long wait.
- A receiver that drops each telnet connection soon after it opens gets new tries at a slower pace. After a
  network restart of the receiver, telnet can take longer to come back.
- A failure in the driver for one receiver ends only the connection to that receiver, and the driver starts
  it again, at most 3 times in 10 minutes. Then it stays unavailable until its setup is saved again or the
  driver restarts. A failure in a command or a setup page gives an error on the Remote, and the driver keeps
  running.
- A repeat of a remote sequence sends the whole sequence again: `A B A B`, not `A A B B`.
- A failed setup says what went wrong, for example a receiver that does not answer or a failed search.
- A sound mode name that is not in the receiver list, for example from an activity, selects its group if
  the driver knows the name.
- A new command or standby of the Remote ends a remote sequence or repeat that still runs. Without
  `UC_PRESS_AND_HOLD`, `stop_send` is not supported and answers with an error (501).
- When 8 commands of a receiver still wait, for example during a connect, a new command or the start of a
  held button is not sent. It answers OK, and the log has a warning. The end of a held button always works.
  HEOS commands and remote sequences with more than one step are not limited.
- A select step past the end of the list starts at the other end when the command has no `cycle`
  parameter.
- These commands answer with an error (400): a volume, repeat or delay that is a fraction, text or negative;
  a number value or step that is text; a bad `hold`; `seek` and `play_media` without their parameters.
- A number value is rounded and kept in the range. A number step is rounded and is at least 1.
- These commands answer with an error (501): media player text that is empty or cannot be sent to the
  receiver, and a media player command id sent to the remote entity.
- The error texts of the driver start with a lowercase letter.
- When a media source such as Online Music, Bluetooth, USB, HEOS, HD radio or the tuner has no title,
  the media player shows the name of the source as its title. A tuner shows its frequency first.
  While the receiver is off, the title stays empty.
- A restore and `config.json` accept a receiver name or serial number with control characters or over 100
  characters: the control characters are removed and the text is cut. A restore refused such a backup.
- A receiver in `config.json` or in a restored backup with a value that cannot be used still loads. The value
  takes its default or is dropped, with a warning in the log. An address that cannot be used is empty, and the
  driver looks the receiver up. Only a receiver without a valid `id` moves the file to `config.json.bad-<time>`
  or refuses the backup. Fields that the driver does not know are kept.
- The driver runs on the `ucr-integration` library of Unfolded Circle. It serves the Remote, announces the
  driver with mDNS and runs the setup.
- mDNS announces the host name `denonavr-rs.local`, not the host name of the computer.
- New setup. Tick _Advanced setup_ on the first page to enter the address of a receiver, back up or restore. In
  a later setup, it also changes the log level.
- A log level choice in _Advanced setup_ replaces the _Debug log_ checkbox. A debug log that was on must be
  chosen again. `settings.json` is not used.
- The log lines have a new layout and go to the standard output. `UC_LOG_LEVEL` sets the log level.
- `RUST_LOG` takes a level and `target=level` parts only. A `RUST_LOG` with a part that is not valid is ignored,
  with a warning. mDNS lines below info need a level for `mdns_sd` in `RUST_LOG`. At the level warn or error,
  the mDNS lines follow that level.
- A log level that was chosen in the setup replaces the level of `RUST_LOG`. A `RUST_LOG` with levels only for
  some targets keeps the other targets at `info`.
- The journal priority prefix is added whenever `JOURNAL_STREAM` is set and not empty.
- A backup of an earlier version cannot be restored: make a new backup after the update.
- A restored empty list removes all receivers.
- The receivers are listed in the order in which they were added, not by name.
- A command is answered at once, before it is sent to the receiver. An error that comes after the answer is
  only written to the log.
- Only Ctrl-C and SIGTERM stop the driver cleanly. Other signals that end a program, such as SIGQUIT, end it
  without the clean stop.
- The driver does not start when `UC_INTEGRATION_INTERFACE` is not an IP address,
  `UC_INTEGRATION_HTTP_PORT` is not a port number, or `UC_SETUP_TIMEOUT` is not a number. A setup has no time
  limit unless `UC_SETUP_TIMEOUT` sets one.
- With `RUST_LOG`, the messages of `UC_API_MSG_TRACING` need `ucr_integration::msg=debug`.
- A connect that a command starts, with its reconnects, stays until a Remote uses the receiver and then stops
  using it.
- The cargo feature `mdns-sd` is now `mdns`.
- The driver for the Remote is one static program. It does not depend on the system libraries of the Remote.
- Only the newest 3 `config.json.bad-<time>` files are kept. `<time>` is the time in UTC.
- A build file downloaded from a GitHub Actions run, for example of a pull request, is the `.tar.gz` or `.zip`
  file itself, not a zip that holds it.

### Fixed

- The setup stores a serial number with control characters without them. Such a `config.json` could not be
  read on the next start, and all receivers were gone.
- The setup does not add a receiver without an id.
- After a video signal change, the video sensors read the signal once more when the first answer has no
  resolution yet. A resolution that the receiver had sent before could stop this read.
- Without telnet, a tuner preset of the form `A1` to `G8` shows the new band and frequency at once.
- The log of a failed HEOS connect does not show titles or player names from the receiver answer.
- At the end of a setup that adds a receiver, the Remote finds all entities of that receiver.
- The log warns once for the media player and once for the remote entity about their simple command names over
  20 characters, and again only when these names change.

## [0.0.9-pre10] - 2026-12-11

### Changed

- The log shows a warning when the receiver stops answering on telnet twice in a row: the receiver may need a
  restart.

## [0.0.9-pre09] - 2026-12-11

### Fixed

- The media player sends the position to the Remote only when the Remote would show something new. When nothing
  played, each change sent position 0 again, and while HEOS played, a send went out every second with the same
  values.

## [0.0.9-pre08] - 2026-12-11

### Fixed

- Selecting an input that the receiver cannot switch to in the main zone does not turn the receiver on.
- The input list does not show `Source`. It is not an input and gave an error when selected.

## [0.0.9-pre07] - 2026-12-11

### Fixed

- With HEOS, after a wake-up of the Remote the progress bar does not jump back to the position before the
  standby.

## [0.0.9-pre06] - 2026-12-11

### Fixed

- With HEOS, the progress bar does not stand still or jump back by a second while many updates go out, for
  example right after a wake-up of the Remote. The position and its time always match.

## [0.0.9-pre05] - 2026-12-11

### Changed

- The log warning for a failed HEOS connect comes from the library: "HEOS connect failed, trying again", with the
  error, the wait before the next try and the address of the receiver.

### Fixed

- With HEOS, each update of the media player with a known position sends the position again, also when it is
  less than 1 s off the position that the Remote counts. After a long standby of the Remote, the position did
  not move until the next new state, length or title.
- With HEOS and two or more Remotes, a Remote that wakes up or connects again gets the position of now.
  Before, its progress bar stood still while the other Remote kept the receiver connected.
- With HEOS and AirPlay, the position does not drop to 0 for a moment when HEOS reports the playing item
  again, with another picture or after a short time without a title.

## [0.0.9-pre04] - 2026-12-10

### Changed

- With HEOS, an update of the media player sends the position only when it is 1 s or more off the position
  that the Remote counts, or with a new state, length or title.

### Fixed

- With HEOS, after a wake-up of the Remote, the media player keeps its play state until HEOS reports it or
  the receiver has given its first values. It does not show "on" for a short time.
- With HEOS, after a wake-up of the Remote, the first values wait for HEOS also when its first connect fails
  because the network is not ready yet.

## [0.0.9-pre03] - 2026-12-10

### Changed

- With HEOS, each update of the media player, except volume and mute, sends the position at that time, with a
  new time stamp.

### Fixed

- With HEOS, after a wake-up from standby, the position does not jump back to the position that was sent before
  the standby.

## [0.0.9-pre01] - 2026-12-10

### Changed

- The first item of the _Restore_ setup page has the label _Backup_, not _Integration upgrade_.
- A command parameter with a wrong type answers `Invalid parameter: <name>`, not `Missing parameter: <name>`.
- An empty `command` of the remote entity answers `Invalid parameter: command`. An empty command in a sequence
  answers `Invalid command in sequence`.
- The number entities accept a value that is a number as text.
- On a stop signal, the driver closes the connections to the Remote with the close code 1001 and stops fast.
- A restore refuses a backup with control characters, with a name, id or serial number over 100 characters, or with
  an address or host name that is too long or has white space.
- An address with a control character on a setup page answers `Invalid address: ...`.
- Error answers and log lines cut and escape text from the Remote. Values that the driver does not know, and command
  names in log lines, are in quotes.
- After a wake-up from standby, an entity keeps its value until the receiver gives the new one. Before, it got an
  empty value first and the real value some seconds later.
- With HEOS on a network source, the first values of the media player after a connect have what HEOS plays.
- After a wake-up from standby, the media player keeps `media_position` and `media_duration` of an item that still
  plays until HEOS reports the item and its position. Before, both were 0 for a moment.
- Releases have no macOS binaries.

### Fixed

- With HEOS, the position is sent to the Remote when an item starts again at the position that was sent last,
  for example after a restart of the track. The position 0 of a new item without a position is sent in the
  same way. Before, the Remote showed a wrong position.
- With HEOS, the media player shows the position and the length of a new item right after a track change. Before,
  both were 0 until HEOS reported the position again, some seconds later, or until the next play when the
  player paused at the track change.
- An answer of the receiver that belongs to another request does not clear or change the active speakers. This
  happened when another client, for example Home Assistant, read the receiver at the same time.
- After a change of the speaker preset, the Dirac filter, MultEQ, Dynamic EQ or the source, the driver asks the
  receiver for the values that depend on it. A busy receiver does not answer every query: the driver asks these
  queries once more after 4 seconds. The digital codec is asked once. Before, the values stayed old until the
  next connect.
- A busy receiver, for example one that plays from HEOS, can answer a query some seconds late. The setup and
  the start of a connection wait while the receiver still answers older queries, so they read all values of the
  receiver. Before, they could end without some values.

## [0.0.8] - 2026-12-07

### Changed

- A receiver that does not list its number of quick selects (smart selects on Marantz) gets 5, not 6.
  Quick select 6 is offered if the receiver reports it over telnet.

### Fixed

- Quick select (smart select on Marantz) 5 is offered on receivers that list 1 to 4 quick selects, for
  example the Marantz CINEMA 30 (it lists 4). With telnet, a receiver that an older version probed is
  probed again once to find quick select 6.

## [0.0.7] - 2026-12-06

### Added

- Setup option for the volume step of the volume up and down commands: 0.5 dB or 1 dB. A `volume_step` of
  1 or more from the Python integration is used as 1 dB.

## [0.0.6] - 2026-12-06

### Changed

- Log lines in the systemd journal have no level name in the text. The level is the journal priority, as
  in other integrations: the log of the Remote showed two levels for each line.
- Log lines in the systemd journal have the time without the date, for example `22:04:31.442Z`.

## [0.0.5] - 2026-12-06

### Changed

- Setup: the pages before the check of the receiver settings say that it takes about 20 seconds.

## [0.0.4] - 2026-12-06

### Fixed

- A receiver that was probed with version 0.0.1 could be asked for HDR, the FRL rate and the extended
  colorimetry after each connect, also when it does not have them. The driver now probes such a receiver
  once more, with the main zone on, and stores the values that it does not have.

## [0.0.3] - 2026-12-05

### Fixed

- After a driver update, the selects, sensors, switches and numbers could stay unavailable on the Remote
  for some time. The answer to `get_entity_states` now waits until the receiver is connected,
  at most 2 seconds, so that it has the states of the connection. The selects, sensors and
  numbers also send their state with each changed value.

## [0.0.2] - 2026-12-05

### Added

- Web interface over HTTPS on port 10443, for example on the AVR-X2700H. The driver finds the port and stores
  it in `config.json`.

### Changed

- Web interface pages that the receiver does not have are not read again: pages that answer 404, and pages
  that answer HTTP 500 on two connects. Some receivers take more than one second to answer each of them.
  The missing pages that earlier versions stored are not kept: in HTTP mode, the signal sensors can show
  once more until the first connect.
- A receiver without the web interface is not asked for its pages again after two connects in which both
  ports refused the connection.
- With telnet, HDR, the FRL rate and the extended colorimetry are not asked again when the receiver did not
  answer them three times in a row with the main zone on. With a stored probe, the driver stores them in
  `config.json`. The HDR and FRL sensors are then not shown. A line of the value from the receiver shows
  them again.
- The probe does not mark the digital codec as missing when the receiver does not answer its query: some
  receivers answer it only in some states. A mark that an earlier version stored is dropped, so the digital
  codec select, sensor and simple commands are shown again.

## [0.0.1] - 2026-12-04

First public release. The notes of the previews `0.0.1-pre01` to `0.0.1-pre14` are in the
[GitHub releases](https://github.com/henrikwidlund/uc-intg-denonmarantz/releases). See the
[README](README.md) for the details of each point.

### Added

- Integration driver for Denon and Marantz network receivers for the Remote Two and Remote 3. It
  runs on the Remote, on a computer or in Docker, next to the Python integration of the Remote
  software.
- Receivers that are set up with the Python integration work without a new setup: `config.json`,
  the entity names and the command names are the same.
- Setup: receivers are found on the network or added by address or host name. Options for each
  receiver: connection mode (telnet or HTTP only), manufacturer, all sources, tuner, signal check.
  Backup and restore of the configuration.
- Media player: power, volume and mute, input source, sound mode, navigation, menu, options, info,
  channel up and down, play and pause, stop, next and previous. Title, artist, album and cover for
  network audio and HD radio.
- HEOS on receivers that have it: the media player shows what HEOS plays, with position, length,
  repeat and shuffle, and play, pause, stop, next, previous, repeat and shuffle go to HEOS.
- Remote entity: the simple commands of the Python integration (about 370) and more, commands of
  older receivers, up to 15 UI pages, button mapping, repeat and command sequences.
- Selects: sound mode, input source, reference level, dynamic volume, dimmer, eco mode, monitor
  output, speaker preset, picture mode, digital codec, Dirac filter, Audyssey MultEQ mode, quick
  select, tuner band and tuner preset, network favorite and Bluetooth output.
- Switches for tone control, Dynamic EQ, the trigger outputs and the Bluetooth transmitter. Numbers
  for bass and treble.
- Sensors: volume, sound mode, input, mute, dimmer, eco mode, sleep timer, audio delay, audio and
  video signal, channels, resolution, HDR, color space, picture mode, tuner frequency and more.
- A receiver gets only the entities, simple commands and buttons of the features that it has.
- With telnet, values come from the receiver as events. In HTTP connection mode the driver polls
  the receiver.
- The receiver is read in less than one second after the Remote wakes up. A command that comes
  while the driver connects waits for the connection.
- A command that the receiver cannot run in its current state, or that came while the receiver was
  not connected, gets the answer OK and a line in the log: the Remote shows no error that must be
  closed.
- Debug log on the Remote, and release files for the Remote and for Linux, macOS and Windows.

[Unreleased]: https://github.com/henrikwidlund/uc-intg-denonmarantz/compare/v0.0.9-pre15...HEAD
[0.0.9-pre15]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre15
[0.0.9-pre14]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre14
[0.0.9-pre13]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre13
[0.0.9-pre12]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre12
[0.0.9-pre11]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre11
[0.0.9-pre10]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre10
[0.0.9-pre09]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre09
[0.0.9-pre08]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre08
[0.0.9-pre07]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre07
[0.0.9-pre06]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre06
[0.0.9-pre05]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre05
[0.0.9-pre04]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre04
[0.0.9-pre03]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre03
[0.0.9-pre01]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.9-pre01
[0.0.8]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.8
[0.0.7]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.7
[0.0.6]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.6
[0.0.5]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.5
[0.0.4]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.4
[0.0.3]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.3
[0.0.2]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.2
[0.0.1]: https://github.com/henrikwidlund/uc-intg-denonmarantz/releases/tag/v0.0.1
