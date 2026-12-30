# manual-remote-test Specification

## Purpose

Defines `tools/manual_test.sh`, the guided test of the steps that need a real Remote, which runs
after the checks of the Remote simulator.

## Requirements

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

### Requirement: The driver can run in three places
The guided test SHALL ask first where the driver runs: started by the script, in an IDE, or
installed on the Remote. With the driver on the Remote, the script SHALL download the Remote
package of the successful Build & Release run of `HEAD` on `main` with `gh`, and SHALL leave out the
mDNS step and the press-and-hold step.

#### Scenario: No build of HEAD
- **WHEN** the driver runs on the Remote and `HEAD` has no successful Build & Release run on `main`
- **THEN** the script says that there is no successful run for the commit and downloads nothing

### Requirement: One step at a time, each answer saved
Each step SHALL show what to prepare, what to do and what to watch for, and run its command only
after Enter. `s` + Enter SHALL skip the step, `q` + Enter SHALL stop the test. After a step, the
maintainer SHALL answer `y`, `n` or `r` (run again). The answers and notes SHALL be saved to
`test-results/manual-test-results-<time>.md`.

#### Scenario: A step that did not work
- **WHEN** the maintainer answers `n` and types what happened
- **THEN** the results file has the step with "Result: NOT OK" and the note

### Requirement: Steps can be chosen
`tools/manual_test.sh` SHALL run all steps without arguments, and only the given steps with numbers
and ranges (for example `2 4-6 8`); a number with `+` SHALL run that step and all steps after it.

#### Scenario: Running from a step on
- **WHEN** a maintainer runs `tools/manual_test.sh 5+`
- **THEN** steps 1 to 4 are not shown and the test starts at step 5
