# switch-entities Specification

## Purpose

Defines the switch entities of a receiver: settings that are on or off, and how the on, off and
toggle commands reach the receiver.

## Requirements

### Requirement: The switches of a receiver
The driver SHALL offer the switches tone control, Dynamic EQ, trigger 1, trigger 2, trigger 3 and
Bluetooth transmitter when the receiver has the value and the driver reads it. Each switch SHALL
have the device class `switch` and the features on and off and toggle.

#### Scenario: Before the first read in HTTP mode
- **WHEN** a receiver in HTTP mode has not been read yet
- **THEN** it has no switches

### Requirement: The switch state follows the receiver
A switch SHALL show `ON` or `OFF` as the receiver reports it, `UNKNOWN` while the receiver has not
reported it, and `UNAVAILABLE` while the receiver is not connected. While the driver keeps the
last state of the receiver through a disconnect that was asked for, or through a connect that
starts again at once, the switch SHALL keep showing the state of the receiver.

#### Scenario: Not reported yet
- **WHEN** the receiver is connected and has not reported the tone control
- **THEN** the tone control switch shows `UNKNOWN`

### Requirement: A toggle with an unknown state is not sent
While the receiver is not off or in standby, a `toggle` command for a switch whose state is not
known SHALL send nothing, be answered OK and write the reason to the log.

#### Scenario: Toggle before the state
- **WHEN** the state of trigger 1 is not known and the Remote sends `toggle`
- **THEN** nothing is sent to the receiver

### Requirement: A setting the receiver refuses is ignored
While the receiver is not off or in standby, a switch command that the receiver library knows the
receiver refuses in its current state SHALL send nothing, be answered OK and write the reason to
the log. Examples are tone control on and Dynamic EQ while a Dirac filter is active. A command
that the library does not check is sent.

#### Scenario: Tone control with a Dirac filter
- **WHEN** a Dirac filter is active and the Remote turns the tone control on
- **THEN** nothing is sent and the log has the reason

### Requirement: Switch commands while the receiver is off
While the main zone of the receiver is off or in standby, a switch command SHALL send nothing to
the receiver and be answered OK.

#### Scenario: Trigger in standby
- **WHEN** the receiver is in standby and the Remote turns trigger 1 on
- **THEN** nothing is sent and the answer is OK
