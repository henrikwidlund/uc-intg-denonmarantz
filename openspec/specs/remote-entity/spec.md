# remote-entity Specification

## Purpose

Defines the remote entity of a receiver: its simple commands, UI pages and button mapping, and how
`send_cmd` and `send_cmd_sequence` run with repeat and delay.

## Requirements

### Requirement: The remote entity offers the simple commands of the receiver
The remote entity SHALL have the features `send_cmd`, `on_off` and `toggle`, and the simple
commands of the Python integration and the commands of older receivers that the receiver has: by
connection mode, brand, quick select slots and features.

#### Scenario: A Marantz receiver
- **WHEN** a receiver is a Marantz receiver
- **THEN** its remote entity has the Marantz commands and not the Denon-only commands

### Requirement: The remote entity offers fixed media player commands
The remote entity of every receiver SHALL also offer the media player commands `play_pause`,
`stop`, `next`, `previous`, `volume_up`, `volume_down`, `mute_toggle`, `mute`, `unmute`, the cursor
keys, `back`, `menu`, `context_menu`, `info`, `channel_up` and `channel_down`, so that buttons can
use them.

#### Scenario: Channel up as a button command
- **WHEN** the remote entity of any receiver is defined
- **THEN** its simple commands contain `channel_up` and `channel_down`

### Requirement: The remote state follows the main zone
While the receiver is connected, the remote entity SHALL show `ON` while the main zone is on,
`OFF` while it is off or in standby, and `UNKNOWN` while its power is not known. While the
receiver is not connected, the state SHALL be `UNAVAILABLE`, except while the driver keeps the
last state through a disconnect that was asked for or through a connect that starts again at
once.

#### Scenario: Power not known yet
- **WHEN** the receiver is connected and has not reported the power of the main zone
- **THEN** the remote entity shows `UNKNOWN`

### Requirement: UI page buttons follow the receiver
The remote entity SHALL have up to 15 UI pages for its brand and a button mapping. A page item
whose command is a simple command that the receiver does not have SHALL be left out, and a page
with no items left SHALL be left out. The button mapping SHALL be the same for every receiver.

#### Scenario: A receiver without Dirac
- **WHEN** the Dirac option of a receiver is off
- **THEN** its UI pages have no Dirac filter buttons

### Requirement: Repeat, sequence and delay have limits
`send_cmd` SHALL send its command `repeat` times, at most 20; a repeat of 4 SHALL count as 1,
because the Remote sends 4 for a held button. `send_cmd_sequence` SHALL take at most 100 commands
and answer 400 for more. The delay between commands SHALL be at most 5 seconds; a longer delay is
used as 5 seconds.

#### Scenario: Repeat of 4
- **WHEN** the Remote sends `send_cmd` with `volume_up` and `repeat: 4`
- **THEN** the driver sends one volume up

#### Scenario: A long sequence
- **WHEN** the Remote sends `send_cmd_sequence` with 101 commands
- **THEN** the answer has code 400 and nothing is sent

### Requirement: A repeated sequence sends the whole sequence again
A `send_cmd_sequence` with a repeat above 1 SHALL send the whole sequence again for each repeat.

#### Scenario: Two commands twice
- **WHEN** the Remote sends the sequence `A`, `B` with `repeat: 2`
- **THEN** the driver sends `A B A B`

### Requirement: A run ends at the next command, standby or a closed connection
A remote command with more than one step SHALL run in the background. A new command that the
driver takes for the receiver, standby of the Remote when no other Remote uses the receiver, or a
closed connection SHALL end it before its next step. A command that the driver refuses first SHALL not end it: an unknown name, a
passed deadline, no connection, or too many commands that wait for the receiver. Once the run
sends, the deadline of its command SHALL not end it.

#### Scenario: A new command during a repeat
- **WHEN** a `send_cmd` with `repeat: 20` runs and the Remote sends another command
- **THEN** the repeat sends no more steps and the new command is sent

### Requirement: A failed step ends a run
A step of a remote run that fails, or that the receiver library refuses, SHALL end the run: the
later steps and repeats SHALL not be sent, and the error SHALL be logged.

#### Scenario: A refused step in a sequence
- **WHEN** a sequence has a step that the receiver library refuses, followed by `volume_up`
- **THEN** the run ends at the refused step and `volume_up` is not sent

### Requirement: A release of a held button ends a run
With press-and-hold on, the release of a held button SHALL end a run of the receiver before its
next step. This SHALL hold also when the integration library releases the hold for a command
that the driver then refuses.

#### Scenario: A refused command while a button is held
- **WHEN** press-and-hold is on, a button is held, a run of the same receiver is active and the
  Remote sends a command that the driver refuses
- **THEN** the library releases the hold first, and the run sends no more steps

### Requirement: Without press-and-hold, stop_send is not supported
When press-and-hold is off, the remote entity SHALL not have the `press_and_hold` feature, a
`stop_send` command SHALL be answered with 501, and the request of a held button SHALL be sent
once, as a tap.

#### Scenario: stop_send without press-and-hold
- **WHEN** press-and-hold is off and the Remote sends `stop_send`
- **THEN** the answer has code 501

### Requirement: A command the receiver does not have is not sent
A command name in `send_cmd` that the receiver has no command for, for example `fast_forward`,
SHALL send nothing, be answered OK and write a line to the log. A sequence that contains such a
name SHALL send none of its commands. A sequence that also has a name that is answered with 400
or 501 SHALL get that error, in any order of the names.

#### Scenario: A sequence with an unknown command
- **WHEN** a sequence contains `volume_up` and `fast_forward`
- **THEN** no command of the sequence is sent and the answer is OK

#### Scenario: A sequence with an unknown command and a bad name
- **WHEN** a sequence contains `fast_forward` and then `remote.on`
- **THEN** no command of the sequence is sent and the answer has code 400

### Requirement: Wrong command ids and names are refused
A media player command id sent as the command id of the remote entity SHALL be answered with 501.
A name that starts with `remote.`, in `send_cmd` or in a sequence, SHALL be answered with 400.
Nothing SHALL be sent in both cases.

#### Scenario: A media player command id
- **WHEN** the Remote sends the command id `volume_up` to the remote entity
- **THEN** the answer has code 501 and nothing is sent

#### Scenario: An entity command of the remote entity
- **WHEN** a sequence contains `remote.on`
- **THEN** the answer has code 400 and nothing is sent

### Requirement: Commands with a receiver form send the reported form
`SUBWOOFER_ON`, `SUBWOOFER_OFF`, `SUBWOOFER_TOGGLE` and `MDAX_MEDIUM` SHALL send the form that the
receiver reports on telnet, and a default form until then. `SUBWOOFER_TOGGLE` SHALL send nothing
until the receiver has reported whether the subwoofer is on. A command that turns the subwoofers
off SHALL follow the command-execution requirement "Speaker settings are not changed while a
Dirac Live filter is active".

#### Scenario: Subwoofer toggle before the state
- **WHEN** the receiver has not reported the subwoofer state and the Remote sends `SUBWOOFER_TOGGLE`
- **THEN** nothing is sent to the receiver

#### Scenario: Subwoofer off with an active Dirac Live filter
- **WHEN** the receiver has reported `PSDIRAC 2` and the Remote sends `SUBWOOFER_OFF`
- **THEN** nothing is sent to the receiver and the answer is OK

### Requirement: Raw text reaches the receiver, and saved names are read again
Text in `send_cmd` that is not a command name SHALL be sent to the receiver as it is, as for the
media player. Text that changes a speaker setting follows the command-execution rule for speaker
settings. With telnet, after text that saves a tuner preset (`TPANMEM`, `TPHDMEM`) on a
receiver that may have a tuner, or a network favorite (`NSC`) on a receiver that may have network
favorites, the driver SHALL read the names of the presets or favorites again.

#### Scenario: Save a tuner preset
- **WHEN** the Remote sends `send_cmd` with `TPANMEM05` on a telnet connection to a receiver that may have a tuner
- **THEN** the driver sends `TPANMEM05` and then reads the tuner preset names again

#### Scenario: Text that changes a speaker setting
- **WHEN** the receiver has reported `PSDIRAC 2` and the Remote sends `send_cmd` with `PSSWR OFF` or `PSSWL 50`
- **THEN** nothing is sent to the receiver and the answer is OK

### Requirement: A sequence run has at most 200 presses
`send_cmd_sequence` SHALL be answered with 400, and send nothing, when the number of its commands
times the repeat count that is used is more than 200. The repeat count that is used is the one
after its limits: at most 20, and 1 for a repeat of 4.

#### Scenario: Too many presses
- **WHEN** the Remote sends `send_cmd_sequence` with 100 commands and `repeat: 3`
- **THEN** the answer has code 400 with the text `Sequence too long: 300 presses, the limit is 200` and nothing is sent

#### Scenario: A repeat above its limit
- **WHEN** the Remote sends `send_cmd_sequence` with 10 commands and `repeat: 50`
- **THEN** the repeat is used as 20, the run has 200 presses and it is sent

#### Scenario: A repeat of 4
- **WHEN** the Remote sends `send_cmd_sequence` with 100 commands and `repeat: 4`
- **THEN** the repeat is used as 1 and the 100 commands are sent once

### Requirement: A standby that ended before the driver saw it ends a run that sends
When the driver finds a standby of the last Remote that uses the receiver together with its end,
for example after the driver was suspended with the Remote, it SHALL end each remote run of the
receiver that has started to send, before its next step. A remote run that still waits for the
connection or for the command before it SHALL be kept and sent in full.

#### Scenario: A sequence that sends from before the standby
- **WHEN** a `send_cmd_sequence` with 10 steps has sent its first step, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends no further step of the sequence

#### Scenario: A sequence that wakes the Remote
- **WHEN** the driver finds `enter_standby`, `exit_standby` and a `send_cmd_sequence` with 3 steps at once while the connection to the receiver starts
- **THEN** the driver sends all 3 steps once the receiver is connected

#### Scenario: A sequence that waits for the command before it
- **WHEN** a `send_cmd_sequence` with 3 steps waits for the command before it, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends all 3 steps once the command before it has ended

### Requirement: A run that waits is kept when a failed connect is tried again at once
When a connect fails and the driver starts the next one at once, because a Remote asked to
connect during it, a remote command with more than one step that waits for the connect SHALL
wait for the next connect and SHALL be sent when that connect works before the 9 seconds of the
command end. When the next connect comes only after the reconnect wait, the run SHALL end and
SHALL send no step.

#### Scenario: A sequence right after a wake-up, and the connect fails
- **WHEN** a connect runs, the Remote wakes up, asks to connect and sends a `send_cmd_sequence`, the connect fails, and the next connect works
- **THEN** the driver sends all steps of the sequence after the next connect

#### Scenario: The next connect comes only after the reconnect wait
- **WHEN** a `send_cmd_sequence` waits for a connect that no Remote asked for during it, and the connect fails
- **THEN** the driver sends no step of the sequence, also after a later connect

### Requirement: A run that wakes the Remote is sent in full on a live connection
When the driver finds a standby of the last Remote that uses the receiver together with its end
and with a remote command with more than one step that came after that end, it SHALL send all
steps of that command, also while the receiver is connected. It SHALL still end each remote run
from before the standby that has started to send.

#### Scenario: A sequence that wakes the Remote while the receiver is connected
- **WHEN** the receiver is connected, and the driver finds `enter_standby`, `exit_standby` and a `send_cmd_sequence` with 3 steps at once
- **THEN** the driver sends all 3 steps

#### Scenario: A repeat that wakes the Remote while the receiver is connected
- **WHEN** the receiver is connected, and the driver finds `enter_standby`, `exit_standby` and a `send_cmd` with `repeat: 3` at once
- **THEN** the driver sends the command 3 times

#### Scenario: A run from before the standby and a sequence that wakes the Remote
- **WHEN** a `send_cmd` with `repeat: 20` has sent its first step, and the driver then finds `enter_standby`, `exit_standby` and a `send_cmd_sequence` with 3 steps at once
- **THEN** the driver sends no further step of the repeat, and it sends all 3 steps of the sequence

### Requirement: A command name that needs a parameter is answered OK when the receiver has no command for it
The command names `join`, `set_group`, `group_volume`, `seek` and `play_media` SHALL send
nothing, be answered OK and write a line to the log: in `send_cmd`, in a sequence and as the
command of a held button. A sequence that contains one of them SHALL send none of its commands.
The command names `volume`, `repeat`, `shuffle`, `select_source` and `select_sound_mode` SHALL
be answered with 400, because a command name has no parameter.

#### Scenario: seek as a command name
- **WHEN** the Remote sends `send_cmd` with the command `seek`
- **THEN** the answer is OK, nothing is sent and the log has the reason

#### Scenario: A sequence with play_media
- **WHEN** a sequence contains `back` and `play_media`
- **THEN** no command of the sequence is sent and the answer is OK

#### Scenario: volume as a command name
- **WHEN** the Remote sends `send_cmd` with the command `volume`
- **THEN** the answer has code 400 and nothing is sent
