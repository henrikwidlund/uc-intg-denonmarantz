# ADR 0025 — Simple commands are typed calls of the receiver library

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `entities`, commits `f30c1ea`, `542d4b1`, `6affb96` |

## Context

The remote entity has the simple commands of the Python integration and more for older
receivers. `resources/commands.tsv` lists each name with the protocol text of the Python
integration. The Python integration sends that text as it is.

The text alone is not enough. The two brands and the protocol generations use different forms,
some commands only work in some states (for example a tone setting while a Dirac filter is
active), some values have ranges, and some commands go over HTTP when telnet is down. The
`denon-marantz` library knows these rules for each typed call.

## Decision

Every simple command of the table runs a typed call of the `denon-marantz` library
(`src/entities/simple_commands/typed.rs` and its four groups). A toggle command uses the library
toggle, which sends the other value than the one in the state. A table entry without a typed call
or a toggle is not supported, and its table text is never sent.

Raw text goes to the receiver only when the user sends text that is not a command name.

Alternatives considered:

- **Send the protocol text of the table as raw text, as the Python integration does.** Rejected:
  the driver would repeat the brand, generation, state and range rules that the library already
  has, or send commands that the receiver refuses or reads in another way.

## Consequences

**Positive**

- One place, the library, knows the protocol forms of each brand and generation.
- State checks, ranges and the choice of telnet or HTTP come with each call.
- A command that the library knows the receiver refuses in its state (for example tone control
  on while a Dirac filter is active) is not sent, but logged and answered OK, as for any other
  command.

**Negative / costs**

- A new simple command needs a typed call in the library first.
- The table and the typed groups must stay in step; unit tests check that every entry has a call
  or a toggle.
