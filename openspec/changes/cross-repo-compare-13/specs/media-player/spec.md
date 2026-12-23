## ADDED Requirements

### Requirement: A hold without press-and-hold is not supported
A hold or a release that the integration library passes to the media player while press-and-hold
is off SHALL send nothing and be answered with 501, as the remote entity answers it. The
integration library turns a request with `press: true` into a tap for a media player without
press-and-hold, so a Remote does not reach this path today.

#### Scenario: A hold while press-and-hold is off
- **WHEN** press-and-hold is off and the integration library passes a hold of `volume_down` to the media player
- **THEN** the answer has code 501 and nothing is sent to the receiver
