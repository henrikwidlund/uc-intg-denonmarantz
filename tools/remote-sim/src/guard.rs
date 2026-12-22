// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The mute guard for each source select that the tool sends.
//!
//! The input levels of the web interface belong to the current source only, so they can be
//! checked only after the switch. [`select`] mutes the receiver, sends the select, waits until the
//! receiver has the source, reads the levels of the new source and unmutes only if they pass
//! [`levels_ok`]. Else it selects the previous source again while the receiver is still muted, and
//! then unmutes with the same rule. Every source select of the tool goes through [`select`] (a
//! select through the driver) or [`select_telnet`] (a select on the second connection). The tries
//! are the same; the wait depends on the path, see [`Path`].
//!
//! Each value of the receiver that the guard uses (mute state, source, volume) comes from a
//! question that the receiver answered now, see [`oracle::ask_fresh`].

use crate::oracle::{self, ANSWER_LIMIT, ask_fresh};
use crate::{Fail, checks::MAX_VOLUME};
use denon_marantz::proto::SourceLevels;
use denon_marantz::{Ask, Avr, Command, Query, Source, State, Zone};
use std::cell::Cell;
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// Time between the two reads of the web pages in [`read_pages`]. While `NET` plays, the receiver
/// can give an input levels page that cannot be read.
const SOURCE_PAGES_RETRY: Duration = Duration::from_secs(1);

/// The longest wait until the receiver reports a source, see [`wait_for_source`].
const SWITCH_LIMIT: Duration = Duration::from_secs(10);

/// Time between two source queries in [`wait_for_source`].
const SWITCH_POLL: Duration = Duration::from_millis(500);

/// How many times a source select is sent, see [`with_tries`]. The receiver can ignore a source
/// command that comes soon after another one.
const SELECT_TRIES: u32 = 3;

/// What [`select`] gave when nothing failed.
#[derive(Debug, PartialEq, Eq)]
pub enum Switched<T> {
    /// The levels of the new source passed [`levels_ok`]. The value of the select.
    Done(T),
    /// The levels of the new source did not pass or could not be read: the previous source was
    /// selected again. The text says why, for a skip.
    Back(String),
    /// Nothing was selected: the guard could not start. The text says why, for a skip.
    NotSent(String),
    /// The guard did not unmute: the unmute was not allowed (the volume is above the limit or not
    /// known) or failed, or the previous source could not be selected again after the guard muted
    /// the receiver. The guard then holds its mute, see [`mute_held`]. The caller handles it as a
    /// rise that was not lowered: no more source selects in the check, and the owner sets the
    /// source back. The text says what happened.
    VolumeStop(String),
}

impl<T> Switched<T> {
    /// The value of [`Switched::Done`] changed with `f`.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Switched<U> {
        match self {
            Self::Done(value) => Switched::Done(f(value)),
            Self::Back(why) => Switched::Back(why),
            Self::NotSent(why) => Switched::NotSent(why),
            Self::VolumeStop(why) => Switched::VolumeStop(why),
        }
    }

    /// The value of [`Switched::Done`], else why not.
    pub fn done(self) -> Result<T, NotDone> {
        match self {
            Self::Done(value) => Ok(value),
            Self::Back(why) | Self::NotSent(why) => Err(NotDone::Skip(why)),
            Self::VolumeStop(why) => Err(NotDone::VolumeStop(why)),
        }
    }
}

/// Why a [`Switched`] is not [`Switched::Done`].
#[derive(Debug, PartialEq, Eq)]
pub enum NotDone {
    /// [`Switched::Back`] or [`Switched::NotSent`]: the source from before the select is the
    /// source now. The caller skips and sets nothing back. The text says why.
    Skip(String),
    /// [`Switched::VolumeStop`]. The text says what happened.
    VolumeStop(String),
}

/// The result of [`select`] from the result `result` before the unmute and the result `unmute`
/// of the unmute. A failed unmute comes first: [`Switched::VolumeStop`], with the text of `result`.
fn with_unmute<T>(
    result: Result<Switched<T>, Fail>,
    unmute: Result<(), Fail>,
) -> Result<Switched<T>, Fail> {
    let Err(e) = unmute else {
        return result;
    };
    let before = match result {
        Ok(Switched::Done(_)) => "the source passed".to_owned(),
        Ok(Switched::Back(why) | Switched::NotSent(why) | Switched::VolumeStop(why)) => why,
        Err(fail) => fail.msg,
    };
    Ok(volume_stop(format!("{before}; {e}")))
}

/// What [`select`] does after the select, see [`after_switch`].
#[derive(Debug, PartialEq, Eq)]
enum AfterSwitch {
    /// Unmute: the guard muted the receiver, and the new source passed.
    Unmute,
    /// Nothing more: the receiver was muted before the guard, and the new source passed.
    StayMuted,
    /// Select the previous source again while muted. Then unmute only if `unmute`: the guard
    /// muted the receiver.
    Back { unmute: bool },
}

/// The step after the select. `guard_muted` tells if the guard sent the mute. `passed` tells if
/// the select worked and the levels of the new source passed [`levels_ok`].
const fn after_switch(guard_muted: bool, passed: bool) -> AfterSwitch {
    match (guard_muted, passed) {
        (true, true) => AfterSwitch::Unmute,
        (false, true) => AfterSwitch::StayMuted,
        (unmute, false) => AfterSwitch::Back { unmute },
    }
}

/// If the guard must send the mute, from the mute state `muted` that the receiver reported. Error
/// if the state is not known: an unmute could then unmute a receiver that was muted before.
fn mute_first(muted: Option<bool>) -> Result<bool, &'static str> {
    match muted {
        Some(muted) => Ok(!muted),
        None => Err("the mute state is not known"),
    }
}

/// The guard may unmute at the receiver volume `volume`: it is known, at or below `start`, the
/// volume at the start of the check, and at or below [`MAX_VOLUME`]. On the scale of the Remote (dB
/// plus 80).
fn may_unmute(volume: Option<f64>, start: f64) -> bool {
    volume.is_some_and(|v| v <= start.min(MAX_VOLUME))
}

/// Sources may be selected only while the receiver adds no level to the current source: else it
/// can be louder at the same volume. The page has a level for the whole source, or a level for
/// the analog and one for the digital inputs. Error if a known level is above 0 dB, or if the page
/// had neither.
pub fn levels_ok(levels: &SourceLevels) -> Result<(), String> {
    let SourceLevels {
        source_db,
        analog_db,
        digital_db,
    } = *levels;
    if [source_db, analog_db, digital_db]
        .into_iter()
        .flatten()
        .any(|db| db > 0)
    {
        return Err(format!(
            "the input levels are above 0 dB (source {}, analog {}, digital {})",
            db_text(source_db),
            db_text(analog_db),
            db_text(digital_db)
        ));
    }
    if source_db.is_some() || (analog_db.is_some() && digital_db.is_some()) {
        Ok(())
    } else {
        Err("the input levels are not known".to_owned())
    }
}

/// A level for a note: `3 dB`, or `--` if it is not known.
fn db_text(db: Option<i8>) -> String {
    db.map_or_else(|| "--".to_owned(), |db| format!("{db} dB"))
}

/// Read the source names and the input levels from the web interface with
/// [`oracle::read_source_names`]. A failed read is done once more after [`SOURCE_PAGES_RETRY`].
/// Returns what `read` reads from the state after the read that worked, without a copy of the
/// state. The state is locked while `read` runs: keep it short and call no method of the
/// receiver in it.
pub async fn read_pages<T>(avr: &Avr, read: impl FnOnce(&State) -> T) -> Result<T, String> {
    if oracle::read_source_names(avr).await.is_err() {
        sleep(SOURCE_PAGES_RETRY).await;
        oracle::read_source_names(avr)
            .await
            .map_err(|e| format!("{}, also in a second read", e.msg))?;
    }
    Ok(avr.with_state(read))
}

/// The longest time that [`confirm_mute`] asks the mute state again.
const MUTE_LIMIT: Duration = Duration::from_secs(3);

/// Time between two mute queries in [`confirm_mute`].
const MUTE_POLL: Duration = Duration::from_millis(500);

/// Send the mute state `muted` with `send` and ask it with `ask` until the receiver reports it, at
/// most [`MUTE_LIMIT`]. The receiver sends each answer to every telnet client, so an answer can
/// belong to another client or be late. After the first answer with another state, the mute is
/// sent once more.
async fn confirm_mute(
    muted: bool,
    send: impl AsyncFn() -> Result<(), Fail>,
    ask: impl AsyncFn() -> Result<Option<bool>, Fail>,
) -> Result<(), Fail> {
    send().await?;
    let deadline = Instant::now() + MUTE_LIMIT;
    let mut sent_again = false;
    loop {
        if ask().await? == Some(muted) {
            return Ok(());
        }
        if Instant::now() + MUTE_POLL > deadline {
            let state = if muted { "muted" } else { "unmuted" };
            return Err(Fail::new(format!("the receiver did not report {state}")));
        }
        if !sent_again {
            send().await?;
            sent_again = true;
        }
        sleep(MUTE_POLL).await;
    }
}

/// The receiver as the guard uses it. Each value comes from a question that the receiver answered
/// now, see [`oracle::ask_fresh`]. [`Avr`] is the real receiver and reads the receiver only with
/// that function and [`read_pages`]; the tests use a fake.
pub trait Receiver {
    /// The mute state and the source of the main zone.
    async fn mute_and_source(&self) -> Result<(Option<bool>, Option<Source>), Fail>;
    /// Send the mute state `muted` and ask it again, see [`confirm_mute`]. Error if the receiver
    /// does not report it.
    async fn set_mute(&self, muted: bool) -> Result<(), Fail>;
    /// The volume of the main zone, on the scale of the Remote (dB plus 80).
    async fn volume(&self) -> Result<f64, Fail>;
    /// Select `source` on the telnet connection.
    async fn select_source(&self, source: &Source) -> Result<(), Fail>;
    /// Ask the source once and wait at most `limit`. True only if the receiver answered and
    /// reports `source`.
    async fn reports_source(&self, source: &Source, limit: Duration) -> bool;
    /// Read the web pages again (see [`read_pages`]) and give the input levels of the current
    /// source.
    async fn levels(&self) -> Result<SourceLevels, String>;
}

impl Receiver for Avr {
    async fn mute_and_source(&self) -> Result<(Option<bool>, Option<Source>), Fail> {
        let asks = [Ask::Query(Query::Mute), Ask::Query(Query::Source)];
        ask_fresh(self, &asks, ANSWER_LIMIT, |state| {
            let zone = state.zone(Zone::Main);
            (zone.muted, zone.source.clone())
        })
        .await
    }

    async fn set_mute(&self, muted: bool) -> Result<(), Fail> {
        confirm_mute(
            muted,
            async || {
                self.telnet_send(Zone::Main, Command::Mute(muted)).await?;
                Ok(())
            },
            async || {
                let asks = [Ask::Query(Query::Mute)];
                ask_fresh(self, &asks, ANSWER_LIMIT, |state| {
                    state.zone(Zone::Main).muted
                })
                .await
            },
        )
        .await
    }

    async fn volume(&self) -> Result<f64, Fail> {
        oracle::fresh_volume(self).await
    }

    async fn select_source(&self, source: &Source) -> Result<(), Fail> {
        self.telnet_send(Zone::Main, Command::SelectSource(source))
            .await?;
        Ok(())
    }

    async fn reports_source(&self, source: &Source, limit: Duration) -> bool {
        let asks = [Ask::Query(Query::Source)];
        ask_fresh(self, &asks, limit, |state| state.main_source_is(source))
            .await
            .unwrap_or(false)
    }

    async fn levels(&self) -> Result<SourceLevels, String> {
        read_pages(self, |state| state.device().source_levels).await
    }
}

thread_local! {
    /// A guard left a source that was not checked, see [`mute_held`]. The tool runs on one thread
    /// (a `current_thread` runtime), so one value covers the run. Each test has its own thread and
    /// value.
    static UNCHECKED_LEFT: Cell<bool> = const { Cell::new(false) };
    /// A guard tried a select and has not checked the source yet, see [`UncheckedSource`]. One
    /// thread, as for [`UNCHECKED_LEFT`].
    static UNCHECKED_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// True if the guard left a source that was not checked, or did not unmute (see
/// [`Switched::VolumeStop`]). A source is not checked if the guard could not select the previous
/// source again, or was stopped after it tried a select and before the source was checked (for
/// example a watch ended the wait for a select, see [`UncheckedSource`]). A guard that tried no
/// select never sets it. This is also so if the receiver was muted before the guard. Then the
/// guard holds its mute: nothing may unmute the receiver until the end of the run, also not
/// `restore_power`, and no guard selects a source. The owner unmutes it by hand, see
/// [`unmute_gate`].
pub fn mute_held() -> bool {
    UNCHECKED_LEFT.get()
}

/// A [`Switched::VolumeStop`] with the text `why`. It sets [`mute_held`].
fn volume_stop<T>(why: String) -> Switched<T> {
    UNCHECKED_LEFT.set(true);
    Switched::VolumeStop(why)
}

/// A guard tried a select, and the source of the receiver is not checked yet: from just before the
/// first try until [`UncheckedSource::checked`], when the guard ends on a checked source (the
/// levels passed, the previous source was selected again, or the first try was refused with
/// [`RefusalIs::Done`]). If it is dropped before that, the guard was stopped in the middle, for
/// example because a watch ended the wait for it, or the select back failed. The source is then
/// not checked, so the mute counts as held, see [`mute_held`].
#[must_use]
pub struct UncheckedSource {
    checked: bool,
}

impl UncheckedSource {
    /// Mark the source as not checked.
    fn open() -> Self {
        UNCHECKED_OPEN.set(true);
        Self { checked: false }
    }

    /// The guard ends on a checked source. [`mute_held`] does not change.
    fn checked(mut self) {
        self.checked = true;
    }
}

impl Drop for UncheckedSource {
    fn drop(&mut self) {
        UNCHECKED_OPEN.set(false);
        if !self.checked {
            UNCHECKED_LEFT.set(true);
        }
    }
}

/// The one check before each unmute that the tool sends, for every caller outside the guard, see
/// [`gate`].
pub fn unmute_gate() -> Result<(), Fail> {
    gate(None)
}

/// The one check before each unmute. Error while [`mute_held`], or while a guard has a source that
/// is not checked and that is not `own`: then nothing may unmute, and the owner unmutes by hand.
/// `own` is the [`UncheckedSource`] of the guard that unmutes.
fn gate(own: Option<&UncheckedSource>) -> Result<(), Fail> {
    if mute_held() {
        return Err(Fail::new(
            "not unmuted: the mute guard holds its mute (an unmute of the guard was not allowed or \
             failed, or a source was not checked). Unmute it by hand",
        ));
    }
    if own.is_none() && UNCHECKED_OPEN.get() {
        return Err(Fail::new(
            "not unmuted: the mute guard checks a source. Unmute it by hand",
        ));
    }
    Ok(())
}

/// Ask the source of the main zone until the receiver reports `source`, at most
/// [`SWITCH_LIMIT`] in all, see [`Receiver::reports_source`].
async fn wait_for_source(rx: &impl Receiver, source: &Source) -> Result<(), Fail> {
    let deadline = Instant::now() + SWITCH_LIMIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if !left.is_zero() && rx.reports_source(source, left).await {
            return Ok(());
        }
        if Instant::now() + SWITCH_POLL >= deadline {
            return Err(Fail::new(format!(
                "the receiver did not report the source {} within {} s",
                source.display_name(),
                SWITCH_LIMIT.as_secs()
            )));
        }
        sleep(SWITCH_POLL).await;
    }
}

/// How [`guarded`] sees that the receiver has a source.
#[derive(Clone, Copy, Debug)]
enum Path {
    /// The select goes through the driver: wait up to `secs` seconds until the driver shows the
    /// name of the source (see [`Driver::label`]), then until the second connection reports it.
    /// The send gets that name. The select back of the previous source waits for its name in the
    /// driver too.
    Driver { secs: u64 },
    /// The select goes on the second connection: wait until it reports the source.
    Telnet,
}

/// The driver as [`select`] uses it.
pub trait Driver {
    /// Wait up to `secs` seconds until the driver shows the source with the name `label`.
    async fn wait_shown(&mut self, label: &str, secs: u64) -> Result<(), Fail>;
    /// The name of `source` in the source list of the driver. `None` if no name or more than one
    /// fits.
    fn label(&self, source: &Source) -> Option<String>;
}

/// No driver: only for [`select_telnet`].
struct NoDriver;

impl Driver for NoDriver {
    async fn wait_shown(&mut self, label: &str, _: u64) -> Result<(), Fail> {
        Err(Fail::new(format!(
            "no driver, so it cannot show the source {label}"
        )))
    }

    fn label(&self, _: &Source) -> Option<String> {
        None
    }
}

/// What a send of [`select`] did, from the answer of the driver or the receiver.
pub enum Sent<V> {
    /// The select may have reached the receiver: wait until the receiver has the source.
    Sent(V),
    /// The driver refused the select: nothing reached the receiver. What that means depends on
    /// [`RefusalIs`], see [`on_refusal`].
    Refused(V),
}

/// What a [`Sent::Refused`] on the first try means. The caller chooses it for each kind of send.
/// A refusal after an earlier try (sent, or ended in an error) always fails the try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalIs {
    /// The try failed: the guard tries again, and after the last try the select failed.
    FailedTry,
    /// The command is done without a send, for example a command that the driver does not
    /// support (code 501). Only on the first try: the guard reads no levels, selects nothing
    /// back, and only unmutes if it muted.
    Done,
}

/// Decide on a [`Sent::Refused`]. `Ok` (nothing was sent, and that is the result) only for
/// [`RefusalIs::Done`] on the first try. After an earlier try (`tried_before`) the receiver may
/// have the new source or not, so the try fails, also for [`RefusalIs::Done`].
fn on_refusal(refusal: RefusalIs, tried_before: bool) -> Result<(), Fail> {
    match (refusal, tried_before) {
        (RefusalIs::Done, false) => Ok(()),
        (_, true) => Err(Fail::new(
            "the driver refused a repeated select after an earlier try: the source is not confirmed",
        )),
        (RefusalIs::FailedTry, false) => Err(Fail::new("the driver refused the select")),
    }
}

/// What a select of [`select`] gave.
#[derive(Debug, PartialEq, Eq)]
pub struct Selected<V> {
    /// The value of the last send.
    pub value: V,
    /// The number of tries.
    pub tries: u32,
    /// The time in ms from the first send until the receiver had the source, in the driver too on
    /// a [`Path::Driver`].
    pub ms: u128,
    /// A select was tried; it may have reached the receiver. False only after a refusal with
    /// [`RefusalIs::Done`] on the first try.
    pub sent: bool,
}

/// Select `target` and wait until the receiver has it: the one rule for every source select.
/// `send` sends the select once with `io` and the name of `shown`. After a sent select, on `shown`
/// (the name and the time of a [`Path::Driver`]) it waits until the driver shows the name, then
/// [`wait_for_source`] waits until the receiver `rx` reports `target`. A refusal counts as
/// [`on_refusal`] says. A try that fails is done again, at most [`SELECT_TRIES`] times in all, see
/// [`with_tries`]. Each try opens `unchecked` before the send if it is not open: a select that was
/// tried may have reached the receiver.
async fn send_and_wait<C: Driver, V>(
    rx: &impl Receiver,
    io: &mut C,
    target: &Source,
    shown: Option<(&str, u64)>,
    refusal: RefusalIs,
    unchecked: &mut Option<UncheckedSource>,
    mut send: impl AsyncFnMut(&mut C, Option<&str>) -> Result<Sent<V>, Fail>,
) -> Result<Selected<V>, Fail> {
    let first = Instant::now();
    let mut tried_before = false;
    let mut nothing_sent = false;
    let label = shown.map(|(label, _)| label);
    let (tries, value) = with_tries(io, async |io: &mut C| {
        let first_try = !tried_before;
        tried_before = true;
        unchecked.get_or_insert_with(UncheckedSource::open);
        match send(io, label).await? {
            Sent::Refused(value) => {
                on_refusal(refusal, !first_try)?;
                nothing_sent = true;
                Ok(value)
            }
            Sent::Sent(value) => {
                if let Some((label, secs)) = shown {
                    io.wait_shown(label, secs).await?;
                }
                wait_for_source(rx, target).await?;
                Ok(value)
            }
        }
    })
    .await?;
    Ok(Selected {
        value,
        tries,
        ms: first.elapsed().as_millis(),
        sent: !nothing_sent,
    })
}

/// Run `attempt` with `io` until it works, at most [`SELECT_TRIES`] times. Returns the number of
/// tries and the value, or the error of the last try.
async fn with_tries<C, T>(
    io: &mut C,
    mut attempt: impl AsyncFnMut(&mut C) -> Result<T, Fail>,
) -> Result<(u32, T), Fail> {
    let mut tries = 1;
    loop {
        match attempt(io).await {
            Ok(value) => return Ok((tries, value)),
            Err(e) if tries >= SELECT_TRIES => {
                return Err(Fail::new(format!(
                    "no success in {SELECT_TRIES} tries, last: {e}"
                )));
            }
            Err(_) => tries += 1,
        }
    }
}

/// Unmute if [`gate`] with `own` and [`may_unmute`] allow it at the volume of the receiver now.
/// `start` is the volume at the start of the check, on the scale of the Remote (dB plus 80).
async fn unmute(rx: &impl Receiver, start: f64, own: Option<&UncheckedSource>) -> Result<(), Fail> {
    gate(own)?;
    let volume = rx.volume().await;
    let known = volume.as_ref().ok().copied();
    if !may_unmute(known, start) {
        // The volumes are on the scale of the Remote: dB plus 80.
        let limit = start.min(MAX_VOLUME) - 80.0;
        let why = match volume {
            Ok(now) => format!("the volume {} dB is above {limit} dB", now - 80.0),
            Err(e) => format!("the volume is not known ({e})"),
        };
        return Err(Fail::new(format!("{why}, the guard did not unmute")));
    }
    rx.set_mute(false).await
}

/// Select the source `target` through the driver `io` with the mute guard, see [`guarded`]. `send`
/// sends the select once with `io` and the name of `target` in the driver ([`Driver::label`]).
/// The guard waits up to `secs` seconds until the driver shows that name, then until the second
/// connection `avr` reports the source. `refusal` tells what a refusal of the first try means.
pub async fn select<C: Driver, V>(
    avr: &Avr,
    io: &mut C,
    start: f64,
    target: &Source,
    secs: u64,
    refusal: RefusalIs,
    mut send: impl AsyncFnMut(&mut C, &str) -> Result<Sent<V>, Fail>,
) -> Result<Switched<Selected<V>>, Fail> {
    let path = Path::Driver { secs };
    let send = async |io: &mut C, label: Option<&str>| match label {
        Some(label) => send(io, label).await,
        None => Err(Fail::new("no name of the source in the driver")),
    };
    guarded(avr, io, start, target, path, refusal, send).await
}

/// Select the source `target` on the second connection `avr` with the mute guard, see
/// [`guarded`]. `send` sends the select once. The guard waits until `avr` reports the source. A
/// refusal is a failed try.
pub async fn select_telnet<V>(
    avr: &Avr,
    start: f64,
    target: &Source,
    mut send: impl AsyncFnMut() -> Result<Sent<V>, Fail>,
) -> Result<Switched<Selected<V>>, Fail> {
    let send = async |_: &mut NoDriver, _: Option<&str>| send().await;
    let refusal = RefusalIs::FailedTry;
    guarded(
        avr,
        &mut NoDriver,
        start,
        target,
        Path::Telnet,
        refusal,
        send,
    )
    .await
}

/// Select the source `target` with the mute guard. `rx` is the receiver on the second connection,
/// `start` the volume at the start of the check, on the scale of the Remote (dB plus 80). `send`
/// sends the select once with `io` and, on a [`Path::Driver`], the name of `target` in the driver;
/// `path` tells how the guard waits until the receiver has the source.
///
/// 1. The mute state and the source are asked. On a [`Path::Driver`], the names of `target` and of
///    the previous source in the driver are looked up ([`Driver::label`]). If the receiver is not
///    muted, the guard mutes it.
/// 2. The guard selects `target` with `send` and waits (see [`send_and_wait`]). If nothing was sent
///    (a refusal with [`RefusalIs::Done`] on the first try), it only unmutes as in step 4: the
///    source did not change.
/// 3. The input levels of the new source are read with [`Receiver::levels`].
/// 4. If the select worked and the levels pass, the guard unmutes, only if it sent the mute and
///    only as [`may_unmute`] allows.
/// 5. Else the guard selects the previous source again on the second connection while muted, and
///    waits the same way (on a [`Path::Driver`] also for its name in the driver). Then it unmutes
///    the same way. This gives [`Switched::Back`].
///
/// A receiver that was muted before the guard stays muted. [`Switched::NotSent`] while
/// [`mute_held`], muted or not: no source is selected while the current source is not checked.
/// [`Switched::NotSent`] also if a query of step 1 is not answered, the mute state or the source
/// is not known, the driver has no single name for `target` or the previous source, or the mute
/// fails: then no select is sent. After a failed mute the guard tries to unmute with the same
/// rule, so it does not leave its own mute on. [`Switched::VolumeStop`] if an unmute of the guard
/// is not allowed or fails (see [`with_unmute`]), or if the previous source cannot be selected
/// again after the guard muted the receiver: it stays muted, see [`mute_held`]. Error if the
/// previous source cannot be selected again on a receiver that was muted before (this also sets
/// [`mute_held`]), or if a select error comes with a set back.
///
/// From just before the first try of a select until it ends on a checked source, the guard keeps
/// an [`UncheckedSource`], also on a receiver that was muted before. If the guard is dropped in
/// between, or the select back fails, the mute counts as held, see [`mute_held`]. Each unmute of
/// the guard goes through [`gate`] with that [`UncheckedSource`].
async fn guarded<C: Driver, V>(
    rx: &impl Receiver,
    io: &mut C,
    start: f64,
    target: &Source,
    path: Path,
    refusal: RefusalIs,
    send: impl AsyncFnMut(&mut C, Option<&str>) -> Result<Sent<V>, Fail>,
) -> Result<Switched<Selected<V>>, Fail> {
    let not_sent = |why: String| Ok(Switched::NotSent(format!("{why}: no source is selected")));
    if mute_held() {
        return not_sent("the mute guard holds its mute".to_owned());
    }
    let (muted, previous) = match rx.mute_and_source().await {
        Ok(state) => state,
        Err(e) => return not_sent(format!("the mute state and the source are not known: {e}")),
    };
    let guard_muted = match mute_first(muted) {
        Ok(guard_muted) => guard_muted,
        Err(why) => return not_sent(why.to_owned()),
    };
    let Some(previous) = previous else {
        return not_sent("the source is not known, so it could not be selected again".to_owned());
    };
    let name = previous.display_name();
    let (target_label, previous_label) = match path {
        Path::Driver { secs } => {
            let Some(label) = io.label(target) else {
                return not_sent(format!(
                    "the driver has no single name for the source {}",
                    target.display_name()
                ));
            };
            let Some(previous_label) = io.label(&previous) else {
                return not_sent(format!(
                    "the driver has no single name for the source {name}, so a select back could \
                     not be checked"
                ));
            };
            (Some((label, secs)), Some((previous_label, secs)))
        }
        Path::Telnet => (None, None),
    };
    let shown = target_label
        .as_ref()
        .map(|(label, secs)| (label.as_str(), *secs));
    if guard_muted && let Err(e) = rx.set_mute(true).await {
        let why = format!("the guard could not mute: {e}");
        let undo = unmute(rx, start, None).await;
        let text = if undo.is_ok() {
            format!("{why}; the guard unmuted again")
        } else {
            why
        };
        return with_unmute(not_sent(text), undo);
    }
    // Dropped while open (also at the end of this function): the mute counts as held.
    let mut unchecked: Option<UncheckedSource> = None;
    let selected = match send_and_wait(rx, io, target, shown, refusal, &mut unchecked, send).await {
        // Nothing was sent: the source did not change, so it is checked.
        Ok(selected) if !selected.sent => {
            let unmuted = if guard_muted {
                unmute(rx, start, unchecked.as_ref()).await
            } else {
                Ok(())
            };
            checked(unchecked);
            return match unmuted {
                Ok(()) => Ok(Switched::Done(selected)),
                Err(e) => Ok(volume_stop(format!(
                    "the driver refused the select, nothing was sent; {e}"
                ))),
            };
        }
        selected => selected,
    };
    let levels = match &selected {
        Ok(_) => rx.levels().await.and_then(|levels| levels_ok(&levels)),
        Err(e) => Err(format!("the select failed: {e}")),
    };
    match after_switch(guard_muted, levels.is_ok()) {
        AfterSwitch::Unmute => {
            let value = selected?;
            let unmuted = unmute(rx, start, unchecked.as_ref()).await;
            checked(unchecked);
            with_unmute(Ok(Switched::Done(value)), unmuted)
        }
        AfterSwitch::StayMuted => {
            checked(unchecked);
            Ok(Switched::Done(selected?))
        }
        AfterSwitch::Back {
            unmute: guard_unmutes,
        } => {
            let why = levels.err().unwrap_or_default();
            let shown = previous_label
                .as_ref()
                .map(|(label, secs)| (label.as_str(), *secs));
            if let Err(e) = select_previous(rx, io, &previous, shown, &mut unchecked).await {
                // `unchecked` is dropped while open: the mute counts as held.
                let text = format!("{why}; the source {name} could not be selected again: {e}");
                return if guard_unmutes {
                    Ok(volume_stop(format!(
                        "{text}. The receiver stays muted: unmute it by hand"
                    )))
                } else {
                    Err(Fail::new(format!(
                        "{text}. The receiver stays muted: unmute it by hand"
                    )))
                };
            }
            let back = format!("{why}; the source {name} was selected again");
            let result = match selected {
                Ok(_) => Ok(Switched::Back(back)),
                Err(_) => Err(Fail::new(back)),
            };
            if guard_unmutes {
                let unmuted = unmute(rx, start, unchecked.as_ref()).await;
                checked(unchecked);
                with_unmute(result, unmuted)
            } else {
                checked(unchecked);
                result
            }
        }
    }
}

/// The guard ends on a checked source: close `unchecked` if it is open.
fn checked(unchecked: Option<UncheckedSource>) {
    if let Some(unchecked) = unchecked {
        unchecked.checked();
    }
}

/// Select `previous` on the telnet connection of `rx` with [`send_and_wait`]. `shown` is the name
/// of `previous` in the driver and the time to wait for it on a [`Path::Driver`]. `unchecked` is
/// the [`UncheckedSource`] of the guard.
async fn select_previous<C: Driver>(
    rx: &impl Receiver,
    io: &mut C,
    previous: &Source,
    shown: Option<(&str, u64)>,
    unchecked: &mut Option<UncheckedSource>,
) -> Result<(), Fail> {
    let refusal = RefusalIs::FailedTry;
    send_and_wait(
        rx,
        io,
        previous,
        shown,
        refusal,
        unchecked,
        async |_: &mut C, _| {
            rx.select_source(previous).await?;
            Ok(Sent::Sent(()))
        },
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn levels(
        source_db: Option<i8>,
        analog_db: Option<i8>,
        digital_db: Option<i8>,
    ) -> SourceLevels {
        SourceLevels {
            source_db,
            analog_db,
            digital_db,
        }
    }

    #[test]
    fn levels_of_the_inputs_pass_only_at_or_below_0_db() {
        assert!(levels_ok(&levels(None, Some(0), Some(0))).is_ok());
        assert!(levels_ok(&levels(None, Some(-12), Some(-3))).is_ok());
        assert!(levels_ok(&levels(None, Some(1), Some(0))).is_err());
        assert!(levels_ok(&levels(None, Some(0), Some(12))).is_err());
        assert!(
            levels_ok(&levels(None, None, Some(0))).is_err(),
            "not known"
        );
        assert!(
            levels_ok(&levels(None, Some(0), None)).is_err(),
            "not known"
        );
        assert!(levels_ok(&levels(None, None, None)).is_err(), "not known");
    }

    #[test]
    fn the_level_of_the_whole_source_is_enough() {
        assert!(levels_ok(&levels(Some(0), None, None)).is_ok());
        assert!(levels_ok(&levels(Some(-12), None, None)).is_ok());
        assert!(levels_ok(&levels(Some(1), None, None)).is_err());
        assert!(levels_ok(&levels(Some(12), None, None)).is_err());
        assert!(levels_ok(&levels(Some(0), Some(-3), None)).is_ok());
        assert!(
            levels_ok(&levels(Some(0), Some(3), None)).is_err(),
            "each known level counts"
        );
        assert!(
            levels_ok(&levels(None, Some(5), None)).is_err_and(|e| e.contains("above 0 dB")),
            "a level above 0 dB is named also if the page is not complete"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_mute_is_asked_again_and_sent_once_more() {
        // The first answer is stale, the second shows the mute.
        let sends = Cell::new(0);
        let answers = RefCell::new(vec![Some(true), Some(false)]);
        let done = confirm_mute(
            true,
            async || {
                sends.set(sends.get() + 1);
                Ok(())
            },
            async || Ok(answers.borrow_mut().pop().flatten()),
        )
        .await;
        assert!(done.is_ok());
        assert_eq!(sends.get(), 2, "sent once more after the first miss");

        // The receiver never reports the unmute: the error comes after the limit.
        let sends = Cell::new(0);
        let asks = Cell::new(0);
        let start = Instant::now();
        let done = confirm_mute(
            false,
            async || {
                sends.set(sends.get() + 1);
                Ok(())
            },
            async || {
                asks.set(asks.get() + 1);
                Ok(Some(true))
            },
        )
        .await;
        assert_eq!(
            done.map_err(|e| e.msg),
            Err("the receiver did not report unmuted".to_owned())
        );
        assert_eq!(sends.get(), 2, "sent once more only");
        assert_eq!(asks.get(), 7, "asked at 0 s and every 500 ms until 3 s");
        assert_eq!(start.elapsed(), MUTE_LIMIT);
    }

    #[tokio::test]
    async fn a_select_is_tried_at_most_three_times() {
        let mut calls = 0;
        let tried = with_tries(&mut calls, async |calls: &mut u32| {
            *calls += 1;
            if *calls < 2 {
                Err(Fail::new("ignored"))
            } else {
                Ok(*calls)
            }
        })
        .await;
        assert!(matches!(tried, Ok((2, 2))));
        let mut calls = 0;
        let failed = with_tries(&mut calls, async |calls: &mut u32| {
            *calls += 1;
            Err::<(), _>(Fail::new(format!("try {calls}")))
        })
        .await;
        assert_eq!(calls, SELECT_TRIES);
        assert!(failed.is_err_and(|e| e.msg.ends_with("last: try 3")));
    }

    #[test]
    fn a_map_changes_only_the_value_of_done() {
        assert_eq!(Switched::Done(2).map(|v| v * 10), Switched::Done(20));
        let back = Switched::<u32>::Back("levels".to_owned());
        assert_eq!(back.map(|v| v * 10), Switched::Back("levels".to_owned()));
        let stop = Switched::<u32>::VolumeStop("volume".to_owned());
        assert_eq!(
            stop.map(|v| v * 10),
            Switched::VolumeStop("volume".to_owned())
        );
    }

    #[test]
    fn a_refusal_is_done_only_on_the_first_try_and_only_when_the_caller_says_so() {
        assert!(on_refusal(RefusalIs::Done, false).is_ok());
        assert!(
            on_refusal(RefusalIs::Done, true).is_err(),
            "after an earlier try"
        );
        assert!(on_refusal(RefusalIs::FailedTry, false).is_err());
        assert!(on_refusal(RefusalIs::FailedTry, true).is_err());
    }

    #[test]
    fn a_failed_unmute_is_a_volume_stop() {
        let refused = || Err(Fail::new("not unmuted"));
        assert_eq!(
            with_unmute(Ok(Switched::Done(1)), Ok(())).ok(),
            Some(Switched::Done(1))
        );
        assert_eq!(
            with_unmute(Ok(Switched::Done(1)), refused()).ok(),
            Some(Switched::VolumeStop(
                "the source passed; not unmuted".to_owned()
            ))
        );
        assert_eq!(
            with_unmute(Ok(Switched::<()>::Back("levels".to_owned())), refused()).ok(),
            Some(Switched::VolumeStop("levels; not unmuted".to_owned()))
        );
        assert_eq!(
            with_unmute(Ok(Switched::<()>::NotSent("no mute".to_owned())), refused()).ok(),
            Some(Switched::VolumeStop("no mute; not unmuted".to_owned()))
        );
        assert_eq!(
            with_unmute::<()>(Err(Fail::new("select failed")), refused()).ok(),
            Some(Switched::VolumeStop(
                "select failed; not unmuted".to_owned()
            ))
        );
        assert!(with_unmute::<()>(Err(Fail::new("select failed")), Ok(())).is_err());
    }

    #[test]
    fn the_guard_mutes_only_a_receiver_that_is_not_muted() {
        assert_eq!(mute_first(Some(false)), Ok(true));
        assert_eq!(mute_first(Some(true)), Ok(false));
        assert!(mute_first(None).is_err(), "not known");
    }

    #[test]
    fn the_guard_unmutes_only_what_it_muted() {
        assert_eq!(after_switch(true, true), AfterSwitch::Unmute);
        assert_eq!(after_switch(false, true), AfterSwitch::StayMuted);
        assert_eq!(
            after_switch(true, false),
            AfterSwitch::Back { unmute: true }
        );
        assert_eq!(
            after_switch(false, false),
            AfterSwitch::Back { unmute: false }
        );
    }

    #[test]
    fn the_unmute_needs_a_known_volume_at_or_below_both_limits() {
        assert!(may_unmute(Some(30.0), 35.0));
        assert!(may_unmute(Some(35.0), 35.0));
        assert!(!may_unmute(Some(35.5), 35.0), "above the start volume");
        assert!(may_unmute(Some(MAX_VOLUME), 50.0));
        assert!(!may_unmute(Some(MAX_VOLUME + 0.5), 50.0), "above the limit");
        assert!(!may_unmute(None, 35.0), "not known");
    }

    /// The result of the guard as text, for a failed test.
    fn show<T: std::fmt::Debug>(result: &Result<Switched<T>, Fail>) -> String {
        match result {
            Ok(switched) => format!("{switched:?}"),
            Err(e) => format!("error: {e}"),
        }
    }

    /// A receiver for the guard tests. `select_source` and the sends of the tests change
    /// `source`; `set_mute` changes `muted`.
    struct Fake {
        muted: Cell<Option<bool>>,
        source: RefCell<Option<Source>>,
        volume: Option<f64>,
        levels: Result<SourceLevels, String>,
        /// The receiver does not take a mute.
        mute_fails: bool,
        /// The receiver does not take a telnet select.
        select_fails: bool,
        mute_sends: Cell<u32>,
        level_reads: Cell<u32>,
    }

    impl Fake {
        fn new(muted: bool) -> Self {
            Self {
                muted: Cell::new(Some(muted)),
                source: RefCell::new(Some(src("TV"))),
                volume: Some(30.0),
                levels: Ok(levels(Some(0), None, None)),
                mute_fails: false,
                select_fails: false,
                mute_sends: Cell::new(0),
                level_reads: Cell::new(0),
            }
        }

        fn has(&self, source: &str) -> bool {
            self.source
                .borrow()
                .as_ref()
                .is_some_and(|s| s.is_same(&src(source)))
        }
    }

    impl Receiver for Fake {
        async fn mute_and_source(&self) -> Result<(Option<bool>, Option<Source>), Fail> {
            Ok((self.muted.get(), self.source.borrow().clone()))
        }

        async fn set_mute(&self, muted: bool) -> Result<(), Fail> {
            self.mute_sends.set(self.mute_sends.get() + 1);
            if !(self.mute_fails && muted) {
                self.muted.set(Some(muted));
            }
            if self.muted.get() == Some(muted) {
                Ok(())
            } else {
                Err(Fail::new("the receiver did not report muted"))
            }
        }

        async fn volume(&self) -> Result<f64, Fail> {
            self.volume.ok_or_else(|| Fail::new("no volume"))
        }

        async fn select_source(&self, source: &Source) -> Result<(), Fail> {
            if !self.select_fails {
                self.source.replace(Some(source.clone()));
            }
            Ok(())
        }

        async fn reports_source(&self, source: &Source, _: Duration) -> bool {
            self.source
                .borrow()
                .as_ref()
                .is_some_and(|s| s.is_same(source))
        }

        async fn levels(&self) -> Result<SourceLevels, String> {
            self.level_reads.set(self.level_reads.get() + 1);
            self.levels.clone()
        }
    }

    /// A driver that knows the names in `labels`. `waited` gets each name that the guard waits
    /// for.
    struct FakeDriver {
        labels: Vec<(&'static str, &'static str)>,
        waited: Vec<String>,
    }

    impl FakeDriver {
        fn new(labels: Vec<(&'static str, &'static str)>) -> Self {
            Self {
                labels,
                waited: Vec::new(),
            }
        }
    }

    impl Driver for FakeDriver {
        async fn wait_shown(&mut self, label: &str, _: u64) -> Result<(), Fail> {
            self.waited.push(label.to_owned());
            Ok(())
        }

        fn label(&self, source: &Source) -> Option<String> {
            self.labels
                .iter()
                .find(|(code, _)| src(code).is_same(source))
                .map(|(_, label)| (*label).to_owned())
        }
    }

    fn src(name: &str) -> Source {
        Source::from_name(name).expect("source")
    }

    /// What the send of a test does.
    #[derive(Clone, Copy)]
    enum Send {
        /// The receiver takes the select.
        Arrives,
        /// The receiver ignores the select.
        Lost,
        /// The driver refuses the select.
        Refused,
    }

    /// Run the guard on the telnet path from `TV` to `BD` with the start volume 35.
    async fn run(
        fake: &Fake,
        send: Send,
        refusal: RefusalIs,
    ) -> Result<Switched<Selected<()>>, Fail> {
        let target = src("BD");
        guarded(
            fake,
            &mut NoDriver,
            35.0,
            &target,
            Path::Telnet,
            refusal,
            async |_, _| match send {
                Send::Arrives => {
                    fake.source.replace(Some(target.clone()));
                    Ok(Sent::Sent(()))
                }
                Send::Lost => Ok(Sent::Sent(())),
                Send::Refused => Ok(Sent::Refused(())),
            },
        )
        .await
    }

    /// Clear the mute state of this test thread, see [`mute_held`].
    fn reset_mute() {
        UNCHECKED_LEFT.set(false);
        UNCHECKED_OPEN.set(false);
    }

    #[test]
    fn an_unchecked_source_that_is_dropped_holds_the_mute() {
        reset_mute();
        let unchecked = UncheckedSource::open();
        assert!(unmute_gate().is_err(), "a guard checks a source");
        assert!(gate(Some(&unchecked)).is_ok(), "the own guard may unmute");
        unchecked.checked();
        assert!(!mute_held());
        assert!(unmute_gate().is_ok(), "checked");

        drop(UncheckedSource::open());
        assert!(mute_held());
        assert!(unmute_gate().is_err());
        let unchecked = UncheckedSource::open();
        assert!(gate(Some(&unchecked)).is_err(), "held for the guard too");
        unchecked.checked();
        reset_mute();
    }

    /// Run the guard as [`run`] with the send `Send::Lost`, and end it after 1 s, while it waits
    /// for the source.
    async fn drop_guard(fake: &Fake) {
        let ended = tokio::time::timeout(
            Duration::from_secs(1),
            run(fake, Send::Lost, RefusalIs::FailedTry),
        )
        .await;
        assert!(ended.is_err(), "the wait ended the guard");
    }

    #[tokio::test(start_paused = true)]
    async fn a_guard_that_is_dropped_after_a_sent_select_holds_the_mute() {
        reset_mute();
        let fake = Fake::new(false);
        drop_guard(&fake).await;
        assert_eq!(fake.muted.get(), Some(true));
        assert!(mute_held());

        reset_mute();
        let fake = Fake::new(true);
        drop_guard(&fake).await;
        assert!(mute_held(), "also if the receiver was muted before");

        // Dropped while the first send waits for its answer: the select may have reached the
        // receiver.
        reset_mute();
        let fake = Fake::new(false);
        let target = src("BD");
        let mut io = NoDriver;
        let guard = guarded(
            &fake,
            &mut io,
            35.0,
            &target,
            Path::Telnet,
            RefusalIs::FailedTry,
            async |_, _| std::future::pending::<Result<Sent<()>, Fail>>().await,
        );
        let ended = tokio::time::timeout(Duration::from_secs(1), guard).await;
        assert!(ended.is_err());
        assert!(mute_held());
        reset_mute();
    }

    #[tokio::test(start_paused = true)]
    async fn a_guard_selects_nothing_while_the_mute_is_held() {
        for muted in [false, true] {
            reset_mute();
            UNCHECKED_LEFT.set(true);
            let fake = Fake::new(muted);
            let not_sent = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
            assert!(
                matches!(&not_sent, Ok(Switched::NotSent(why))
                    if why == "the mute guard holds its mute: no source is selected"),
                "{}",
                show(&not_sent)
            );
            assert_eq!((fake.mute_sends.get(), fake.muted.get()), (0, Some(muted)));
            assert!(fake.has("TV"));
        }
        reset_mute();
    }

    #[tokio::test(start_paused = true)]
    async fn the_guard_paths() {
        reset_mute();
        // Muted before: the guard does not mute or unmute.
        let fake = Fake::new(true);
        let done = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(matches!(
            done,
            Ok(Switched::Done(Selected { sent: true, .. }))
        ));
        assert_eq!((fake.mute_sends.get(), fake.muted.get()), (0, Some(true)));
        assert!(fake.has("BD"));

        // Pass: muted for the switch, unmuted after it.
        let fake = Fake::new(false);
        let done = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(matches!(
            done,
            Ok(Switched::Done(Selected { tries: 1, .. }))
        ));
        assert_eq!((fake.mute_sends.get(), fake.muted.get()), (2, Some(false)));
        assert!(!mute_held(), "a guard that ends closes its mute");
        assert!(unmute_gate().is_ok());

        // Levels fail: the previous source again, then unmuted.
        let mut fake = Fake::new(false);
        fake.levels = Ok(levels(Some(3), None, None));
        let back = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(matches!(back, Ok(Switched::Back(_))), "{}", show(&back));
        assert!(fake.has("TV"));
        assert_eq!(fake.muted.get(), Some(false));
        assert!(unmute_gate().is_ok());

        // Muted before and the levels fail: the previous source again, still muted, not held.
        let mut fake = Fake::new(true);
        fake.levels = Ok(levels(Some(3), None, None));
        let back = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(matches!(back, Ok(Switched::Back(_))), "{}", show(&back));
        assert!(fake.has("TV"));
        assert_eq!((fake.mute_sends.get(), fake.muted.get()), (0, Some(true)));
        assert!(!mute_held());
        assert!(unmute_gate().is_ok());

        // Try 1 fails with an error, try 2 is refused: a refusal after a try is an error, not
        // "nothing sent". The previous source again, unmuted.
        let fake = Fake::new(false);
        let target = src("BD");
        let tries = Cell::new(0);
        let failed = guarded(
            &fake,
            &mut NoDriver,
            35.0,
            &target,
            Path::Telnet,
            RefusalIs::Done,
            async |_, _| {
                tries.set(tries.get() + 1);
                if tries.get() == 1 {
                    Err(Fail::new("no answer"))
                } else {
                    Ok(Sent::Refused(()))
                }
            },
        )
        .await;
        assert!(
            failed
                .as_ref()
                .is_err_and(|e| e.msg.contains("was selected again")),
            "{}",
            show(&failed)
        );
        assert_eq!(tries.get(), SELECT_TRIES);
        assert!(fake.has("TV"));
        assert_eq!(fake.muted.get(), Some(false));
        assert!(!mute_held(), "the select back checked the source");

        // The select never arrives: 3 tries, the previous source again, an error, unmuted.
        let fake = Fake::new(false);
        let failed = run(&fake, Send::Lost, RefusalIs::FailedTry).await;
        assert!(
            failed
                .as_ref()
                .is_err_and(|e| e.msg.contains("no success in 3 tries")),
            "{}",
            show(&failed)
        );
        assert_eq!(fake.level_reads.get(), 0);
        assert_eq!(fake.muted.get(), Some(false));

        // The select back fails while the guard holds its mute: a volume stop, still muted.
        let mut fake = Fake::new(false);
        fake.levels = Err("levels page not read".to_owned());
        fake.select_fails = true;
        let stop = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(
            matches!(&stop, Ok(Switched::VolumeStop(why)) if why.contains("unmute it by hand")),
            "{}",
            show(&stop)
        );
        assert_eq!(fake.muted.get(), Some(true));
        assert!(mute_held());
        reset_mute();

        // Muted before and the select back fails: an error, and the mute is held: the source is
        // not checked.
        let mut fake = Fake::new(true);
        fake.levels = Err("levels page not read".to_owned());
        fake.select_fails = true;
        let failed = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(
            failed
                .as_ref()
                .is_err_and(|e| e.msg.contains("could not be selected again")),
            "{}",
            show(&failed)
        );
        assert_eq!((fake.mute_sends.get(), fake.muted.get()), (0, Some(true)));
        assert!(mute_held());
        reset_mute();

        // The unmute is not allowed: a volume stop, still muted.
        let mut fake = Fake::new(false);
        fake.volume = Some(36.0);
        let stop = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(
            matches!(stop, Ok(Switched::VolumeStop(_))),
            "{}",
            show(&stop)
        );
        assert_eq!(fake.muted.get(), Some(true));
        assert!(mute_held());
        reset_mute();

        // The mute is not taken: nothing is selected.
        let mut fake = Fake::new(false);
        fake.mute_fails = true;
        let not_sent = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(
            matches!(&not_sent, Ok(Switched::NotSent(why)) if why.contains("could not mute")),
            "{}",
            show(&not_sent)
        );
        assert!(fake.has("TV"));
        assert_eq!(
            (fake.mute_sends.get(), fake.muted.get()),
            (2, Some(false)),
            "the guard unmutes after a failed mute"
        );
        assert!(!mute_held(), "nothing was sent");

        // The mute is not taken and the unmute is not allowed: a volume stop, the mute is held.
        let mut fake = Fake::new(false);
        fake.mute_fails = true;
        fake.volume = Some(36.0);
        let stop = run(&fake, Send::Arrives, RefusalIs::FailedTry).await;
        assert!(
            matches!(&stop, Ok(Switched::VolumeStop(why)) if why.contains("could not mute")),
            "{}",
            show(&stop)
        );
        assert!(fake.has("TV"));
        assert!(mute_held());
        reset_mute();

        // A refusal on the first try that the caller takes as done: no levels, no select back.
        let fake = Fake::new(false);
        let done = run(&fake, Send::Refused, RefusalIs::Done).await;
        assert!(matches!(
            done,
            Ok(Switched::Done(Selected { sent: false, .. }))
        ));
        assert_eq!(fake.level_reads.get(), 0);
        assert_eq!(fake.muted.get(), Some(false));
        assert!(fake.has("TV"));
        assert!(!mute_held(), "nothing was sent");

        // The same refusal, but the unmute is not allowed: a volume stop, the mute is held.
        let mut fake = Fake::new(false);
        fake.volume = Some(36.0);
        let stop = run(&fake, Send::Refused, RefusalIs::Done).await;
        assert!(
            matches!(&stop, Ok(Switched::VolumeStop(why)) if why.contains("nothing was sent")),
            "{}",
            show(&stop)
        );
        assert_eq!(fake.muted.get(), Some(true));
        assert!(mute_held());
        reset_mute();

        // A refusal as a failed try: 3 tries, then the select failed.
        let fake = Fake::new(false);
        let failed = run(&fake, Send::Refused, RefusalIs::FailedTry).await;
        assert!(failed.is_err(), "{}", show(&failed));
        assert_eq!(fake.muted.get(), Some(false));

        // A refusal after a sent try is an error also when the caller takes a refusal as done.
        let fake = Fake::new(false);
        let target = src("BD");
        let tries = Cell::new(0);
        let failed = guarded(
            &fake,
            &mut NoDriver,
            35.0,
            &target,
            Path::Telnet,
            RefusalIs::Done,
            async |_, _| {
                tries.set(tries.get() + 1);
                Ok(if tries.get() == 1 {
                    Sent::Sent(())
                } else {
                    Sent::Refused(())
                })
            },
        )
        .await;
        assert!(
            failed
                .as_ref()
                .is_err_and(|e| e.msg.contains("refused a repeated select")),
            "{}",
            show(&failed)
        );
        assert_eq!(tries.get(), SELECT_TRIES);
        assert!(fake.has("TV"));
        assert_eq!(fake.muted.get(), Some(false));
        assert!(!mute_held());
    }

    #[tokio::test]
    async fn a_driver_path_needs_a_name_for_both_sources() {
        let fake = Fake::new(false);
        let mut driver = FakeDriver::new(vec![("TV", "TV")]);
        let target = src("BD");
        let send = async |_: &mut FakeDriver, _: Option<&str>| Ok(Sent::Sent(()));
        let path = Path::Driver { secs: 1 };
        let not_sent = guarded(
            &fake,
            &mut driver,
            35.0,
            &target,
            path,
            RefusalIs::FailedTry,
            send,
        )
        .await;
        assert!(
            matches!(&not_sent, Ok(Switched::NotSent(why)) if why.contains("no single name")),
            "{}",
            show(&not_sent)
        );
        assert_eq!(fake.mute_sends.get(), 0, "nothing is muted");
        let mut driver = FakeDriver::new(vec![("BD", "DISC")]);
        let send = async |_: &mut FakeDriver, _: Option<&str>| Ok(Sent::Sent(()));
        let not_sent = guarded(
            &fake,
            &mut driver,
            35.0,
            &target,
            path,
            RefusalIs::FailedTry,
            send,
        )
        .await;
        assert!(
            matches!(&not_sent, Ok(Switched::NotSent(why)) if why.contains("a select back could not be checked")),
            "{}",
            show(&not_sent)
        );
        assert_eq!(fake.mute_sends.get(), 0, "nothing is muted");
        assert!(fake.has("TV"));
        let mut driver = FakeDriver::new(vec![("TV", "TV Audio"), ("BD", "DISC")]);
        let send = async |_: &mut FakeDriver, label: Option<&str>| {
            assert_eq!(label, Some("DISC"), "the guard gives the name");
            fake.source.replace(Some(src("BD")));
            Ok(Sent::Sent(()))
        };
        let done = guarded(
            &fake,
            &mut driver,
            35.0,
            &target,
            path,
            RefusalIs::FailedTry,
            send,
        )
        .await;
        assert!(matches!(done, Ok(Switched::Done(_))), "{}", show(&done));
        assert_eq!(driver.waited, ["DISC"]);

        // Levels fail: the select back waits for the name of the previous source too.
        let mut fake = Fake::new(false);
        fake.levels = Ok(levels(Some(3), None, None));
        driver.waited.clear();
        let send = async |_: &mut FakeDriver, _: Option<&str>| {
            fake.source.replace(Some(src("BD")));
            Ok(Sent::Sent(()))
        };
        let back = guarded(
            &fake,
            &mut driver,
            35.0,
            &target,
            path,
            RefusalIs::FailedTry,
            send,
        )
        .await;
        assert!(matches!(back, Ok(Switched::Back(_))), "{}", show(&back));
        assert_eq!(driver.waited, ["DISC", "TV Audio"]);
        assert!(fake.has("TV"));

        // A refusal on the first try that the caller takes as done: no wait, no level read.
        let fake = Fake::new(false);
        driver.waited.clear();
        let send = async |_: &mut FakeDriver, _: Option<&str>| Ok(Sent::Refused(()));
        let done = guarded(
            &fake,
            &mut driver,
            35.0,
            &target,
            path,
            RefusalIs::Done,
            send,
        )
        .await;
        assert!(
            matches!(done, Ok(Switched::Done(Selected { sent: false, .. }))),
            "{}",
            show(&done)
        );
        assert!(driver.waited.is_empty());
        assert_eq!(fake.level_reads.get(), 0);
        assert_eq!(fake.muted.get(), Some(false));
        assert!(!mute_held());
    }
}
