# select-entities Specification

## Purpose

Defines the select entities of a receiver: which selects exist, which options each one offers,
and what a select command sends to the receiver.

## Requirements

### Requirement: The selects of a receiver
The driver SHALL offer these selects, each when the receiver has the value and the driver reads
it: sound mode, input source, reference level, dynamic volume, dimmer, eco mode, monitor output,
speaker preset, picture mode, digital codec, the Dirac filter, MultEQ, quick select, tuner band,
tuner preset, Bluetooth output and network favorite. With telnet the driver reads every value; in
the HTTP connection mode it reads only some of them.

#### Scenario: The selects of the Python integration on telnet
- **WHEN** a receiver on telnet has not been read yet and its Dirac option is on
- **THEN** it has all 11 selects of the Python integration, from sound mode to the Dirac filter

#### Scenario: The selects in HTTP mode before the first read
- **WHEN** a receiver in HTTP mode has not been read yet
- **THEN** it has the 6 selects sound mode, input source, reference level, dynamic volume, dimmer and eco mode

### Requirement: The select state follows the connection
A select SHALL have the state `ON` while the receiver is connected, and `UNAVAILABLE` while it is
not connected. While the driver keeps the last state of the receiver through a disconnect that was
asked for, or through a connect that starts again at once, the state SHALL stay `ON`.

#### Scenario: A failed connect
- **WHEN** the connect to the receiver fails
- **THEN** the selects have the state `UNAVAILABLE`

### Requirement: Selects while the receiver is off
While the receiver is off or in standby, every select except the input source SHALL offer the one
option `--` and show it as selected. The input source select SHALL keep its options and show `--`
as selected.

#### Scenario: Dimmer in standby
- **WHEN** the receiver goes to standby
- **THEN** the dimmer select offers only `--`

### Requirement: Sound mode options
With telnet, the sound mode select SHALL offer the sound modes that the receiver lists for the
current input. In the HTTP connection mode, and with telnet after the answers of the start are in
while the receiver gave no list, it SHALL offer the sound mode groups that have a select code, for
example `MOVIE`.

#### Scenario: HTTP mode
- **WHEN** a receiver uses the HTTP connection mode
- **THEN** the sound mode select offers the sound mode groups with a select code

### Requirement: Dirac filter options
The Dirac filter select SHALL leave out a filter slot that the receiver reports empty, unless it
is active. An option SHALL select the first slot that matches, in this order: the slot with
exactly that shown name, the slot with that name `Slot n` of the Python integration, the slot
whose shown name is equal when the case of ASCII letters does not count.

#### Scenario: An empty slot
- **WHEN** the receiver reports that slot 3 has no filter and slot 3 is not active
- **THEN** slot 3 is not an option

#### Scenario: Two names that differ only in the case of a letter
- **WHEN** slot 1 is named `cinema`, slot 2 is named `Cinema` and the Remote selects `Cinema`
- **THEN** the driver sets the filter of slot 2

#### Scenario: A name in another letter case
- **WHEN** slot 1 is named `cinema`, slot 2 is named `Cinema` and an activity selects `CINEMA`
- **THEN** the driver sets the filter of slot 1, the first slot whose name is equal without the case

### Requirement: Quick select options
The quick select SHALL offer only the slots that the receiver has, at most 6: 5 while the
receiver does not list a count, the listed count but at least 5 when it lists a count above 0,
and more when the receiver reports more slots. A receiver that lists 0 slots and reports none
SHALL have no quick select. A slot SHALL show the name that the user gave it, else
`Quick Select n` (`Smart Select n` on Marantz). Equal names SHALL get the slot name in
parentheses, so each slot can be selected.

#### Scenario: Two slots with the same name
- **WHEN** slots 1 and 2 are both named `Movie`
- **THEN** the options differ and each selects its own slot

### Requirement: Tuner preset and network favorite options
The tuner preset and network favorite selects SHALL show each entry as its number, a space and the
text that the driver saved from the receiver, for example `3 Jazz`: the name, or the frequency of
a tuner preset without a name. Once any entry has a text, an entry without a text SHALL not be
shown. While no entry has a text, the selects SHALL show `Preset n` and `Favorite n` for every
entry.

#### Scenario: No names yet
- **WHEN** the driver has not read the tuner preset names
- **THEN** the tuner preset select shows `Preset 1` to `Preset 56`

#### Scenario: A favorite without a name
- **WHEN** network favorite 1 is named `Jazz` and favorite 2 has no name
- **THEN** the network favorite select shows `1 Jazz` and does not show favorite 2

### Requirement: A tuner preset needs a known number form
Selecting a tuner preset SHALL send nothing while the form of the preset number (`A1` to `G8`, or
`01` to `56`) is not known: the receiver has not reported presets, no form is saved, and its
protocol version does not give the form.

#### Scenario: No known form
- **WHEN** the form is not known in this way and the Remote selects a tuner preset
- **THEN** nothing is sent to the receiver

### Requirement: Speaker preset options are text
The speaker preset select SHALL offer the options `1` and `2` as text.

#### Scenario: Select the second preset
- **WHEN** the Remote selects the option `2`
- **THEN** the driver sets speaker preset 2

### Requirement: An option that is not in the list sends nothing
While the receiver is not off or in standby, a select command with an option that the select does
not accept SHALL send nothing to the receiver, be answered OK and write the reason to the log.

#### Scenario: An old option
- **WHEN** an activity selects an option that is not in the current list
- **THEN** nothing is sent and the log has the reason

### Requirement: Select commands while the receiver is off
While the main zone of the receiver is off or in standby, a command of any select except the
input source SHALL send nothing to the receiver and be answered OK.

#### Scenario: Dimmer in standby
- **WHEN** the receiver is in standby and the Remote selects a dimmer option
- **THEN** nothing is sent and the answer is OK

### Requirement: A step past the end starts at the other end
`select_next` and `select_previous` without a `cycle` parameter SHALL go from the last option to
the first and from the first to the last. With `cycle` set to false, a step past the end SHALL
send nothing.

#### Scenario: Next after the last option
- **WHEN** the last option is selected and the Remote sends `select_next` without `cycle`
- **THEN** the first option is selected

### Requirement: Dirac filter options with equal names differ
A Dirac filter slot SHALL show the name that the filter was saved with, else `Slot n`. A name that
two options share SHALL get the slot label in parentheses, for example `Cinema (Slot 2)`. This
SHALL repeat while two names are equal, so all options differ and each slot can be selected.

#### Scenario: A name that is equal to another name with its slot label
- **WHEN** slot 1 is named `A (Slot 2)`, and slots 2 and 3 are both named `A`
- **THEN** the options are `A (Slot 2) (Slot 1)`, `A (Slot 2) (Slot 2)`, `A (Slot 3)` and `Off`
