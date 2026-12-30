## MODIFIED Requirements

### Requirement: The guided test covers only what needs a real Remote
The guided test SHALL have steps only for behavior that needs a real Remote: the Remote finds the
driver with mDNS, the setup pages (also with a `.local` host name), the entities on the Remote, the
pages of the remote entity and a held button, the sleep and wake of the Remote, press-and-hold
(optional), a changed feature of an entity that is not added again, and a check of the driver log
(a log export from the Remote when the driver runs there).

#### Scenario: The list of steps
- **WHEN** a maintainer runs `tools/manual_test.sh` with the driver started by the script
- **THEN** the steps are: build and start the driver, find it on the Remote, setup discovery and options, setup entities, pages and a held button, sleep and wake, press-and-hold, a changed feature without adding the entity again, and a check of the log

#### Scenario: A changed feature without adding the entity again
- **WHEN** the step of the changed feature runs
- **THEN** the script sends nothing to the receiver, asks the maintainer to change the setup option `Receiver has an AM/FM tuner` and to set it back, and saves to the results file whether the media player screen showed the channel buttons at the start, after the change with the screen left open, after the screen was opened again, and after the option was set back
