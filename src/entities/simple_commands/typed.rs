// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Simple commands that use the typed calls of the library. The typed calls check the state of the
//! receiver, the ranges and the routing (telnet or HTTP). A toggle uses the library toggle, see
//! `Entry::toggle`. Any other name that is not here is sent as raw text from the table.

use denon_marantz::{Avr, Error};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::LazyLock;

pub type CallFuture<'a> = Pin<Box<dyn Future<Output = Result<(), Error>> + 'a>>;

/// A command: it calls the library.
pub type Run = for<'a> fn(&'a Avr) -> CallFuture<'a>;

/// One entry of a table: the name of the command and its call.
///
/// `call!("NAME", |avr| avr.device().set_dimmer(DimmerMode::Bright))`
macro_rules! call {
    // A body in braces, as rustfmt writes a long one. The parentheses keep the temporary values
    // of the body until the await ends.
    ($name:literal, |$avr:ident| { $($body:tt)* }) => {
        call!($name, |$avr| ($($body)*))
    };
    ($name:literal, |$avr:ident| $body:expr) => {
        ($name, {
            fn run($avr: &denon_marantz::Avr) -> $crate::entities::simple_commands::CallFuture<'_> {
                Box::pin(async move { $body.await })
            }
            run as $crate::entities::simple_commands::Run
        })
    };
}

mod group_a;
mod group_b;
mod group_c;
mod group_d;

type Table = &'static [(&'static str, Run)];

const TABLES: [Table; 4] = [
    group_a::TABLE,
    group_b::TABLE,
    group_c::TABLE,
    group_d::TABLE,
];

static REGISTRY: LazyLock<HashMap<&str, Run>> = LazyLock::new(|| {
    TABLES
        .iter()
        .flat_map(|table| table.iter().copied())
        .collect()
});

/// The typed call of a command, if there is one.
pub fn lookup(name: &str) -> Option<Run> {
    REGISTRY.get(name).copied()
}

/// The number of entries in all tables, also the ones with a name that is used twice.
#[cfg(test)]
pub fn entry_count() -> usize {
    TABLES.iter().map(|t| t.len()).sum()
}

/// The number of different names.
#[cfg(test)]
pub fn name_count() -> usize {
    REGISTRY.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::simple_commands::{ENTRIES, Entry};
    use crate::errors::ServiceError;
    use crate::test_support::Fake;

    /// Texts that the library sends and that are not the text of the table. The library has the
    /// text of the specification, the table has a text of the Python integration.
    /// `(name, text of the library)`
    const LIBRARY_TEXT: &[(&str, &str)] = &[
        ("BASS_DOWN", "PSTONE CTRL ON + PSBAS DOWN"),
        ("BASS_UP", "PSTONE CTRL ON + PSBAS UP"),
        ("CENTER_WIDTH_DOWN", "PSCEN DOWN + PSCEW DOWN"),
        ("CENTER_WIDTH_UP", "PSCEN UP + PSCEW UP"),
        ("TREBLE_DOWN", "PSTONE CTRL ON + PSTRE DOWN"),
        ("TREBLE_UP", "PSTONE CTRL ON + PSTRE UP"),
    ];

    /// Commands that the fake receiver cannot run: it has no Dirac Live.
    const NOT_ON_FAKE: &[&str] = &[
        "DIRAC_LIVE_FILTER_OFF",
        "DIRAC_LIVE_FILTER_SLOT1",
        "DIRAC_LIVE_FILTER_SLOT2",
        "DIRAC_LIVE_FILTER_SLOT3",
    ];

    /// The command text of a request path: `%20` is a space.
    fn decode(path: &str) -> String {
        let mut out = String::new();
        let bytes = path.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && let Some(hex) = path.get(i + 1..i + 3)
                && let Ok(byte) = u8::from_str_radix(hex, 16)
            {
                out.push(char::from(byte));
                i += 3;
            } else {
                out.push(char::from(bytes[i]));
                i += 1;
            }
        }
        out
    }

    fn typed_entries() -> impl Iterator<Item = &'static Entry> {
        ENTRIES.iter().filter(|e| lookup(e.name).is_some())
    }

    #[test]
    fn a_name_is_in_one_table_only() {
        assert_eq!(entry_count(), name_count());
    }

    #[test]
    fn every_typed_name_is_in_the_table() {
        let unknown: Vec<_> = TABLES
            .iter()
            .flat_map(|t| t.iter().map(|(name, _)| *name))
            .filter(|name| !ENTRIES.iter().any(|e| e.name == *name))
            .collect();
        assert!(unknown.is_empty(), "not in commands.tsv: {unknown:?}");
    }

    /// Texts of the library for a Marantz receiver that are not the text of the table.
    const LIBRARY_TEXT_MARANTZ: &[(&str, &str)] = &[("PICTURE_MODE_CUSTOM", "PVCTM")];

    /// The Auro settings: the library refuses them outside the Auro sound modes.
    fn is_auro(name: &str) -> bool {
        name.starts_with("AURO")
    }

    /// Runs the typed commands of a brand on a fake receiver and compares what they send with the
    /// text of the table. The Auro settings run in a Dolby sound mode first: they must be blocked
    /// and send nothing. Then they run in the Auro-3D sound mode. Returns the differences.
    async fn differences(denon: bool) -> Vec<String> {
        let fake = if denon {
            Fake::start(true).await
        } else {
            Fake::start_marantz().await
        };
        let avr = fake.avr().await;
        let mut wrong = Vec::new();
        let entries: Vec<&Entry> = typed_entries()
            .filter(|e| {
                let brand = if denon {
                    e.for_denon()
                } else {
                    e.for_marantz()
                };
                brand && !NOT_ON_FAKE.contains(&e.name)
            })
            .collect();
        let auro = entries.iter().filter(|e| is_auro(e.name)).count();
        if auro != 9 {
            wrong.push(format!("{auro} Auro settings, expected 9"));
        }
        for entry in &entries {
            let known = fake.commands().len();
            let result = lookup(entry.name).expect("typed")(&avr).await;
            if is_auro(entry.name) {
                let blocked = matches!(result, Err(Error::AuroBlockedBySoundMode))
                    && matches!(
                        result.map_err(ServiceError::from),
                        Err(ServiceError::Blocked(_))
                    );
                if !blocked || fake.commands().len() != known {
                    wrong.push(format!("{}: not blocked outside Auro", entry.name));
                }
            } else {
                compare(&fake, entry, result, known, denon, &mut wrong);
            }
        }
        fake.set_surround("AURO-3D");
        #[expect(clippy::disallowed_methods, reason = "no probe runs in the test")]
        avr.update().await.expect("read the fake receiver");
        for entry in entries.iter().filter(|e| is_auro(e.name)) {
            let known = fake.commands().len();
            let result = lookup(entry.name).expect("typed")(&avr).await;
            compare(&fake, entry, result, known, denon, &mut wrong);
        }
        wrong
    }

    /// Compares what `entry` sent after the first `known` commands with the text of the table.
    /// Adds a difference to `wrong`.
    fn compare(
        fake: &Fake,
        entry: &Entry,
        result: Result<(), Error>,
        known: usize,
        denon: bool,
        wrong: &mut Vec<String>,
    ) {
        if let Err(e) = result {
            wrong.push(format!("{}: error {e}", entry.name));
            return;
        }
        let sent: Vec<String> = fake.commands()[known..].iter().map(|p| decode(p)).collect();
        let brand_text = if denon { &[][..] } else { LIBRARY_TEXT_MARANTZ };
        let expected = brand_text
            .iter()
            .chain(LIBRARY_TEXT)
            .find(|(name, _)| *name == entry.name)
            .map_or_else(|| entry.text(denon), |(_, text)| text);
        if sent.join(" + ") != expected {
            wrong.push(format!("{}: sent {sent:?}, table {expected:?}", entry.name));
        }
    }

    #[tokio::test]
    async fn every_typed_command_sends_the_text_of_the_table_on_denon() {
        let wrong = differences(true).await;
        assert!(
            wrong.is_empty(),
            "{} differences:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    #[tokio::test]
    async fn every_typed_command_sends_the_text_of_the_table_on_marantz() {
        let wrong = differences(false).await;
        assert!(
            wrong.is_empty(),
            "{} differences:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    /// Runs every typed command on a receiver in a state and lists the ones that the library
    /// refuses because of the state. Nothing is sent for them.
    async fn refused_in(lines: &'static [&'static str]) -> Vec<&'static str> {
        use crate::device::discovery::{TEST_BUILDER, TestBuilder, start};
        use crate::test_support::{FakeTelnet, test_builder};
        use std::rc::Rc;
        let http = Fake::start(true).await;
        let telnet = FakeTelnet::start(move |line| {
            if line.ends_with('?') {
                lines.iter().map(|l| (*l).to_owned()).collect()
            } else {
                Vec::new()
            }
        })
        .await;
        let (http_port, telnet_port) = (http.port(), telnet.port);
        let setup: TestBuilder =
            Rc::new(move |_, builder| test_builder(http_port, telnet_port, builder));
        TEST_BUILDER.with(|slot| *slot.borrow_mut() = Some(setup));
        let avr = std::sync::Arc::new(
            test_builder(http_port, telnet_port, Avr::builder("127.0.0.1"))
                .connect()
                .await
                .expect("connect"),
        );
        start(&avr, true).await.expect("start");
        // The answers of the fake arrive as events.
        for _ in 0..100 {
            if avr.snapshot().device().dirac_filter.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let mut refused = Vec::new();
        for entry in typed_entries().filter(|e| e.for_denon()) {
            if NOT_ON_FAKE.contains(&entry.name) {
                continue;
            }
            if let Err(e) = lookup(entry.name).expect("typed")(&avr).await
                && e.is_blocked()
            {
                refused.push(entry.name);
            }
        }
        refused
    }

    /// With a Dirac filter selected, the library refuses the tone control, the Audyssey settings
    /// and the reference level. With Dynamic EQ off it refuses the reference level.
    #[tokio::test]
    async fn the_commands_that_the_library_refuses_in_a_state() {
        let dirac = refused_in(&["PSDIRAC 2", "PSDYNEQ ON"]).await;
        println!(
            "{} refused with a Dirac filter:\n{}",
            dirac.len(),
            dirac.join("\n")
        );
        let no_dynamic_eq = refused_in(&["PSDIRAC OFF", "PSDYNEQ OFF"]).await;
        println!(
            "{} refused with Dynamic EQ off:\n{}",
            no_dynamic_eq.len(),
            no_dynamic_eq.join("\n")
        );
        assert!(!dirac.is_empty() && !no_dynamic_eq.is_empty());
    }

    /// A receiver that reported `CVSW` and `PSMDAX MED` gets these forms from the subwoofer and
    /// MDAX commands. The values differ from the ones that the commands set.
    #[tokio::test]
    async fn the_subwoofer_and_mdax_commands_use_the_form_that_the_receiver_reported() {
        use crate::test_support::{FakeTelnet, test_builder};
        use denon_marantz::proto::Mdax;
        let http = Fake::start_marantz().await;
        let telnet = FakeTelnet::start(|_| Vec::new()).await;
        let avr = test_builder(http.port(), telnet.port, Avr::builder("127.0.0.1"))
            .connect()
            .await
            .expect("connect");
        avr.telnet_connect().await.expect("telnet");
        let reported = || {
            let state = avr.snapshot();
            let sound = &state.device().sound_settings;
            sound.subwoofer_cv && sound.mdax_medium_med && sound.mdax == Some(Mdax::Low)
        };
        // The fake sends a line only once it has accepted the connection: send until the state
        // has the values.
        for _ in 0..100 {
            telnet.send("CVSW OFF");
            telnet.send("PSMDAX MED");
            telnet.send("PSMDAX LOW");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            if reported() {
                break;
            }
        }
        assert!(reported(), "the forms were not reported");
        for name in ["SUBWOOFER_ON", "MDAX_MEDIUM"] {
            lookup(name).expect("typed")(&avr).await.expect(name);
        }
        // The telnet lines are written after the calls return.
        let wanted = ["CVSW ON", "PSMDAX MED"];
        let all_sent = || {
            let sent = telnet.received();
            wanted.iter().all(|line| sent.iter().any(|l| l == line))
        };
        for _ in 0..40 {
            if all_sent() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(all_sent(), "{wanted:?} not in {:?}", telnet.received());
    }

    /// No simple command is sent as raw text: each has a typed library call or a library toggle.
    #[test]
    fn every_command_has_a_typed_call_or_a_toggle() {
        let raw: Vec<&str> = ENTRIES
            .iter()
            .filter(|e| lookup(e.name).is_none() && e.toggle().is_none())
            .map(|e| e.name)
            .collect();
        assert!(raw.is_empty(), "sent as raw text: {raw:?}");
    }
}
