# Denon and Marantz integration for Remote Two/3 (Rust)

Integration driver for the [Unfolded Circle](https://www.unfoldedcircle.com/) Remote Two and Remote 3.
It controls Denon and Marantz network receivers with the `denon-marantz` library.

The driver is an alternative to the Python integration that is part of the Remote software. Receivers that are set
up with the Python integration work without a new setup. See
[Compared to the Python integration](#compared-to-the-python-integration).

Contents:

- [Status](#status)
- [Features](#features)
  - [Which entities a receiver gets](#which-entities-a-receiver-gets)
  - [Commands that are not done](#commands-that-are-not-done)
  - [Speaker settings and Dirac Live](#speaker-settings-and-dirac-live)
  - [Press-and-hold](#press-and-hold)
- [Compared to the Python integration](#compared-to-the-python-integration)
- [Requirements](#requirements)
- [Install on the Remote](#install-on-the-remote)
  - [Update](#update)
- [Setup options](#setup-options)
  - [The probe](#the-probe)
- [Simple commands](#simple-commands)
  - [Buttons of the remote entity](#buttons-of-the-remote-entity)
- [Run on a computer](#run-on-a-computer)
  - [Docker](#docker)
- [Troubleshooting](#troubleshooting)
- [Debug log](#debug-log)
- [Backup and restore](#backup-and-restore)
- [Details](#details): more about the receivers and how the driver works inside
  - [Older receivers](#older-receivers)
  - [HTTP connection mode](#http-connection-mode)
  - [Values in config.json](#values-in-configjson)
  - [Connections](#connections)
  - [Address and host name](#address-and-host-name)
  - [Wake-up and lost connections](#wake-up-and-lost-connections)
  - [Commands while the driver connects](#commands-while-the-driver-connects)
  - [Log format](#log-format)
  - [systemd journal](#systemd-journal)
- [Build](#build)
  - [Release](#release)
  - [Version string](#version-string)
  - [Development](#development)
  - [Device tests](#device-tests)
- [Links](#links)
- [Credits](#credits)
- [License](#license)

## Status

Tested with a Denon AVC-A10H. HEOS is tested over the network, not with Bluetooth. Marantz receivers are only
tested with simulated receivers. The Audyssey values (MultEQ, Dynamic EQ) are not tested on a receiver with
Audyssey. Please report problems as [issues](https://github.com/henrikwidlund/uc-intg-denonmarantz/issues).

## Features

- **Media player**:
  - Power, volume and mute, input source, sound mode, navigation, menu, options, info, play and pause, stop,
    next and previous.
  - Channel up and down select the tuner presets, on receivers with a tuner.
  - Title, artist, album and cover for network audio (also USB and iPod) and HD radio.
  - Receivers with `CommApiVers` 0301 or higher have HEOS. On receivers with HEOS:
    - Network audio shows what HEOS plays, with position, length, repeat and shuffle.
    - While HEOS plays, play, pause, stop, next, previous, repeat and shuffle go to HEOS.
    - The repeat and shuffle buttons are shown only while HEOS plays in the main zone. An open media player
      screen shows the change after it is opened again. While the receiver is not connected, the media player
      keeps the buttons it had last.
    - Volume and mute stay on the receiver: HEOS shares one volume for all zones.
    - HEOS and covers need open ports, see [Requirements](#requirements).
  - Volume up and down change the volume by 0.5 dB or 1 dB, see the volume step in
    [Setup options](#setup-options).
  - A volume above the top of the scale that the receiver lists is set to the highest 0.5 dB step at or below
    the top.
- **Remote**:
  - The simple commands of the Python integration (about 370). The media player offers them too.
  - More simple commands: `BT_LEVEL_UP`/`DOWN`, `TACTILE_CHANNEL_*` (the channel of the tactile transducer,
    `CVTTR`), `SUBWOOFER_LEVEL_ADJUST_*` (`PSSWL ON` and `OFF`), and the commands of older receivers (see
    [Older receivers](#older-receivers)).
  - Up to 15 UI pages, button mapping, repeat and button sequences.
  - A command repeats up to 20 times, a sequence has up to 100 commands, and the delay between commands is
    up to 5 seconds. A repeat of 4 counts as 1: the Remote sends 4 for a held button. A sequence with more
    than 200 presses (commands times repeat) is refused.
  - A repeat of a sequence sends the whole sequence again. A new command or standby of the Remote ends a
    sequence or a repeat that still runs.
  - Press-and-hold is off by default. `UC_PRESS_AND_HOLD` (`1` or `true`) turns it on, see
    [Press-and-hold](#press-and-hold).
  - `channel_up` and `channel_down` are simple commands too, so that the buttons of the Remote can use them.
  - `SUBWOOFER_ON`, `SUBWOOFER_OFF`, `SUBWOOFER_TOGGLE` and `MDAX_MEDIUM` send the form that the receiver
    reports on telnet: `CVSW` on some stereo receivers, `PSMDAX MED` on some Marantz receivers. Until the
    receiver has reported its form, they send `PSSWR` and `PSMDAX MID`. `SUBWOOFER_TOGGLE` sends nothing
    until the receiver has reported if the subwoofer is on.
  - A command or a text that changes a speaker setting is not sent while a Dirac Live filter is active, see
    [Speaker settings and Dirac Live](#speaker-settings-and-dirac-live).
  - Text of up to 28 printable ASCII characters that is not a command name is sent to the receiver as it is.
  - A command name of the Remote that the receiver has no command for, for example `fast_forward`, is not
    sent: the driver answers OK and writes a line to the log. A sequence with such a name sends none of its
    commands.
  - `volume`, `select_source` and `select_sound_mode` are not simple commands: they need a parameter.
- **Selects**:
  - Sound mode, input source, reference level, dynamic volume, dimmer, eco mode.
  - With telnet also monitor output, speaker preset, picture mode, digital codec and, if the receiver has
    Dirac, the Dirac filter (only the slots that have a filter).
  - With telnet, the sound mode select offers the modes that the receiver lists for the current input.
- **Sensors**:
  - Volume (in dB and absolute), sound mode, input, mute, dimmer and eco mode.
  - With telnet also sleep timer, audio delay, audio signal and sampling rate, video signal, channels,
    resolution and bandwidth, video output port, HDR, pixel depth, FRL, color space (with BT.2020, for example
    `4:2:2/BT.2020`), picture mode, tuner frequency, all zone stereo and digital codec.
  - Some signal sensors also exist with HTTP only.
- **More entities** (with telnet, some also with HTTP only, see
  [HTTP connection mode](#http-connection-mode)):
  - Switches: tone control, Dynamic EQ, the three trigger outputs and the Bluetooth transmitter.
  - Switches with telnet only: subwoofer (one switch for all subwoofers), subwoofer level adjust, Cinema EQ,
    loudness management, speaker virtualizer, Neural:X, center spread, Audyssey LFC, graphic EQ, headphone EQ,
    dialog level adjust, front height, auto flag detect, tactile transducer and IMAX subwoofer mode.
  - The subwoofer switch (off), subwoofer level adjust, dialog level adjust and front height are not changed
    while a Dirac Live filter is active, and neither are the subwoofer level, center level, dialog level and
    bass sync numbers, see
    [Speaker settings and Dirac Live](#speaker-settings-and-dirac-live).
  - Numbers: bass and treble.
  - Numbers with telnet only: the levels of subwoofer 1 to 4 and the center level (-12 to 12 dB in steps of
    0.5), dialog level (-12 to 12 dB), dialog control (0 to 6 dB), LFE level (-10 to 0 dB), bass sync (0 to 16)
    and audio delay (0 to 500 ms; receivers from before about 2016 take 0 to 200 ms).
  - The level of subwoofer 2, 3 or 4 is offered after the receiver reported a level for that subwoofer or a
    higher one. The driver stores the highest one, see [Values in config.json](#values-in-configjson).
  - The center level, dialog control, LFE level and bass sync numbers are each offered after the receiver has
    answered the query of the value once. Some receivers never answer one of them, for example a Denon AVC-A10H
    the center level: such a receiver does not get that number. The driver stores the answered queries, see
    [Values in config.json](#values-in-configjson).
  - A subwoofer level change turns subwoofer level adjust on first when the receiver has reported it off, and
    a dialog level change does the same with dialog level adjust: the receiver uses the levels only while it
    is on. A receiver that does not report the setting gets only the level change.
  - Selects: the Audyssey MultEQ mode, the quick select (smart select on Marantz), the tuner band, the tuner
    preset and the Bluetooth output.
  - Sensors: the active Dirac filter, the Bluetooth level and the sound mode category (movie, music, game or
    pure; only if the receiver lists it).
  - A quick select can change the volume. The quick select, its simple commands and its UI page offer only
    the slots that the receiver has.
  - [Older receivers](#older-receivers) lists the selects and sensors of older receivers.

### Which entities a receiver gets

- Entities, simple commands and buttons of a feature that `Deviceinfo.xml` does not list are left out, for
  example the reference level, dimmer, eco mode, picture mode or Audyssey entities. Receivers from before about
  2016 list no features and get all of them.
- With telnet, all other entities exist on every receiver, except:
  - the Dirac select, sensor, commands (`DIRAC_LIVE_FILTER_*`) and buttons, which need a receiver with Dirac;
  - the entities of [older receivers](#older-receivers);
  - the tuner parts (see the next point).
- A receiver without an AM/FM tuner gets no tuner band and tuner preset selects, no tuner frequency sensor, no
  tuner commands and buttons, and no channel up and down on the media player. The setup option "Receiver has
  an AM/FM tuner" decides this.
  - Its default comes from `Deviceinfo.xml`, else from telnet while the receiver plays the tuner source, else
    from the model name: a Denon `AVC` model has no tuner.
  - If none of them works, the setup asks you. To let the driver find it out, select the tuner source on the
    receiver before the setup.
  - Many newer models have a tuner only in North America, and some have an analog input named `TUNER` without
    a tuner, so `Deviceinfo.xml` often cannot tell.
  - A receiver taken over from the Python integration has the tuner parts until the first connect shows that
    it has no tuner, or until it is configured again.
- A value that the receiver does not have shows `--`, for example the Audyssey settings of a receiver without a
  feature list and without Audyssey.

### Commands that are not done

For each answer that is not OK, the Remote shows an error that you must close. So in these cases the driver
answers OK and writes the reason to the log:

- A setting that the receiver does not accept in its current state is ignored. Examples: the reference level
  without Dynamic EQ, the tone control with a Dirac filter, or the Auro settings outside the Auro sound modes.
- These commands are not sent:
  - a select option that is not in the list;
  - a select step past the end of the list with `cycle` set to false;
  - a switch toggle while the state of the switch is not known;
  - a number step above one step of the number while its value is not known (for example a bass step of 2,
    or a subwoofer level step of 1 dB);
  - a number value outside the range that the receiver lists;
  - repeat and shuffle while HEOS does not play in the main zone;
  - a command that changes a speaker setting while a Dirac Live filter is active, see
    [Speaker settings and Dirac Live](#speaker-settings-and-dirac-live).
- A HEOS command that HEOS refuses because it is busy is sent once more after 0.25 seconds. If HEOS is still
  busy, the command is not done, and the log has a warning.
- A command is not done when the receiver is not connected or does not answer in time. The log has a
  warning. The command can be sent again. After a timeout the receiver can still run the command. An activity
  does not see that such a command failed.

The driver answers a command at once, before it is sent to the receiver. An error that comes after the answer is
only written to the log. A command that the driver cannot read, for example an unknown command or a bad
parameter, gets an error answer. Without press-and-hold, `stop_send` of the remote entity and of the media player
is not supported: a repeat of a remote command ends by itself.


### Speaker settings and Dirac Live

A Dirac Live filter is measured for one speaker setup. While a filter is active, a receiver changes its speaker
settings only after a warning in its own menu, but it takes some commands without one. After subwoofer off, a
Denon AVC-A10H reports all Dirac Live filter slots as empty and ignores a filter selection, until the receiver
is powered off and on again.

So on a receiver with Dirac Live, the driver sends none of these while a filter is active (the receiver reports
slot 1, 2 or 3 as selected), or while the receiver has not reported its filter yet:

- subwoofer off: the subwoofer switch, `SUBWOOFER_OFF`, and a `SUBWOOFER_TOGGLE` that would turn the
  subwoofers off;
- the subwoofer levels and subwoofer level adjust: the numbers, the switch, `SUBWOOFER1_LEVEL_UP` and the
  like, `SUBWOOFER_LEVEL_ADJUST_ON`, `_OFF` and `_TOGGLE`;
- the channel levels: `FRONT_LEFT_UP`, `SUB1_UP` and the like, `CHANNEL_VOLUMES_RESET`, and the center level
  number;
- front height (the switch and `FRONT_HEIGHT_ON`, `_OFF` and `_TOGGLE`) and the surround back mode
  (`SURROUND_BACK_MODE_*`);
- bass sync: the number and `BASS_SYNC_UP` and `_DOWN`;
- the dialog level and dialog level adjust: the number, the switch, `DIALOG_LEVEL_UP` and `_DOWN`,
  `DIALOG_LEVEL_ADJUST_ON`, `_OFF` and `_TOGGLE`;
- text that starts with `PSSWR OFF`, `CVSW OFF`, `PSSWL`, `CV` (but not `CVTTR` or `CVSW ON`), `PSCLV`, `PSFH:`,
  `PSSB:`, `PSBSC` or `PSDIL`, in upper or lower case and with any spaces.

Turn the Dirac Live filter off first: the commands are sent once the receiver has reported that no filter is
selected. A receiver without Dirac Live gets every command.

These are always sent: subwoofer on, the speaker presets, the effect speaker selection
(`EFFECT_SPEAKER_SELECTION_*`), the speaker virtualizer, the tactile channel (`TACTILE_CHANNEL_*`), the tactile
transducer, the LFE level, the IMAX subwoofer mode, and a query. A query is the name of a setting and `?`, for
example `PSSWL ?` or `CV?`. `CV` can have the code of a channel in front of the `?`, as in `CVFL ?`, and
`PSSWL` the digit of a subwoofer, as in `PSSWL2 ?`. Other text of these settings that ends with `?`, for
example `PSSWR OFF?`, `CVFL 50?` or `PSBSC 8?`, is not sent.

Each speaker preset has its own filter. So the commands of the list are also refused for a short time after a
speaker preset change, after the telnet connection was down, and after the main zone goes on, until the receiver
has answered a new filter query of the driver. The same holds after the driver selects a filter slot (the Dirac
filter select, `DIRAC_LIVE_FILTER_SLOT1` to `3` and text like `PSDIRAC 1`), and after the driver sends power on,
the power toggle or a source select (of the media player, of the input source select, the source commands
`INPUT_PHONO` to `INPUT_HD_RADIO` or text like `SITV`), also when the main zone is on already. The driver asks
again after each command while there is no answer. In a sequence, a command of the list that comes after one of
these commands needs a delay of about 2 seconds between the commands. After a power on from standby the time
counts from the moment the receiver reports that it is on, so the delay must be about half a second longer: an
AVC-A10H reports it 0.4 seconds after the command. With a shorter delay the command is not sent, and the
sequence ends there.

The answer is OK, and the log has one line at info level with the name of the receiver and the reason:
`Speaker settings are not changed while a Dirac Live filter is active`, or
`Speaker settings are not changed while the Dirac Live filter is not known yet`. While a filter is active or not
known, a toggle of one of these settings gets this answer also when the state of the setting is not known.

The receiver reports its filter only on telnet. In HTTP mode, a receiver with Dirac Live never gets these
commands. A receiver with Dirac Live that never reports its filter never gets these commands.

### Press-and-hold

With `UC_PRESS_AND_HOLD` set to `1` or `true`, the remote entity and the media player have the feature
`press_and_hold`. The Remote needs firmware newer than 2.15.0 (Integration API 0.22): an older Remote sends a
held button as repeats. A held button then repeats its command until you release it, on both entities by the
same rules:

- These commands repeat: volume up and down, the cursor keys, and each simple command whose receiver command
  ends with ` UP` or ` DOWN` (108 commands). These are the level steps: the channel levels (for example
  `FRONT_LEFT_UP`, `SUB1_UP`, `SUBWOOFER1_LEVEL_UP`), bass and treble, the dialog, LFE and Bluetooth levels, the
  delays, and the other sound settings with steps, such as `DIMENSION_UP` or `STAGE_WIDTH_UP`.
- The next send starts 100 ms after the start of the one before, 200 ms for the cursor keys, and only after the
  one before was sent. The time is per receiver step: with the volume step at 1 dB, one volume command is two
  receiver steps, so the next one starts after 200 ms. At 50 ms per step the receiver queues the steps, and the
  volume goes on after the release.
- Each other command is sent once when the hold starts, for example the tuner frequency and preset, page up
  and down, the network and surround mode steps, and channel up and down.
- The release, a `stop_send`, a new command, standby of the Remote and a lost connection end the repeat.
- A `stop_send` for the remote entity while no button is held ends a remote sequence or repeat that still runs.
  A `stop_send` for the media player while no button of the media player is held does nothing and is answered
  OK, also while a button of the remote entity is held.
- A held button of one entity ends the hold of the other entity of the same receiver.
- A held media player command that the driver does not send as a tap is not sent as a hold, with the same answer.
  The library holds a media player command only if it is a simple command or has no parameters, and not `on`,
  `off` and `toggle`: these are sent as taps.
- While a held button repeats, the driver reads no other values from the receiver: these reads wait while a
  command is sent and for 250 ms after it. With HTTP only, the driver reads the values that a command changed at
  the latest 2 seconds after the first command, so the shown volume can change during a long hold. A start after
  a wake-up of the Remote ends after the release.

It is off by default: the Remote firmware sends a tap at the press of a physical button before the hold
(remote-ui#127), so a held button gives one extra step. A held command that is sent once, for example
`mute_toggle`, `play_pause` or `next`, can then run twice. It is not checked yet that a Remote sends a held media
player button as a hold. If it does not, the button works as a tap, as without `UC_PRESS_AND_HOLD`.

## Compared to the Python integration

- The driver has its own driver id (`denonavr_rs`), because the Python integration cannot be stopped or
  uninstalled. After a switch from the Python integration, add the entities of this driver on the Remote and
  set up the activities and macros again.
- The `config.json` of the Python integration loads, and the entity names and the command names are the same, so
  receivers that are set up with the Python integration work without a new setup.
  - The driver adds more values to `config.json`, which the Python integration ignores. See
    [Values in config.json](#values-in-configjson).
  - The driver does not use or write the values `update_audyssey`, `zone2`, `zone3` and `timeout`, which
    only the Python integration uses.
  - A `timeout` that was set in the Python integration is lost when the driver saves the file: the Python
    integration then uses 2000 ms.
  - The volume step is 0.5 dB or 1 dB. A `volume_step` of 1 or more is used as 1 dB, any other value as
    0.5 dB. The driver writes 1 dB as `1.0` and does not write 0.5 dB: the Python integration then uses 0.5.
  - A `volume_step` other than 0.5 or 1 that was set in the Python integration is lost when the driver saves
    the file: the Python integration then uses 0.5 for a value below 1 and 1.0 for a value above 1.
- The receiver is read in less than one second after the Remote wakes up. The values of telnet and the web
  pages follow in the background.
- With telnet, values come from the receiver as events. Receivers from about 2016 and later are also asked
  for the signal info, see the signal check in [Setup options](#setup-options).
- Entities keep their state while the Remote sleeps.
- Only receivers with entities in use are connected. The Python integration connects all of them. See
  [Connections](#connections).

## Requirements

- A Denon or Marantz network receiver.
- The receiver and the driver are on the same network, or you enter the address of the receiver in the setup.
  The driver runs on the Remote, or on a computer.
- Network control is on in the receiver, also in standby. A fixed IP address (reservation in the router)
  or a host name is recommended.
- Open ports:
  - The driver must be able to reach the receiver on TCP port 1255 (HEOS).
  - The Remote must be able to reach the receiver on TCP port 8015 (covers from AirPlay and USB, seen on an
    AVC-A10H): the driver sends the cover URL of the receiver to the Remote as it is.
- With telnet, turn the receiver on before you add it: the setup asks the receiver which values it has, and
  the main zone must be on for this. See [The probe](#the-probe).
- Some old receivers allow only one telnet connection. If telnet does not work for you, use the connection
  mode _Use HTTP connection_. See [HTTP connection mode](#http-connection-mode).

## Install on the Remote

1. Download `uc-intg-denonmarantz-rs-<version>-aarch64.tar.gz` from the
   [releases](https://github.com/henrikwidlund/uc-intg-denonmarantz/releases).
2. Web configurator: Integrations > Add new > Install custom. Choose the file. Remove the receiver from the
   Python integration, so that only one integration is connected to it.
3. Set up the receiver in one of these ways:
   - To keep the old setup, copy the `config.json` of the Python integration to the configuration folder of
     the driver. The driver then reads `CommApiVers` at the first connect. Add the entities of this driver
     on the Remote and set up the activities and macros again: entities that were added with the Python
     integration belong to that integration. Repeat and shuffle are shown while HEOS plays.
   - Otherwise start the setup. On the first page, leave _Advanced setup_ off. The setup searches the
     network. When it finds nothing, a page says so: check the [requirements](#requirements) and choose _Next_
     to search again. If the setup fails, run it again. The receiver must send its description.

Run the setup again to add, remove or configure a receiver. Tick _Advanced setup_ on the first page for more:
enter the address of a receiver, back up, restore, or change the log level. _Reset the configuration and set up
again_ starts a new setup.

A first setup replaces the configured receivers when it adds a receiver or restores a backup, for example
after the integration was removed from the Remote and added again. A setup that is canceled keeps them. The
receivers are listed in the order in which they were added.

### Update

Install the new version the same way: _Install custom_ with the new file. Or use the
[Integration Manager](https://github.com/JackJPowell/uc-intg-manager) by JackJPowell.

After an update, the Remote takes the new features of the media player: an open media player screen shows them
after it is opened again. Add the media player and remote entities again to get new UI pages and simple
commands.

When the driver finds other values on the receiver, for example after a new probe (a firmware update or _Check
again which settings the receiver has_), the driver log says that the receiver values changed. The Remote takes
the new features of the media player: an open media player screen shows them after it is opened again. Add the
media player and remote entities again to get new UI pages and simple commands.

## Setup options

After a change of the options, the Remote takes the new features of the media player: an open media player
screen shows them after it is opened again. Add the media player and remote entities again to get new UI pages
and simple commands.

For each receiver, when you add it or choose _Configure a receiver_:

- _Show all sources_: the source select and the source list of the media player also show the sources that are
  turned off (not in use) in the receiver.
- _Select manufacturer_: Denon or Marantz. The brand comes from what the receiver reports. If it reports none,
  or before it is read, this setting is used.
- _Connection mode_: _Use Telnet connection_ or _Use HTTP connection_. See
  [HTTP connection mode](#http-connection-mode).
  - A change to HTTP only removes the entities that need telnet from the entities that the integration
    offers. If you added such entities on the Remote, they stay there as unavailable. Remove them in the web
    configurator of the Remote.
- _Device supports Dirac_: the Dirac filter select, sensor, commands and buttons need it.
  - Its default comes from the receiver. If the receiver does not answer during the search, the default is
    off.
  - _Configure a receiver_ shows the saved value if the receiver does not answer.
- _Receiver has an AM/FM tuner_: see [Which entities a receiver gets](#which-entities-a-receiver-gets).
- _Volume step of the volume up and down commands_: 0.5 dB or 1 dB, for the media player and the remote.
  The default is 0.5 dB.
  - The receiver changes the volume by 0.5 dB for each command. With 1 dB, the driver sends two commands.
  - If the second command fails, the log has a line and the Remote gets no error.
- Signal check (_Check the signal info every N seconds_): receivers from about 2016 and later are asked for the
  signal info every 5 seconds while they are on, because they do not report every change.
  - This option sets the time: 0 turns the check off, else 3 to 3600.
  - While telnet is down, the signal is read over HTTP at this time, rounded up to a step of 10 seconds.
  - Older receivers have no such check, and the setup does not show the option for them.

These options come on the page after the choice of the receiver, with the defaults of the chosen receiver.

With _Advanced setup_ ticked on the first page, _Configure a receiver_ also has the IP address or host name of
the receiver. See [Address and host name](#address-and-host-name).

### The probe

With telnet, adding a receiver ends with a check of the values that the receiver has (the probe). There is no
probe in HTTP mode.

- The setup asks the receiver for each value, with one query per value. The queries only read.
- The probe takes about 20 seconds, and longer while the receiver sends many lines. The limit is 5 minutes, with up
  to 3 tries.
- Entities, simple commands and buttons of a value that the receiver does not answer are left out.
- Values that the receiver may not answer in its current state stay, for example a sound mode setting or a
  value of a zone that is off.
- The probe needs the main zone on. If it is off, the setup asks you to turn the receiver on, or to skip the
  check. The driver never turns the receiver on.
- A new probe keeps the results of the earlier probes for the values that it cannot check.

When a new probe runs:

- _Check again which settings the receiver has_ (on the page of _Configure a receiver_, off by default)
  probes the receiver again when you save the options, with the same steps.
- The driver probes by itself when the main zone is on and it has read the values of the receiver after a
  connect or a telnet reconnect, in one of these cases:
  - No probe is stored: a receiver from an older version or from the Python integration, or a skipped or
    failed probe.
  - The last probe did not finish in time.
  - The firmware of the receiver changed (also another HEOS version).
  - The last probe has HDR, the FRL rate or the extended colorimetry in `unknown` and not in `absent`: a
    probe of version 0.0.1, or a probe where the receiver was asked for the value again or the main zone
    went off.
  - The last probe has no count of the quick selects: a probe of an older version.
- A stored probe without a HEOS version gets the version when HEOS is ready, without a new probe.
- In one connection, the driver does not probe by itself again after a probe result was stored, or after a
  probe of the driver failed for another reason than a main zone that is off or a lost telnet connection.
- A probe that lost the telnet connection is made again after the reconnect.

Which connection the probe uses:

- The probe uses the telnet connection of the driver, as some old receivers allow only one.
  - While it runs, the driver does not read other values. Commands from the Remote are still sent.
  - A probe of the setup ends a probe of the driver.
  - The driver stores the result, also when the setup ends before the end of the probe.
  - After the probe, the reads of the driver leave out the values that the receiver does not have.
- While the driver connects, waits for its next connect, or its telnet connection is down, the setup waits up
  to 15 seconds for the telnet connection. Without it, the receiver is saved without the probe, and the driver
  makes the check later if one is due.
- The setup opens its own connection only when the driver does not want a telnet connection or does not run
  the receiver: in HTTP mode, while no Remote uses the receiver and the driver is not connected, for a new
  receiver, or for a receiver that the driver stopped after repeated internal errors.
  - The driver stores that result too.
  - A probe on the own connection of the setup ends with the setup.
  - On a receiver with HEOS, the setup also opens HEOS and waits up to 5 seconds after the probe for it, so
    that the result has the HEOS version. If the result has no HEOS version, the driver adds it when HEOS is
    ready.
  - The own connection needs the stored values of the receiver. For a receiver without them (from the Python
    integration, before the driver connected to it), a new check on the configure page saves the receiver
    without the probe.
  - If the receiver refuses the connection, the receiver is saved without the probe, and the driver makes
    the check later if one is due.

## Simple commands

An activity or a macro sends a simple command by its name. The media player and the remote entity have the
simple commands of this table. `resources/commands.tsv` is the full list: 462 commands, with the name in the first
column. A receiver gets only the commands that it has, see
[Which entities a receiver gets](#which-entities-a-receiver-gets) and [Older receivers](#older-receivers).

| Group | Names | Examples | What the commands do |
|---|---|---|---|
| Input source | `INPUT_*`, but not `INPUT_MODE_*` | `INPUT_BD`, `INPUT_TV` | Select an input source. |
| Input mode | `INPUT_MODE_*`, `DIGITAL_INPUT_*` | `INPUT_MODE_HDMI`, `DIGITAL_INPUT_PCM` | Set the input mode or the digital input of the source. |
| Quick select | `QUICK_SELECT_*` (Denon), `SMART_SELECT_*` (Marantz) | `QUICK_SELECT_1`, `SMART_SELECT_MEMORY_1` | Call a quick select or a smart select. A name with `MEMORY` stores it. |
| Zone favorite | `ZONE_FAVORITE_*` | `ZONE_FAVORITE_1`, `ZONE_FAVORITE_MEMORY_1` | Call a zone favorite. A name with `MEMORY` stores it. |
| Sound mode | `SURROUND_MODE_*` | `SURROUND_MODE_STEREO`, `SURROUND_MODE_NEXT` | Select a sound mode, or go to the next or the previous one. |
| Sound mode settings | `SOUND_MODE_NEURAL_X_*`, `CINEMA_EQ_*`, `CENTER_SPREAD_*`, `LOUDNESS_MANAGEMENT_*`, `SPEAKER_VIRTUALIZER_*`, `EFFECT_SPEAKER_SELECTION_*`, `DRC_*`, `PANORAMA_*`, `DIMENSION_*`, `CENTER_WIDTH_*`, `SURROUND_LEVEL_COMP_*`, `ROOM_SIZE_*`, `DOLBY_ATMOS_TOGGLE`, `PRO_LOGIC_MODE_*`, `SURROUND_BACK_MODE_*`, `FRONT_HEIGHT_ON`/`OFF`/`TOGGLE`, `DYNAMIC_COMPRESSION_*`, `AUTO_FLAG_DETECT_*`, `STAGE_*`, `HEIGHT_GAIN_*` | `CINEMA_EQ_ON`, `DRC_AUTO` | Change a setting of the sound mode. |
| IMAX | `SOUND_MODE_IMAX_*`, `IMAX_*` | `SOUND_MODE_IMAX_AUTO`, `IMAX_HPF_80HZ` | Turn IMAX on (auto) or off and change the IMAX audio settings. |
| Auro-3D | `AUROMATIC_3D_*`, `AURO_3D_MODE_*` | `AUROMATIC_3D_PRESET_MOVIE`, `AURO_3D_MODE_DIRECT` | Change the Auro-Matic 3D preset and strength and the Auro-3D mode. |
| MultEQ, Dynamic EQ and Dynamic Volume | `MULTIEQ_*`, `DYNAMIC_EQ_*`, `DYNAMIC_VOLUME_*`, `AUDYSSEY_*`, `REFERENCE_LEVEL_OFFSET_*`, `CONTAINMENT_AMOUNT_*` | `MULTIEQ_FLAT`, `DYNAMIC_VOLUME_LIGHT` | Change the MultEQ mode, Dynamic EQ, the reference level offset, Dynamic Volume, Audyssey LFC with its containment amount, and Audyssey DSX. |
| Dirac Live | `DIRAC_LIVE_FILTER_*` | `DIRAC_LIVE_FILTER_SLOT1`, `DIRAC_LIVE_FILTER_OFF` | Select a Dirac Live filter slot or turn the filter off. For a receiver with Dirac. |
| Tone and audio | `ENABLE_TONE_CONTROL`, `DISABLE_TONE_CONTROL`, `BASS_UP`/`DOWN`, `TREBLE_UP`/`DOWN`, `GRAPHIC_EQ_*`, `HEADPHONE_EQ_*`, `AUDIO_RESTORER_*`, `MDAX_*` (Marantz), `DAC_FILTER_MODE_*` (Marantz), `DELAY_*` | `BASS_UP`, `GRAPHIC_EQ_TOGGLE` | Change the tone control, bass, treble, the graphic EQ, the headphone EQ, the audio restorer, `MDAX`, the DAC filter and the delay. |
| Channel levels | `<channel>_UP`, `<channel>_DOWN`, `CHANNEL_VOLUMES_RESET` | `FRONT_LEFT_UP`, `SUB1_DOWN` | Step the level of one channel up or down, or reset the channel levels. Another name that ends with `_UP` or `_DOWN` is in the group of its first words. There are 33 channels, for example `CENTER`, `SURROUND_LEFT` and `TOP_FRONT_RIGHT`. |
| Subwoofer and LFE | `SUBWOOFER*`, `LFE_*`, `BASS_SYNC_*` | `SUBWOOFER_TOGGLE`, `LFE_UP` | Turn the subwoofer or subwoofer level adjust on or off, step the subwoofer levels, the LFE level and bass sync, and set the LFE level of the 7.1 input. |
| Dialog | `DIALOG_*` | `DIALOG_ENHANCER_LOW`, `DIALOG_LEVEL_UP` | Change the dialog enhancer, dialog control, dialog level adjust and the dialog level. |
| Video and HDMI | `OUTPUT_*`, `VIDEO_PROCESSING_MODE_*`, `PICTURE_MODE_*`, `HDMI_*`, `INSTA_PREVUE_*`, `AUTO_LIP_SYNC_*` (Marantz) | `OUTPUT_AUTO`, `PICTURE_MODE_MOVIE` | Select the monitor output, the video processing mode and the picture mode, and change HDMI audio decode, HDMI CEC, InstaPrevue and auto lip sync. |
| Display and menus | `DIMMER_*`, `ILLUMINATION_*` (Marantz), `INFO_MENU`, `CHANNEL_LEVEL_ADJUST_MENU`, `STATUS` (Denon), `PAGE_UP`/`DOWN`, `SOURCE_MENU_*` | `DIMMER_TOGGLE`, `INFO_MENU` | Change the dimmer or the illumination, open a menu, show the status, or page up or down. |
| Power and system | `ECO_*`, `AUTO_STANDBY_*`, `SLEEP_TIMER_*`, `TRIGGER1_*` to `TRIGGER3_*`, `NETWORK_RESTART`, `REMOTE_CONTROL_LOCK_*`, `PANEL_LOCK_*`, `ALL_ZONE_STEREO_*` | `ECO_AUTO`, `SLEEP_TIMER_30MIN` | Set the eco mode, auto standby, the sleep timer, a trigger output, the remote control lock, the panel lock and all zone stereo, or restart the network. |
| Speaker preset | `SPEAKER_PRESET_*` | `SPEAKER_PRESET_1`, `SPEAKER_PRESET_TOGGLE` | Select speaker preset 1 or 2, or switch between them. |
| Bluetooth | `BT_*` | `BT_TRANSMITTER_ON`, `BT_LEVEL_UP` | Turn the Bluetooth transmitter on or off, set its output mode and step the Bluetooth level. |
| Tactile transducer | `TACTILE_*` | `TACTILE_TRANSDUCER_ON`, `TACTILE_CHANNEL_LEVEL_UP` | Turn the tactile transducer or its channel on or off, step their levels and set the low-pass filter. |
| Tuner | `TUNER_*` | `TUNER_PRESET_UP`, `TUNER_BAND_FM` | Step the frequency or the preset, and set the band and the tuning mode. For a receiver with a tuner. |
| Network audio | `NETWORK_*`, but not `NETWORK_RESTART` | `NETWORK_NEXT`, `NETWORK_REPEAT_ALL` | Repeat, random, next, previous and page for network audio on receivers without HEOS. |

- 19 of the commands with `TOGGLE` in the name need telnet. They have `telnet` in the second column of the file.
- Text that is not a command name is sent to the receiver as it is, see [Features](#features).

The remote entity also has these simple commands: `play_pause`, `stop`, `next`, `previous`, `volume_up`,
`volume_down`, `mute_toggle`, `mute`, `unmute`, `cursor_up`, `cursor_down`, `cursor_left`, `cursor_right`,
`cursor_enter`, `back`, `menu`, `context_menu`, `info`, `channel_up` and `channel_down`.

### Buttons of the remote entity

The remote entity maps the buttons of the Remote to these commands by default. No button has a command for a
long press.

| Button | Command |
|---|---|
| Back | `back` |
| D-pad up, down, left, right, middle | `cursor_up`, `cursor_down`, `cursor_left`, `cursor_right`, `cursor_enter` |
| Volume up, volume down, Mute | `volume_up`, `volume_down`, `mute_toggle` |
| Power | The `toggle` command of the entity. |
| Prev, Play, Next | `previous`, `play_pause`, `next` |
| Channel up, channel down | `channel_up`, `channel_down` |

## Run on a computer

The driver can also run on a computer as an external integration. The Remote finds it with mDNS.

Each release has binaries for Linux and Windows, for amd64 and arm64.
The Linux binaries are static and run on any distribution.
Unpack the archive and start `uc-intg-denonmarantz` (`uc-intg-denonmarantz.exe` on Windows).
To build and run it from the source code:

```shell
cargo run --release
```

After the driver starts, add it on the Remote:

1. Web configurator: Integrations > Add new > Add new integration.
2. Wait until _Denon and Marantz AVR Network Receivers (Rust)_ shows up in the dialog, and choose it.
3. The setup starts. Do it as in [Install on the Remote](#install-on-the-remote), from step 3.

| Variable                         | Default           | Description                                                  |
|----------------------------------|-------------------|--------------------------------------------------------------|
| `UC_CONFIG_HOME`                 | working directory | Folder for the configuration file.                           |
| `UC_INTEGRATION_INTERFACE`       | `0.0.0.0`         | IP address of the network interface to listen on.            |
| `UC_INTEGRATION_HTTP_PORT`       | `9090`            | WebSocket port.                                              |
| `UC_INTEGRATION_WEBSOCKET_TOKEN` | none              | Token that a Remote must send to use the driver.             |
| `UC_DISABLE_MDNS_PUBLISH`        | `false`           | `true` or `1`: do not announce the driver with mDNS.         |
| `UC_MDNS_LOCAL_HOSTNAME`         | `denonavr-rs`     | Host name that mDNS announces. `.local` is added if missing. |
| `UC_SETUP_TIMEOUT`               | no limit          | Setup timeout in seconds. `0`: no limit.                     |
| `UC_API_MSG_TRACING`             | off               | Log text messages at debug level: `all`, `in` or `out`.      |
| `UC_LOG_LEVEL`                   | `info`            | Log level: `trace`, `debug`, `info`, `warn` or `error`.      |
| `UC_PRESS_AND_HOLD`              | off               | `1` or `true`: [press-and-hold](#press-and-hold).            |
| `RUST_LOG`                       | none              | Level and levels per target: `info,denon_marantz=debug`.     |

`ucr-integration` reads the `UC_` variables, except `UC_PRESS_AND_HOLD`, which the driver reads once at the start.
An empty variable counts as not set. The driver does not start when `UC_INTEGRATION_INTERFACE` or
`UC_INTEGRATION_HTTP_PORT` has a value that cannot be used. A `UC_SETUP_TIMEOUT` that is not a whole number of
seconds, such as `5m`, counts as not set, with an error in the log. A `UC_PRESS_AND_HOLD` other than
`1`, `true`, `0` or `false` leaves press-and-hold off, with a warning in the log. Ctrl-C stops the driver. On
Linux and macOS, SIGTERM stops it too.

With `UC_INTEGRATION_WEBSOCKET_TOKEN`, a Remote must send this token before it can use the driver, and the mDNS
announcement says that a token is needed. The token is not logged. The variable is for a driver that runs on a
computer.

A level in `RUST_LOG` replaces the level of `UC_LOG_LEVEL`. A `RUST_LOG` with a part that is not valid is ignored
with a warning in the log. A `UC_LOG_LEVEL` that is not a level gives `info`, with no warning. A log level that was
chosen in the setup replaces the level of both variables, see [Debug log](#debug-log). mDNS lines below info level
are logged only when `RUST_LOG` has a level for `mdns_sd`. At the level warn or error, the mDNS lines follow that
level. The same holds for the WebSocket crates `tungstenite` and `tokio_tungstenite`.

The messages of `UC_API_MSG_TRACING` are debug lines with the target `ucr_integration::msg`. Backup data is not in
them. They are logged when the log level has them: with a debug level from the setup or from `UC_LOG_LEVEL`, or
with `RUST_LOG=info,ucr_integration::msg=debug`.

Files in the configuration folder:

- `config.json`: the receivers.
- `log_level.json`: a log level that was chosen in the setup. A `log_level.json` that cannot be read is ignored
  with a warning in the log.
- `config.json.bad-<time>`: a `config.json` that could not be read, or that has a receiver without a valid `id`,
  is kept with this name. `<time>` is the time in UTC, for example `20261219T101500Z`. A name that is taken gets
  `-1`, `-2` and so on. Only the newest 3 of these files are kept. Names with the Unix time in seconds, from
  earlier versions, count as older.

Without `UC_INTEGRATION_WEBSOCKET_TOKEN`, the driver does not check who connects: each client that can reach the
port can send commands, run the setup and read the backup. The connection is not encrypted, also with a token.
Run the driver only on a network that you trust.

### Docker

Tags publish the image `henrikwidlund/uc-intg-denonmarantz` on Docker Hub, for amd64 and arm64. The tag must be
a valid version, the tag commit must be on `main`, and `CHANGELOG.md` must have a section with text for the tag.

```shell
docker run -d --network host -v uc-intg-denonmarantz:/data henrikwidlund/uc-intg-denonmarantz
```

- The configuration is in `/data`. Keep `UC_CONFIG_HOME` at `/data`.
- `--network host` lets the driver search for receivers and announce itself with mDNS. It works on Linux only.
- Without host networking (macOS, Windows), publish the port with `-p 9090:9090` and add
  `-e UC_DISABLE_MDNS_PUBLISH=true`. Add the driver to the Remote with the IP address of the computer. Enter the
  address of the receiver in the setup, because the search needs multicast.
- The port is 9090. Set `UC_INTEGRATION_HTTP_PORT` to change it.
- `UC_INTEGRATION_WEBSOCKET_TOKEN` sets a token that a Remote must send to connect. Without the variable, the
  driver does not check who connects. See the note about the token in [Run on a computer](#run-on-a-computer).
- The image runs as user `65532`. A named volume works as it is. For a folder on the host, give that user
  write access.
- The image has no shell. Set the variables in the table above with `-e`.

## Troubleshooting

- **The setup does not find the receiver**: the search finds receivers only on the same network as the driver.
  Tick _Advanced setup_ on the first page. In a later setup, choose _Add a new receiver_ next. Choose _Enter the
  address_ and enter the address of the receiver. If the setup fails, run it again. The receiver must send its
  description.
- **Telnet does not work**: some old receivers allow only one telnet connection. Use the connection mode
  _Use HTTP connection_. See [HTTP connection mode](#http-connection-mode).
- **No HEOS media info or no covers**: the driver must reach the receiver on TCP port 1255 (HEOS), and the
  Remote on TCP port 8015 (covers). See [Requirements](#requirements).
- **Tuner entities are missing or there are too many**: set "Receiver has an AM/FM tuner" in the setup. See
  [Which entities a receiver gets](#which-entities-a-receiver-gets).
- **New UI pages or simple commands are missing after an update, or after the driver log says that the receiver
  values changed**: add the media player and remote entities again.
- **Entities are unavailable after a change to HTTP only**: they need telnet. Remove them in the web
  configurator of the Remote.
- **A button does nothing**: a receiver ignores a command that it does not have, so a button can do nothing on
  some models.
- **A setting does not change**: the receiver does not accept it in its current state. The log has a line that
  says why.
- **The receiver stays unavailable after an error in the driver**: after such an error, the driver starts the
  receiver again, at most 3 times in 10 minutes. After the next error it stays unavailable. To start it again,
  run the setup again and finish _Configure a receiver_ for the receiver, or restart the driver. Then add the
  log to a [bug report](https://github.com/henrikwidlund/uc-intg-denonmarantz/issues/new/choose): it has the
  error lines.
- **Other errors**: turn on the [debug log](#debug-log) and add the log to a
  [bug report](https://github.com/henrikwidlund/uc-intg-denonmarantz/issues/new/choose).

## Debug log

For an error report, turn on the debug log: run the setup again, tick _Advanced setup_ on the first page, choose
_Change the log level_ and then _Debug for this driver only_.

The driver, the `denon-marantz` library and `ucr-integration` then write more lines to the log. It takes effect at
once and stays on after a restart. When you are done, choose the first item, _Default (info)_, the same way. Debug
and trace levels make the driver slower.

The WebSocket library (`tungstenite`) logs every message between the Remote and the driver in full at trace
level. It does so only when `RUST_LOG` has `tungstenite=trace`, for example `RUST_LOG=info,tungstenite=trace`: no
level that you choose in the setup turns it on. Such a log holds the values of a setup and the data of a backup: do
not share it.

The list also has the levels _error_, _warn_, _info_, _debug_ and _trace_ for the whole log, and _Trace for this
driver only_. A chosen level replaces the level of `UC_LOG_LEVEL` and `RUST_LOG`. The levels per target in
`RUST_LOG` stay, except for the targets that a _for this driver only_ item sets. A _for this driver only_ item sets
the targets of the driver and keeps the level of the rest. A `debug_log` value in `settings.json` from an earlier
version is not used: choose the level again. `settings.json` can be deleted.

[Log format](#log-format) explains the log lines.

## Backup and restore

- Backup: run the setup again, tick _Advanced setup_ on the first page, and choose _Back up the
  configuration_. Copy the text and keep it in a safe place.
- Restore: tick _Advanced setup_ on the first page and choose _Restore a backup_, in the menu or on the next
  page of a new setup. Paste the text.
- A restore replaces all configured receivers. An empty list removes all receivers.
- A receiver of the backup that is configured keeps the values that the driver learned from the receiver: the
  newer probe result, the higher count of reported quick selects, the higher `reported_subwoofers` and the
  `answered_queries`. The driver writes them to `config.json` again, see
  [Values in config.json](#values-in-configjson).
- The log level is not in the backup.
- A backup made with a version before 0.0.9-pre11 cannot be restored: make a new backup after the update.
- A restore refuses a backup with a receiver that is not an object, or with an id that is missing, not a
  text, empty, twice, over 100 characters or with control characters. Other values that cannot be used are read as in `config.json`, see
  [Values in config.json](#values-in-configjson).
- The texts that the driver learned from the receiver, for example its name and serial number, do not make a
  restore fail: control characters are removed, and a name or serial number over 100 characters is cut.
  `config.json` is read in the same way.
- The driver never writes the backup data to the log, but a `RUST_LOG` with the trace level for `tungstenite`
  does, see [Debug log](#debug-log).

## Details

This part explains more about the receivers and how the driver works inside. Most users do not need it.

### Older receivers

The driver reads `CommApiVers` from `Deviceinfo.xml`. It decides which commands and entities of older receivers
are offered, from the Denon and Marantz protocol specs:

| `CommApiVers` | Receivers | Spec |
|---|---|---|
| 0210 Denon | 2012 and 2013, for example AVR-3313, AVR-X2000, AVR-X4000 | Denon 2012 and 2013 |
| 0250, 0300 | 2014 and 2015, for example AVR-X1100W, AVR-X2100W, AVR-X4100W | Denon and Marantz 2014 to 2016 |
| 0210 Marantz | 2013, for example SR5008, NR1604 | Marantz 2013 |
| 0301 and higher | 2016 and later, with HEOS | current specs |

A receiver with another value, without a value, or not read yet gets all of them. The brand comes from what the
receiver reports. If it reports none, or before it is read, the brand setting is used. A receiver ignores a command
that it does not have, so a button can do nothing on some models.

- Simple commands: `PRO_LOGIC_MODE_*`, `SURROUND_BACK_MODE_*`, `FRONT_HEIGHT_ON`/`OFF`/`TOGGLE`,
  `DYNAMIC_COMPRESSION_*`, `AUTO_FLAG_DETECT_*`, `DIALOG_LEVEL_ADJUST_*`, `DIALOG_LEVEL_UP`/`DOWN`,
  `AUDYSSEY_DSX_*`, `STAGE_WIDTH_UP`/`DOWN`, `STAGE_HEIGHT_UP`/`DOWN`, `HEIGHT_GAIN_*`,
  `EFFECT_SPEAKER_SELECTION_OFF`, `INSTA_PREVUE_*`, `SOURCE_MENU_*`, `INPUT_MODE_7_1_IN`, `LFE_7_1_IN_*`, and
  `NETWORK_*` (repeat, random, next, previous, page) for network audio on receivers without HEOS.
  - The toggles need telnet, except `NETWORK_REPEAT_TOGGLE` and `NETWORK_RANDOM_TOGGLE`.
  - The dialog level commands and the 7.1 input commands (`INPUT_MODE_7_1_IN`, `LFE_7_1_IN_*`) are also in the
    current specs.
  - No spec in the table has auto flag detect. Its commands and its sensor come only for a receiver that gets
    all commands.
- Sensors (telnet): Pro Logic mode, surround back mode, front height, dynamic compression, auto flag detect,
  Audyssey DSX, stage width and height, height gain, InstaPrevue. The driver asks for these values after each
  connect.
- Sensors (telnet): Dialog Level Adjust and dialog level. They are in the specs of 0250 and 0300 and in the
  current ones. The driver asks for them after each connect.
- Selects (telnet): network favorites on receivers without HEOS (36 on 0250 and 0300, else 56), and the
  tuner presets on receivers that may have a tuner.
  - They show the names that the receiver reports, or the frequency of a tuner preset without a name. A tuner
    preset that the receiver reports empty is not shown. While no tuner preset has a name or a frequency, the
    select shows `Preset n` for all.
  - The driver asks for the names once per telnet connection, the first time the receiver is on and the tuner
    or network audio plays, and keeps them in `config.json`. Until then the selects show `Preset n` and
    `Favorite n`.
  - On older receivers a tuner preset is selected only after the receiver has shown if its presets are `01` to
    `56` or `A1` to `G8`; the driver saves this. Receivers with 0301 and higher use `01` to `56`.
  - On some older US models the receiver does not report the tuner frequency and preset.

Commands with a number are sent as raw text with the remote entity:

| Text | What it does |
|---|---|
| `NSB00` to `NSB55` | Play network favorite 1 to 56, 1 to 36 on 0250 and 0300 (receivers without HEOS) |
| `NSC00` to `NSC55` | Save what plays as network favorite 1 to 56, 1 to 36 on 0250 and 0300 |
| `TFAN` + 6 digits | Tune the tuner (FM: `TFAN010110` = 101.10 MHz, AM: `TFAN105000` = 1050 kHz) |
| `TPANMEM01` to `TPANMEM56` | Save the tuned station as tuner preset 1 to 56 |
| `TFHD` + 6 digits | Tune the HD Radio tuner, in the same way (North America models) |
| `TPHDMEM01` to `TPHDMEM56` | Save the tuned HD Radio station as tuner preset 1 to 56 (North America models) |

`NSC` replaces the favorite. After `NSC`, `TPANMEM` and `TPHDMEM` the driver reads the names again. The 6 digits of
`TFAN` and `TFHD` are hundredths of MHz for FM and hundredths of kHz for AM. Receivers with lettered tuner presets use
`TPANMEMA1` to `TPANMEMG8` (`TPHDMEMA1` to `TPHDMEMG8` for HD Radio).

### HTTP connection mode

In the connection mode _Use HTTP connection_ the driver reads the receiver every 10 seconds and after each
command.

In both connection modes, when no port is stored, the first read of the web interface tries port 11080 (HTTP)
and port 10443 (HTTPS, for example on the AVR-X2700H) at the same time. The driver stores the port that answers
and uses it on the next connects. If a connect cannot connect to the web interface on the stored port (a
timeout does not count), the driver connects again and looks for the port.
The driver accepts any HTTPS certificate, because receivers use self-signed ones.

Web interface pages that the receiver does not have are stored and not read again: a page that answers 404,
and a page that answers HTTP 500 to both tries on two connects while the driver runs. A busy receiver can
answer 500 once.

A receiver without the web interface refuses the connection on both ports. After two connects like that with
no answer of the web interface between them, the driver stores that the web interface is missing and reads
no page of it. New receiver values, for example after a firmware update, remove this, and so does a new
setup. A connect that has to look the receiver up again removes it too: the web interface is then asked again.

- All receivers have the media player and the remote. The selects, sensors, switches and numbers come only if
  the library reports that the driver reads their value over HTTP.
- Until the receiver is read for the first time, there are 6 selects (sound mode, input source, reference
  level, dynamic volume, dimmer, eco mode) and 7 sensors (volume in dB, absolute volume, sound mode, input
  source, mute, dimmer, eco mode).
- Receivers with the newer HTTP interface can also have the MultEQ select, the tone control and Dynamic EQ
  switches, the bass and treble numbers, the monitor output select and sensor, and the sensors for the audio
  signal, sampling rate, HDMI video in and out, and the input and output channels.
- Receivers with the older HTTP interface have no dimmer, reference level and dynamic volume. Receivers that
  list their values but not the Audyssey values have no reference level and dynamic volume.
- The sensors of the signal web pages come too, for example HDR and color space, if the receiver has the pages.
- The signal info is read at the time of the signal check option, rounded up to a step of 10 seconds. With 0,
  only `AppCommand0300` is read every 10 seconds, on receivers that use it (Audyssey, HDMI output, audio
  signal, sampling rate, HDMI signal and channels); the sensors of the signal web pages are not shown. Older
  receivers do not show the option: they use 5, or the stored value.
- The sound mode select offers the sound mode groups that can be selected, for example `MOVIE`.
- While the receiver is busy, mostly in the first seconds after a connect, a changed dimmer or eco mode can take
  up to 10 seconds to show.

### Values in config.json

The driver adds what it finds on the receiver to `config.json`. The Python integration ignores these values, and
a file without them loads.

- The serial number and the MAC address.
- The receiver type, the HTTP read method and `CommApiVers` (the protocol generation).
- Whether the receiver has a tuner.
- The form and the names of the tuner presets, and the names of the network favorites.
- `reported_subwoofers`: the highest subwoofer, 1 to 4, for which the receiver reported a level. The level
  numbers of subwoofer 2 to 4 follow it. It only grows: after a subwoofer is removed, its level number stays
  until the receiver is removed from the driver and added again.
- `answered_queries`: the queries of the center level (`PSCLV ?`), dialog control (`PSDIC ?`), LFE level
  (`PSLFE ?`) and bass sync (`PSBSC ?`) that the receiver has answered, for example `["PSLFE ?"]`. The number of
  each value follows it. The driver asks the four queries once after the start of each connection, so they do
  not make the start slower. The list only grows: a query stays until the receiver is removed from the driver
  and added again.
- `info`: what the last full connect found, with the web interface port.
- `missing`: the HTTP sources and web interface pages that the receiver does not have.
- `probe`: the result of the last probe.
  - `firmware`: the firmware at the probe.
  - `absent`: the values that the receiver does not have. Values that a probe never marks, for example the
    digital codec (`DC?`), are dropped when the file loads.
  - `unknown`: the values that the receiver did not answer and that may still be there.
  - `complete`: whether the probe finished in time.
  - `number`: a count that is higher for a newer result.

With telnet, the driver also changes `absent` between probes for three signal values: HDR, the FRL rate and the
extended colorimetry.

- A value that the receiver does not answer three times in a row, with the main zone on, is added to `absent`.
  The HDR and FRL sensors are not shown for it.
- A line of the value from the receiver removes it again, also from `unknown`.
- Each change adds one to `number`.
- Without a stored probe, nothing is stored: the driver finds the value again after each connect.

Other rules:

- The device id in the entity ids is the MAC address of the receiver. Receivers from about 2011 and older do not
  give it: they use the serial number. Receivers that are set up with the Python integration keep the serial
  number (`id_kind` in `config.json`).
- A receiver with the `id` of a receiver before it in the file is left out, with a line in the log. The next
  save does not write it again.
- A receiver with an empty `id` is kept, and the driver skips it with a line in the log. A setup of the
  receiver cannot configure it: add the receiver again with the search, and the setup stores it with a new id.
  A backup that holds a receiver without an id cannot be restored: make a new backup after the setup.
- A receiver must have an `id` that is a text of at most 100 characters without control characters. A file with
  a receiver without it is moved to `config.json.bad-<time>` with an error in the log, and the driver starts
  without receivers.
- Another value that cannot be used takes its default or is dropped, with one line in the log that names the
  fields. A `null` value other than `name` and `address` takes its default without a line in the log, as in the
  Python integration.
  - A `name` that is missing or not a text is the `id`.
  - An `address` that is missing, not a text, too long, or has white space or control characters is empty. The
    driver then looks the receiver up by its host name, MAC address or serial number, and saves the address that
    it finds.
  - A `host` or `mac` that cannot be used is dropped.
  - A value that cannot be read in `is_dirac_supported`, `signal_poll_secs`, `missing`, `info`, `probe` or one
    of the tuner, favorite, receiver type, read method and `CommApiVers` values reads as not set. A `probe`
    that reads as not set counts as no probe.
  - An `id_kind` that cannot be read reads as the serial number.
  - A `volume_step` that is not a number reads as 0.5 dB.
- Fields that the driver does not know, for example from a newer version, are kept and written back. The
  values that only the Python integration uses and old values of the driver are not kept.

### Connections

- The driver connects only to receivers that are in use: a Remote that is awake subscribed at least one of
  their entities. A receiver that no awake Remote uses is disconnected. `ucr-integration` tells the driver
  which receivers are in use.
- A command to a receiver that is not in use connects it. This connection, with its reconnects, stays until a
  Remote uses the receiver and then stops using it.
- The driver connects with the address and the values (`info`) of the last full connect. This sends no request:
  the start checks them. If the values changed, the driver saves them; if the type, the port or the read method
  changed, it connects again.
- If the start fails, or another receiver answers, the driver looks the receiver up: the last address first,
  then the IP addresses of the host name (from the setup, or an old address), then it searches the network for
  its MAC address or serial number. It saves the new address.

### Address and host name

The setup accepts an IP address or a host name, without a port and not a URL. It shows the page again for
other text. A link-local IPv6 address (`fe80::/10`) needs a zone, for example `fe80::1%eth0`: the setup
refuses it without one. For a host name:

- The driver saves the name (`host` in `config.json`) and its IP address (`address`). It connects to the IP
  address, so a normal connect does not look up the name. It uses the first IP address where the receiver
  answers.
- The setup waits at most 3 seconds for the name, and at most 10 seconds for the name and all its IP addresses
  together.
- When you add a receiver and the setup cannot look up the name, it connects with the name; if that fails,
  nothing is saved. When you add a receiver and no address answers in this time, nothing is saved.
- When you change the address of a configured receiver and the receiver answers at none in this time, the setup
  saves the first IP address where no other receiver answers. It saves the name as the address if other
  receivers answer at all IP addresses or if it cannot look up the name.
- If `address` in `config.json` is a host name and `host` is not set, the driver moves the name to `host` when
  it saves a new address.

When you change the address of a configured receiver to an IP address, the setup asks that address once and
waits at most 2 seconds. If another receiver answers, it shows the page again and saves nothing. Without an
answer it saves the address: the receiver can be off.

### Wake-up and lost connections

- After the Remote wakes up, the network of the Remote can be down for a short time. The driver tries again
  for up to 3 seconds. If the Remote wakes while a connect runs and that connect fails, the driver tries again
  at once.
- After a failed connect, the next try starts 0.5 seconds after the start of the failed one, or 0.05 seconds after
  its end if it took longer. Each further wait is twice as long, at most 5 seconds. Each wait is up to a fifth
  shorter at random.
- When the driver connects again for a setup change, new receiver values or a web interface port that does not
  answer, the entities keep their state during this connect. They become unavailable only if it fails. When
  another receiver answers at the address, the entities become unavailable at once.
- A connection to the receiver that does not open in 0.25 seconds is tried again. A connection to the web
  interface has 1 second, and 3 seconds on Windows.
- A start or lookup of the receiver that takes more than 3 times as long as the fastest of the last 5 starts
  (at least 0.2 seconds) is started again, at most 4 times in one connect. There is no such limit for the first
  connect, or if the fastest start took more than about 0.7 seconds.
- If telnet or HEOS cannot connect after wake-up, they are tried again every 0.05 seconds for 3 seconds, then
  less often (HEOS only if the receiver has it).
- When the telnet connection gets no data for 10 seconds, the driver asks the receiver for its power state. When
  it gets no data for 20 seconds, the telnet connection counts as lost and is opened again.
- A receiver that drops each telnet connection soon after it opens gets new tries at a slower pace. After a network
  restart of the receiver, telnet can take longer to come back.
- When a Remote wakes while the driver stayed connected in telnet mode, for example for a second Remote, and
  the driver counts the telnet link as lost or could not open it, the driver tries telnet again soon, without
  the long wait.

### Commands while the driver connects

- A command is sent at most 9 seconds after it came. If it cannot be sent before then, nothing is sent and the
  log has a line. A send that still runs then ends later.
- A command to a receiver that is not connected starts a connect. A command that comes while the first try of
  a connect runs waits until it ends, within these 9 seconds. It is not sent if the Remote goes to standby or
  the setup connects again during the wait.
- While the driver tries again after a failed connect, a command fails at once. When the Remote wakes during
  such a try, commands wait for it.
- Commands that do not need the state of the receiver are sent when the receiver is known, before the start
  ends: power on and off, volume, mute on and off, cursor keys and enter, back, context menu, info, raw text,
  and next, previous and stop on receivers that cannot have HEOS. Toggles need the state.
- In the first seconds after a connect (about 8 seconds on an AVC-A10H), the driver reads the start values and
  the receiver sends many events. The receiver then takes longer to do a command: up to about 1.5 seconds in a
  test, and about 0.1 seconds after that. The driver sends the command at once and no command is lost.
- Channel up and down read the source: on the HD Radio source they go to the HD Radio presets.
- Commands keep their order: a command after one that waits also waits.
- A command whose connection cannot be opened is tried again for up to 3 seconds. A command sent before the
  start ends stops when the Remote goes to standby or wakes up again.
- A command that was surely not sent is sent once more: there was no receiver after the wait, or the telnet
  connection was not open. It waits for a connect that runs, and the next try goes over HTTP if telnet is still
  down.
  - It is not sent again after standby, a disconnect or a setup change that connects again.
  - When less than 1 second is left of the 9 seconds, or the connect still runs after the wait, it is not
    sent, and the log has a line.
  - Remote commands with more than one step are not sent again.
- HEOS commands:
  - A command that goes to HEOS is not sent again: HEOS may have received it.
  - A command, or a step of a remote command, that HEOS refused because it is busy is sent once more after
    0.25 seconds. A later HEOS command waits until it is done, so HEOS commands keep their order.
  - A HEOS command ends after 5 seconds at the latest, with these waits.

### Log format

The log goes to the standard output. Log line layout: `<UTC time> <level> <spans>: <target>: <message> <fields>`,
for example `2026-11-26T22:04:31.442817Z DEBUG avr{id=1 host=192.168.1.20}: denon_marantz::telnet: telnet
connected host=192.168.1.20` (one line). A line without spans has no `<spans>: ` part. In a terminal, the lines
have colors. The spans name the receiver connection of the library, for example `avr{id=1 host=192.168.1.20}` or
`heos{id=1 host=192.168.1.20}`. These spans are on at every level. A `RUST_LOG` that has levels only for some
targets, for example `denon_marantz::telnet=debug`, keeps the other targets at the default level, so these spans
stay.

### systemd journal

On Linux, the output can go to the systemd journal. systemd then sets `JOURNAL_STREAM` for the driver. When
`JOURNAL_STREAM` is set and not empty, each log line starts with a priority prefix such as `<4>`:

- The journal gets the level of each entry, and `journalctl -p warning` shows only warnings and errors.
- The log export of the Remote leaves out the debug priority. So info lines get the notice priority, and debug and
  trace lines get the info priority. `journalctl -p info` shows debug lines too.
- The text of the line has no time and no level name: the journal has the time of each entry, and the priority is
  the level. Layout: `<N><spans>: <target>: <message> <fields>`, for example
  `<6>avr{id=1 host=192.168.1.20}: denon_marantz::telnet: telnet connected host=192.168.1.20` (one line).
- Each line break or NUL character in a message, its fields or its spans becomes a space, so that a message stays
  one entry.
- The output of a panic gets the default priority of the journal.

## Build

Needs Rust 1.100 or later. `rust-toolchain.toml` pins the version for builds and checks. Install it with
`rustup toolchain install`.

```shell
cargo build --release
```

The release build for the Remote is a static binary for `aarch64-unknown-linux-musl`. It is built on an arm64
Linux host with `RUSTFLAGS="-C target-cpu=cortex-a55"`, the CPU of the Remote Two and Remote 3. The C compiler is
`musl-gcc` (`CC_aarch64_unknown_linux_musl=musl-gcc`). It needs no toolchain download. It is built with
`--no-default-features`, which leaves out the mDNS announcement of the driver: the Remote turns the announcement
off for a driver that it runs. The search for receivers with mDNS is not part of that feature and stays. See
`.github/workflows/build.yml`.

### Release

- A version tag, for example `v1.2.0`, creates a GitHub release with the archive for the Remote and binaries for
  Linux and Windows, for amd64 and arm64.
- A tag with `-`, for example `v1.2.0-beta.1`, creates a pre-release.
- The release notes are the section of the tag in `CHANGELOG.md`. The build fails when the section is missing or has
  no text. Both workflows check it with `tools/release.sh --check-notes <tag>`.
- The tag commit must be on `main`: push `main` before the tag.
- The GitHub release is made, and the Docker image gets its tags, only when CI passed for the tag commit. The
  release job and the job that tags the image wait for the CI run of the push to `main` with that commit as
  its last commit, at most 20 minutes. They fail when there is no such run, when the run did not pass, or when the run is not done
  in that time. Run the failed CI run again, then the failed jobs; a code fix needs a new tag. The
  failed job needs the files of the first run, which are kept one day (Docker workflow) or three days (Build
  & Release); after that, run the whole workflow again.
- A tag that is not a version like `v1.2.0` or `v1.2.0-pre01`, or that is too long (see below), stops the
  build, the GitHub release and the Docker images. Both workflows check it with
  `tools/release.sh --check-tag <tag>`. Delete such a tag: while it exists, builds of later commits on `main` can
  fail.
- `tools/release.sh [--dry-run] <version>` does these steps: it moves `[Unreleased]` in `CHANGELOG.md` to a
  section for the version, opens the editor, commits, adds the tag, and after a yes pushes `main` and the tag.
  `--dry-run` shows the change to `CHANGELOG.md` and changes no file. It stops when the version is longer than
  15 characters (pre-release) or 14 characters (stable), so that dev builds after the tag fit in 20 characters.
- Push the tag with git and let the workflow create the release. Do not publish the release in the GitHub
  release page: with immutable releases a published release takes no new files, so the workflow cannot add them.
- The release is a draft until all files are uploaded, then it is published. This works with immutable
  releases. If the job fails before the release is published, run it again: it uses the same draft.

### Version string

Version and release date:

- The Remote accepts a version of at most 20 characters, and all builds use this rule. `build.rs` counts bytes:
  a version tag is ASCII, so each character is one byte. A commit after a tag gets `<tag>g<hash>` after a
  pre-release tag (for example `0.0.9-pre01g84959f4`), or `<tag>-g<hash>` after a stable tag (for example
  `0.0.9-g84959f4`). The hash is cut to fit. The build fails when fewer than 4 hash characters fit. A tagged
  commit gets the tag. When `git describe` finds no version tag, the version is the commit hash; `build.rs` cuts
  it to fit.
- The version is `UC_VERSION` when it is set, without a leading `v`. The release workflow sets it for the Remote
  build on each run with the rule above, and for the native builds on tag runs. The Docker workflow sets it to
  the image version.
- Without `UC_VERSION`, `build.rs` makes the version from `git describe` with the same rule. A build gets `+d`
  at the end when the build inputs (`src`, `resources`, `locales`, `.cargo`, the Cargo files,
  `rust-toolchain.toml` and the build scripts) have changes that are not committed, or files that git does not
  track. Files that git ignores do not count. After a tag, the mark takes the room of hash characters and is
  left out when fewer than 4 hash characters would be left. On a tagged commit, it is left out when the version
  would be longer than 20 bytes.
- A build without git data, for example in Docker, has the version `<Cargo.toml version>-non-git`.
- A version that is longer than 20 bytes stops the build.
- The release date comes from `UC_RELEASE_DATE` (`YYYY-MM-DD`). The release and Docker workflows set it to the
  build date. Without it, the date in `resources/driver.json` is used.

### Development

How the driver works: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

Non-trivial work is planned as an [OpenSpec](https://openspec.dev) change before it is implemented, and architecture
decisions are recorded as ADRs. See [docs/workflow.md](docs/workflow.md) and [docs/adr](docs/adr/README.md).

Comments wrap at 100 columns. Stable rustfmt cannot do this, so `tools/fmt-comments.sh` formats the code and
wraps the comments with nightly rustfmt of a fixed date. CI checks it. The pre-commit hook in `.githooks` checks
it before each commit, once it is turned on with `git config core.hooksPath .githooks`.

Install once:

```shell
rustup toolchain install
rustup component add rustfmt clippy llvm-tools-preview
rustup toolchain install "$(tools/fmt-comments.sh --toolchain)" --profile minimal --component rustfmt
cargo install cargo-llvm-cov cargo-audit cargo-deny
cargo install --locked --features cli "cargo-about@$(tools/third-party-licenses.sh --version)"
git config core.hooksPath .githooks # optional: turns the pre-commit hook on
```

Checks:

```shell
test "$(sed -nE 's/^FROM rust:([0-9.]+)-.*/\1/p' Dockerfile)" = "$(sed -nE 's/^channel = "(.*)"/\1/p' rust-toolchain.toml)"
tools/spdx-check.sh
tools/release.sh --check-notes "v$(awk -F'[][]' '/^## \[[0-9]/ { print $2; exit }' CHANGELOG.md)" # newest release
tools/third-party-licenses.sh --check
cargo fmt --all --check
tools/fmt-comments.sh --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --no-default-features -- -D warnings
cargo clippy --locked --all-targets --features sensitive-logs -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --document-private-items
cargo test --locked --no-fail-fast
cargo fmt --all --check --manifest-path tools/remote-sim/Cargo.toml
cargo clippy --locked --all-targets --manifest-path tools/remote-sim/Cargo.toml -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --document-private-items --manifest-path tools/remote-sim/Cargo.toml
cargo test --locked --manifest-path tools/remote-sim/Cargo.toml --no-fail-fast
cargo llvm-cov --locked --all-features --summary-only --ignore-filename-regex '(test_support|tests)\.rs' --fail-under-lines 89
cargo deny --locked check
cargo deny --locked --manifest-path tools/remote-sim/Cargo.toml check
cargo audit
cargo audit --file tools/remote-sim/Cargo.lock
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --changes --strict --no-interactive
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 validate --specs --strict --no-interactive
OPENSPEC_TELEMETRY=0 npx --yes --ignore-scripts @fission-ai/openspec@2.4.1 schema validate spec-driven-with-adr
python3 tools/openspec-version.py
```

These are the checks of CI. CI sets `RUSTFLAGS=-D warnings` for its jobs, in place of `-- -D warnings`. CI also
runs the tests on the computer targets of the release, and `cargo check --locked --all-targets`
with the minimum Rust version (`rust-version` in `Cargo.toml`). The `test` line checks that the Rust version of
the `Dockerfile` is the one in `rust-toolchain.toml`. `cargo audit` and `cargo deny` run when a `Cargo.toml`, a
`Cargo.lock` or `deny.toml` changes, and daily.

With the `sensitive-logs` feature, the trace logs show the full telnet and HEOS lines, not only the
command, and the HEOS debug logs show the text of JSON errors. Set
`RUST_LOG=info,denon_marantz=trace,denon_marantz_heos=trace` to see them. These lines can hold titles and
account names: use the feature only for tests, never in a release.

The rules for writing tests are in [CONTRIBUTING.md](CONTRIBUTING.md#writing-tests): the entity definitions,
the allocation tests, the waits in tests and the process test.

### Device tests

`tools/remote-sim` is a program that acts as the Remote and runs all tests that need no real Remote, with a
real receiver. See [tools/remote-sim/README.md](tools/remote-sim/README.md).

`tools/manual_test.sh` runs the tests that need a real Remote, one step at a time: the Remote finds the driver
with mDNS, the setup pages, the entities on the Remote, the pages of the remote entity and a held button, the
sleep and wake of the Remote, press-and-hold (optional, not with the driver on the Remote), a changed feature
without adding the entity again, and, with the driver installed on the Remote, a log export from the Remote. The
driver runs on the computer, in an IDE, or installed on the Remote (the script downloads the Remote package of
HEAD with `gh`). It saves the results to `test-results/manual-test-results-<time>.md`. Run `tools/remote-sim`
first: it tests everything else.

## Links

- [CONTRIBUTING.md](CONTRIBUTING.md): how to help.
- [SECURITY.md](SECURITY.md): how to report a security problem.
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md): rules for the community.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): parts, states and data flow.
- [docs/workflow.md](docs/workflow.md): how changes are planned and decisions are recorded.
- [tools/remote-sim/README.md](tools/remote-sim/README.md): device tests without a Remote.

## Credits

Parts of the code come from the
[Home Assistant integration](https://github.com/unfoldedcircle/integration-home-assistant) by Unfolded Circle,
which also uses the MPL-2.0 license.

This project is not made or supported by Denon, Marantz or Unfolded Circle. Denon, Marantz and other names
are trademarks of their owners.

## License

[MPL-2.0](LICENSE).

The licenses of the third-party software in the driver are in
[THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md). The release archives contain this file, and
the Docker image has it in `/licenses/`.
