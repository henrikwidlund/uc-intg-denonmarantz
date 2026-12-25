## MODIFIED Requirements

### Requirement: The guided test covers only what needs a real Remote
The guided test SHALL have steps only for behavior that needs a real Remote: the Remote finds the
driver with mDNS, the setup pages (also with a `.local` host name), the entities on the Remote, the
pages of the remote entity and a held button, the sleep and wake of the Remote, press-and-hold
(optional), and a check of the driver log (a log export from the Remote when the driver runs
there).

#### Scenario: The list of steps
- **WHEN** a maintainer runs `tools/manual_test.sh` with the driver started by the script
- **THEN** the steps are: build and start the driver, find it on the Remote, setup discovery and options, setup entities, pages and a held button, sleep and wake, press-and-hold, and a check of the log
