# sensor-entities Specification

## Purpose

Defines the sensor entities of a receiver: which sensors exist, their names, values and units,
and what they show while a value is not known or the receiver is off.

## Requirements

### Requirement: The sensors of a receiver
The driver SHALL offer the sensors volume in dB, absolute volume, sound mode, input source, mute,
dimmer, eco mode, sleep timer, audio delay, video out port, picture mode, all zone stereo,
digital codec, dialog level adjust and dialog level, and the signal, video, tuner, Dirac,
Bluetooth, sound mode category and older-receiver sensors, each when the receiver has the value
and the driver reads it. With telnet the driver reads every value; in the HTTP connection mode it
reads only some of them.

#### Scenario: The sensors of the Python integration on telnet
- **WHEN** a receiver on telnet has not been read yet and its tuner option is not off
- **THEN** it has all 29 sensors of the Python integration

#### Scenario: The sensors in HTTP mode before the first read
- **WHEN** a receiver in HTTP mode has not been read yet
- **THEN** it has 7 sensors: volume in dB, absolute volume, sound mode, input source, mute, dimmer and eco mode

### Requirement: Names, values and units follow the Python integration
The sensors SHALL use the names, values and units of the Python integration, for example
`Volume dB` with the unit `dB` and `Mute Status` as a binary sensor with `on` or `off`. The
driver's own sensors SHALL use the same form.

#### Scenario: The volume in dB
- **WHEN** the receiver reports -30.5 dB
- **THEN** the volume dB sensor has the number -30.5 and the unit `dB`

### Requirement: Numbers go out as numbers
A sensor value that is a number, such as the volume, the audio delay, a level or the sleep timer
minutes, SHALL be sent as a JSON number and not as text.

#### Scenario: Audio delay
- **WHEN** the receiver reports an audio delay of 40 ms
- **THEN** the audio delay sensor has the number 40 and the unit `ms`

### Requirement: An unknown value shows two dashes
A sensor whose value the receiver has not reported, or does not have, SHALL show `--`, except
that mute SHALL show `off` and the sleep timer `Off`.

#### Scenario: A value the receiver does not report
- **WHEN** a receiver has the Audyssey DSX sensor and has not reported a value for it
- **THEN** the sensor shows `--`

### Requirement: Values while the receiver is off
While the receiver is off or in standby, a sensor SHALL show `--` and send no unit, so the Remote
keeps the last unit it got. Mute SHALL show `off`, the input source and the video output port SHALL
keep their value, and the sleep timer SHALL show `--` with an empty unit.

#### Scenario: The volume while off
- **WHEN** the receiver goes to standby
- **THEN** the volume dB sensor shows `--` and the driver sends no unit for it

### Requirement: The sensor state follows the connection
A sensor SHALL have the state `ON` while the receiver is connected, and `UNAVAILABLE` while it is
not connected. While the driver keeps the last state of the receiver through a disconnect that was
asked for, or through a connect that starts again at once, the state SHALL stay `ON`.

#### Scenario: A failed connect
- **WHEN** the connect to the receiver fails
- **THEN** the sensors have the state `UNAVAILABLE`

### Requirement: The color space shows BT.2020
The color space sensors SHALL show the color format with `BT.2020` when the signal uses it, for
example `4:2:2/BT.2020`.

#### Scenario: A BT.2020 signal
- **WHEN** the receiver reports a 4:2:2 signal with BT.2020 colors at the input
- **THEN** the color space input sensor shows `4:2:2/BT.2020`

### Requirement: The Audio Output sensor shows the list name of the sound mode
The Audio Output sensor SHALL show the audio information of the receiver when it has one. Without
it, the sensor SHALL show the name of the receiver's sound mode list whose words are the same as
the words of the `MS` text, ignoring ASCII case and extra white space, else the name of a known
mode as the requirement "The Audio Output sensor shows the name of a known mode" says, else the
`MS` text. A list that the receiver reports after the
`MS` text SHALL change the shown text too.

#### Scenario: A mode in the list
- **WHEN** the receiver reports `MSPURE DIRECT`, its list has `Pure Direct` and it has sent no audio information
- **THEN** the sensor shows `Pure Direct`

#### Scenario: A mode with other words in the list
- **WHEN** the receiver reports `MSMCH STEREO` and its list has `Multi Ch Stereo`
- **THEN** the sensor shows `Multi Ch Stereo`

#### Scenario: A mode that is not known
- **WHEN** the receiver reports `MSDOLBY AUDIO-DSUR`, its list has no name with these words and it has sent no audio information
- **THEN** the sensor shows `DOLBY AUDIO-DSUR`

#### Scenario: The list comes after the mode
- **WHEN** the receiver reports `MSDOLBY SURROUND` and then a list with `Dolby Surround`
- **THEN** the sensor shows `DOLBY SURROUND`, then `Dolby Surround`

#### Scenario: The audio information
- **WHEN** the receiver reports `MSPURE DIRECT` and the audio information `Dolby Surround`
- **THEN** the sensor shows `Dolby Surround`

### Requirement: The Audio Output sensor shows the name of a known mode
For a known mode, such as `STEREO` or `MCH STEREO`, whose list has no name with the same words,
the Audio Output sensor SHALL show the name of that mode in the spelling of the list when the list
has it, and the known name when the list has no name for that mode, also before the list is known.
When the list has that mode under other known words, the sensor SHALL show the `MS` text.

#### Scenario: A known mode before the list
- **WHEN** the receiver reports `MSSTEREO` after a connect and has not sent its list yet
- **THEN** the sensor shows `Stereo`

#### Scenario: A known mode under other words in the list
- **WHEN** the receiver reports `MSMCH STEREO` and its list has `Multi Channel Stereo` for that mode
- **THEN** the sensor shows `MCH STEREO`
