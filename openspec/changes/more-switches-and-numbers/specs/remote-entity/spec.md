## MODIFIED Requirements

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
