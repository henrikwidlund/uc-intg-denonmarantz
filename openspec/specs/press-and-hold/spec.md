# press-and-hold Specification

## Purpose

Lets a held button of the remote entity or the media player repeat its command on the receiver
until the release, when the press-and-hold switch is on, at a pace that the receiver can follow.

## Requirements

### Requirement: Press-and-hold is off by default
The remote entity and the media player SHALL have the `press_and_hold` feature only when the
environment variable `UC_PRESS_AND_HOLD` is `1` or `true` at the start of the driver. Without it,
each request of a held button SHALL be sent once, as a tap.

#### Scenario: The switch is not set
- **WHEN** the driver starts without `UC_PRESS_AND_HOLD`
- **THEN** the remote entity and the media player have no `press_and_hold` feature

#### Scenario: The switch is on
- **WHEN** the driver starts with `UC_PRESS_AND_HOLD=1`
- **THEN** the remote entity and the media player have the `press_and_hold` feature

### Requirement: Volume, cursor and level steps repeat while held
With press-and-hold on, a held button SHALL repeat its command until the hold ends when the
command is volume up or down, a cursor key, or a simple command whose receiver command ends with
` UP` or ` DOWN` and is not a toggle (108 commands). Every other command SHALL be sent once when
the hold starts, and its release SHALL send nothing.

#### Scenario: A held channel level
- **WHEN** the user holds a button with `FRONT_LEFT_UP`
- **THEN** the driver sends the command again and again until the release

#### Scenario: A held button that does not repeat
- **WHEN** the user holds a button with `mute_toggle`
- **THEN** the driver sends the mute toggle once

### Requirement: Repeats follow a fixed pace per receiver step
Each repeat SHALL start 100 ms after the start of the send before it, 200 ms for the cursor keys,
and only after the send before it has ended. The pace SHALL count per receiver step: with the
volume step at 1 dB, a volume command is two receiver steps, so its repeats start 200 ms apart.
The first repeat SHALL have no extra delay.

#### Scenario: Volume with the 1 dB step
- **WHEN** the volume step option is 1 dB and the user holds volume up
- **THEN** each volume command starts 200 ms after the start of the one before

### Requirement: A hold ends at the release and at other events
The repeat of a hold SHALL end at the release, at a `stop_send` that matches it, at any new
command for an entity of the receiver, after 500 ms without a request, at standby of the Remote,
when the entity is removed, at a lost connection and after a failed send. A `stop_send` for the
remote entity while no button is held SHALL end a remote run that still runs. A media player
`stop_send` that matches no media player hold SHALL do nothing. The release and each `stop_send`
SHALL be answered OK.

#### Scenario: A new command during a hold
- **WHEN** volume up repeats and the Remote sends another command
- **THEN** the repeat ends and the new command is sent

#### Scenario: A refused command during a hold
- **WHEN** volume up repeats and the Remote sends a command that the driver refuses
- **THEN** the repeat ends: the integration library ends the hold before it passes on the command

#### Scenario: stop_send without a hold
- **WHEN** a `send_cmd` with a repeat runs, no button is held and the Remote sends `stop_send` to the remote entity
- **THEN** the run ends and the answer is OK

#### Scenario: stop_send to the media player while a button of the remote entity is held
- **WHEN** volume up of the remote entity repeats and the Remote sends `stop_send` to the media player
- **THEN** the answer is OK and the repeat goes on

#### Scenario: A lost release
- **WHEN** volume up repeats and no request of the held button comes for 500 ms
- **THEN** the repeat ends

### Requirement: A hold during the start repeats on the receiver of that start
A held volume or cursor button that the driver gets while the connection to the receiver starts
SHALL repeat on the receiver of the running connect. The repeat SHALL go on when that start works,
and SHALL end when the driver stops using that receiver, for example when the start fails.

#### Scenario: The start fails during a hold
- **WHEN** volume up repeats during the start of the connection and the start fails
- **THEN** the repeat ends

### Requirement: A hold that is refused or fails does not repeat
A held button SHALL repeat only after its first send has worked. When too many commands wait for the
receiver, the start of a hold whose command goes to the receiver, not to HEOS, SHALL send nothing,
be answered OK and not end a remote run that runs. The release and the stop SHALL never be refused.

#### Scenario: A hold while many commands wait
- **WHEN** the driver refuses the start of a hold because too many commands wait for the receiver
- **THEN** nothing is sent for the hold, the answer is OK and its release is answered OK

### Requirement: A refused hold still ends the earlier hold
A repeat of an earlier hold SHALL end when the start of a new hold is refused, because the
integration library releases the earlier hold before it passes on the new one. The release of the
refused hold SHALL be answered OK and, like any release, SHALL end the runs that still run.

#### Scenario: A refused hold while another button repeats
- **WHEN** volume up repeats and the driver refuses the start of a hold of another button because
  too many commands wait for the receiver
- **THEN** the repeat of volume up ends and nothing is sent for the new hold

### Requirement: Values follow a hold with a short delay
While a held button repeats, the background reads of the receiver library SHALL wait for the
commands. With telnet the receiver reports each new value itself. In the HTTP connection mode the
library SHALL read the values that the commands changed at most 2 seconds after the first command
of the hold and again for the later commands, so the shown volume can be up to 2 seconds late.

#### Scenario: Volume in HTTP mode
- **WHEN** the receiver uses the HTTP connection mode and the user holds volume up for 5 seconds
- **THEN** the media player shows a new volume during the hold, and the last volume shortly after the release

### Requirement: A held media player command runs as on the remote entity
With press-and-hold on, a held command of the media player SHALL repeat or be sent once by the
rules of a held button of the remote entity, at the same pace, and SHALL end at the events of
"A hold ends at the release and at other events".
A held command that the driver refuses as a tap SHALL get the same answer as a hold and SHALL
send nothing; its release SHALL be answered OK. A hold of one entity SHALL end the hold of the
other entity of the same receiver.

#### Scenario: A held volume button of the media player
- **WHEN** the user holds a button with `volume_down` of the media player
- **THEN** the driver sends the command again and again until the release

#### Scenario: A held media player command that does not repeat
- **WHEN** the user holds a button with `play_pause` of the media player
- **THEN** the driver sends the command once

#### Scenario: A held media player command that is refused
- **WHEN** the user holds a button with `fast_forward` of the media player
- **THEN** nothing is sent, the answer is the one of its tap, and the release is answered OK

#### Scenario: A hold of the other entity
- **WHEN** volume up of the remote entity repeats and the user holds `cursor_down` of the media player
- **THEN** the repeat of volume up ends before the cursor command is sent

### Requirement: A standby that ended before the driver saw it ends the repeat of a hold
When the driver finds a standby of the last Remote that uses the receiver together with its end,
it SHALL end the repeat of a held button of the receiver, also while the connection to the
receiver starts. A hold whose first send has not ended when the driver finds the standby SHALL
be sent and SHALL repeat until its release. When its release came before its first send ended,
it SHALL be sent once and SHALL NOT repeat.

#### Scenario: A held volume button from before the standby
- **WHEN** volume up repeats, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends no further volume command for the hold

#### Scenario: A held button that waits
- **WHEN** press-and-hold is on, the hold of volume down waits for the command before it, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends volume down and repeats it until the release

#### Scenario: A held button that waits and is released
- **WHEN** press-and-hold is on, the hold of volume down waits for the command before it, its release comes, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends volume down once, and it does not repeat

### Requirement: A hold that waits is kept when a failed connect is tried again at once
When a connect fails and the driver starts the next one at once, because a Remote asked to
connect during it, a hold whose first send still waits (for the connect or for the command
before it) SHALL be sent on the next connection when that connect works, and SHALL then repeat
until its release. A repeat that runs on the receiver of the failed connect SHALL end. When the
next connect comes only after the reconnect wait, such a hold SHALL NOT repeat.

#### Scenario: A held volume button right after a wake-up, and the connect fails
- **WHEN** press-and-hold is on, a connect runs, the Remote wakes up and asks to connect, the hold of volume up waits for the command before it, the connect fails, and the next connect works
- **THEN** the driver sends volume up on the next connection and repeats it until the release

#### Scenario: A hold that repeats during the failed connect
- **WHEN** press-and-hold is on, volume up repeats on the receiver of a running connect, the Remote asked to connect during it, and the connect fails
- **THEN** the driver sends no further volume command for the hold

#### Scenario: The next connect comes only after the reconnect wait
- **WHEN** press-and-hold is on, the hold of volume up waits for the command before it, and a connect that no Remote asked for fails
- **THEN** the driver sends no repeat for the hold

### Requirement: A hold whose first send went to the receiver of a failed connect does not repeat
When a connect fails and the driver starts the next one at once, because a Remote asked to
connect during it, a hold whose first send went to the receiver of the failed connect SHALL NOT
repeat.

#### Scenario: The first send of a hold is on its way when the connect fails
- **WHEN** press-and-hold is on, the first send of a held volume up is on its way to the receiver of a running connect, the Remote asked to connect during it, and the connect fails
- **THEN** the driver sends no repeat for the hold

### Requirement: A hold that wakes the Remote repeats on a live connection
When the driver finds a standby of the last Remote that uses the receiver together with its end
and with a hold that came after that end, it SHALL send the held command and SHALL repeat it
until its release, also while the receiver is connected.

#### Scenario: A held volume button that wakes the Remote while the receiver is connected
- **WHEN** press-and-hold is on, the receiver is connected, and the driver finds `enter_standby`, `exit_standby` and the hold of volume up at once
- **THEN** the driver sends volume up and repeats it until the release
