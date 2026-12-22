## MODIFIED Requirements

### Requirement: A setup replaces the receivers only when it ends with one
A first setup and a reset SHALL replace the configured receivers only when the setup ends with a
receiver. A restore SHALL replace all configured receivers; a restored empty list SHALL remove
all. A receiver of the backup that is configured SHALL keep the values that the driver learned
from the receiver, as the configuration-store requirement "A stored configuration that lacks a
learned value keeps it" says. A setup that is canceled SHALL keep the configured receivers.

#### Scenario: A canceled first setup
- **WHEN** a first setup is canceled before a receiver is added
- **THEN** the configured receivers stay

#### Scenario: An empty restore
- **WHEN** a user restores a backup with an empty list
- **THEN** all receivers are removed

#### Scenario: A restore of an older backup of a configured receiver
- **WHEN** a user restores a backup in which a configured receiver has a lower reported quick select count
- **THEN** the receiver has the other values of the backup and keeps its reported quick select count
