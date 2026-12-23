// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Saves the receiver settings that the `simple_commands` check changes, and the source (see
//! [`mark_source`]), and sets them back. The saved lines are also written to a file. If a run stops
//! before the settings are set back, the next run sets them back at its start.

use crate::guard::{self, Switched};
use crate::oracle::{self, ANSWER_LIMIT, Oracle};
use crate::speaker_text::changes_speakers;
use crate::{Fail, Options, checks, subwoofer};
use denon_marantz::proto::telnet::{
    AnswerShape, EventZone, Message, answer_prefix, answer_shape, answered_query, has_on_off_line,
    is_list_end, query_for_command, query_for_text,
};
use denon_marantz::proto::{BLOCK_RULES, BlockRule, Power, SoundModeGroup, Volume};
use denon_marantz::{
    Ask, Avr, Brand, Command, Info, Query, Setting, Source, State, TelnetEvent, Zone,
};
use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

/// The file with the saved settings, in the repository folder. It exists only while settings are
/// changed.
pub static FILE: LazyLock<PathBuf> =
    LazyLock::new(|| crate::repo_root().join("remote-sim-restore.txt"));

/// Queries of the settings, in the order in which they are set back. The source goes first: some
/// settings are kept for each source. The sound mode goes next: it can change the sound settings.
/// The Auro settings follow it, so that a detour to an Auro sound mode (see [`send`]) holds only
/// them. The speaker preset goes before the Dirac filter: each preset has its own filter. The Dirac
/// filter goes before MultEQ, and the tone control before bass and treble. [`send_order`] changes
/// this order for the settings of the library block rules, and [`write()`] sends a source and a
/// speaker preset that differ first. A caller that does not set the source back marks the source
/// line with [`mark_source`].
/// [`Queries`] puts the queries of [`EARLY`] that the commands have and the receiver offers right
/// after the source, adds the queries of the other commands at the end, and leaves out the queries
/// that the brand of the receiver does not have (see [`of_brand`]).
pub const HEAD: &[&str] = &[
    "SI?",
    "MS?",
    // The receiver takes the Auro settings only in the Auro sound modes, see [`send`].
    "PSAUROST ?",
    "PSAUROMODE ?",
    "PSAUROPR ?",
    "VSAUDIO ?",
    "VSMONI ?",
    "VSVPM ?",
    "BTTX ?",
    "BTLEV ?",
    "SLP?",
    "MNZST?",
    "ECO?",
    "SPPR ?",
    "PSDIRAC ?",
    "PSMULTEQ: ?",
    "PSDYNEQ ?",
    "PSREFLEV ?",
    "PSDYNVOL ?",
    "PSLFC ?",
    "PSDRC ?",
    "PSRSTR ?",
    "PSGEQ ?",
    "PSHEQ ?",
    "PSCINEMA EQ. ?",
    "PSCES ?",
    "PSLOM ?",
    "PSSPV ?",
    "PSSP: ?",
    "PSFH: ?",
    "PSPAN ?",
    "PSSURLEV ?",
    "PSIMAX ?",
    "PSIMAXAUD ?",
    "PSIMAXHPF ?",
    "PSIMAXLPF ?",
    "PSIMAXSWM ?",
    "PSIMAXSWO ?",
    "PSDIC ?",
    "PSDELAY ?",
    "PSDEL ?",
    "PSRSZ ?",
    "PSTONE CTRL ?",
    "PSBAS ?",
    "PSTRE ?",
    "SSTTR ?",
    "SSTTRLEV ?",
    "SSTTRLPF ?",
    // Tactile transducer off blocks the tactile channel: the transducer goes first.
    "CVTTR ?",
    "CV?",
];

/// Queries of values that limit the sound modes: the input mode and the digital codec. When the
/// commands have them and the receiver offers them, [`Queries`] puts them right after the source,
/// in this order, so that they are set back before the sound mode.
const EARLY: &[&str] = &["SD?", "DC?"];

/// The queries that the tests and the checks with a fixed list use: only [`HEAD`]. Not filtered
/// by brand: a read of all queries of a receiver uses [`Queries::for_commands`].
pub static HEAD_QUERIES: Queries = Queries::head();

/// The queries of the saved settings, each once: the source, the offered queries of [`EARLY`],
/// the rest of [`HEAD`] that the brand has (see [`of_brand`]), then the other library queries of
/// the commands that a check sends. The answer lines are sorted and set back in this order, except
/// that [`write()`] sends a source and a speaker preset that differ first, each alone: the speaker
/// preset goes right after the source, before the input mode and the digital codec.
#[derive(Debug, Clone)]
pub struct Queries(Cow<'static, [&'static str]>);

impl Queries {
    /// Only [`HEAD`], for [`HEAD_QUERIES`].
    const fn head() -> Self {
        Self(Cow::Borrowed(HEAD))
    }

    /// [`HEAD`] and the library query of each command text of `texts` (see [`query_text`]), in
    /// the order of `texts`, placed as [`Queries`] says.
    pub fn for_commands<'t>(info: &Info, texts: impl IntoIterator<Item = &'t str>) -> Self {
        let mut found: Vec<&'static str> = Vec::new();
        for text in texts {
            if let Some(query) = query_text(text, info)
                && !HEAD.contains(&query)
                && !found.contains(&query)
            {
                found.push(query);
            }
        }
        let (source, rest) = HEAD.split_first().expect("HEAD is not empty");
        let mut list = Vec::with_capacity(HEAD.len() + found.len());
        list.push(*source);
        list.extend(EARLY.iter().filter(|query| found.contains(query)));
        list.extend(rest.iter().filter(|query| of_brand(query, info.brand)));
        list.extend(found.into_iter().filter(|query| !EARLY.contains(query)));
        Self(Cow::Owned(list))
    }

    /// [`Queries::for_commands`] for the lines of the file [`FILE`]. A `#` before a line is not
    /// part of it.
    fn for_lines<'l>(info: &Info, lines: impl IntoIterator<Item = &'l str>) -> Self {
        Self::for_commands(
            info,
            lines
                .into_iter()
                .map(|line| line.strip_prefix('#').unwrap_or(line)),
        )
    }

    /// All queries, in their order.
    #[cfg(test)]
    pub fn all(&self) -> &[&'static str] {
        &self.0
    }

    /// All queries, for [`read`].
    pub fn whole(&self) -> Part<'_> {
        Part {
            queries: self,
            asked: Cow::Borrowed(&self.0),
        }
    }

    /// The queries of the list that are in `texts`, for [`read`]. Each text must be in the list.
    pub fn only(&self, texts: &[&str]) -> Part<'_> {
        assert!(
            texts.iter().all(|text| self.0.contains(text)),
            "{texts:?} is not a part of the queries"
        );
        self.select(|query| texts.contains(&query))
    }

    /// The queries of the list that are in `texts`, for [`read`]. A text that is not in the list
    /// is left out.
    pub fn any_of(&self, texts: &[&str]) -> Part<'_> {
        self.select(|query| texts.contains(&query))
    }

    /// The queries of the list for which `keep` returns true, in their order.
    fn select(&self, mut keep: impl FnMut(&'static str) -> bool) -> Part<'_> {
        Part {
            queries: self,
            asked: self
                .0
                .iter()
                .copied()
                .filter(|&query| keep(query))
                .collect(),
        }
    }

    /// The place of the query that a line answers, or `None` if no query asks for it. The longest
    /// query wins: `SSTTRLEV 50` answers `SSTTRLEV ?`, not `SSTTR ?`. `None` also when a library
    /// query of any brand that is not in the list has a longer answer start (see
    /// [`answered_query`]): `PVCN 50` (contrast) does not answer `PV?`, and `MSQUICK1` does not
    /// answer `MS?`. A picture mode answers the picture mode query, also when it starts like a
    /// picture adjustment: `PVSTM` answers `PV?`, not `PVST ?` (saturation).
    fn position(&self, line: &str) -> Option<usize> {
        let query = answered_query(line, &self.0, None)?;
        self.0.iter().rposition(|q| *q == query)
    }

    /// The query that a line answers, see [`Queries::position`].
    fn query_of(&self, line: &str) -> Option<&'static str> {
        self.position(line).map(|i| self.0[i])
    }

    /// Lines that set a value. The end line of a list, for example `CVEND` or `SSTTR END`, sets
    /// nothing. A quick select (`MSQUICK1`) or Smart Select line answers no query of the list, see
    /// [`Queries::position`]. A source line without a code sets nothing.
    fn is_saved(&self, line: &str) -> bool {
        self.query_of(line)
            .is_some_and(|query| sets_value(query, line))
    }

    /// The line can be sent by [`write()`]: it sets a saved setting (see [`Queries::is_saved`]), it
    /// is not an All Zone Stereo line other than `MNZST OFF` (see [`all_zone_stereo_ok`]), and it
    /// is not a sleep timer that counts down (see [`sleep_counts`]).
    fn sendable(&self, line: &str) -> bool {
        self.is_saved(line) && all_zone_stereo_ok(line) && !sleep_counts(line)
    }

    /// The kind of answer of `line`: the query as a place in the list, and a part that tells apart
    /// the lines of one query. For a query whose answer can have an on or off line (see
    /// [`has_on_off_line`]), a line whose value after the first space is `ON` or `OFF`, and the
    /// `ON/OFF` toggle command, have the part `ON/OFF`, for example `CVSW ON` next to the level
    /// `CVSW 50` in the `CV?` list. Else, for a query whose answer has one line for each channel
    /// or subwoofer (see [`AnswerShape::PerChannel`] and [`AnswerShape::List`]), the part is the
    /// text before the space, for example the channel `CVFL` or the subwoofer `PSSWL2`. For all
    /// other lines the part is empty.
    fn answer_kind<'l>(&self, line: &'l str) -> Option<(usize, &'l str)> {
        let on_off = |value: &str| matches!(value.trim_end(), "ON" | "OFF" | "ON/OFF");
        self.position(line).map(|i| {
            let query = self.0[i];
            let part = if has_on_off_line(query)
                && line.split_once(' ').is_some_and(|(_, value)| on_off(value))
            {
                "ON/OFF"
            } else if matches!(
                answer_shape(query),
                AnswerShape::PerChannel | AnswerShape::List
            ) {
                match line.split_once(' ') {
                    Some((channel, _)) => channel,
                    None => line,
                }
            } else {
                ""
            };
            (i, part)
        })
    }
}

/// The line, an answer to `query`, sets a value (see [`Queries::is_saved`]). An end line is never
/// a value, also for a query that the library does not list as a list query.
fn sets_value(query: &str, line: &str) -> bool {
    !is_list_end(query, line)
        && !line
            .strip_prefix(answer_prefix(query))
            .is_some_and(|rest| rest.trim() == "END")
        && line
            .strip_prefix(SOURCE)
            .is_none_or(|code| source_code(code).is_some())
}

/// The queries that one [`read`] asks: a part of a [`Queries`], in its order. The lines are
/// matched with all queries of the list, so a line of a query that is not asked is not taken for
/// a shorter query that is asked.
#[derive(Debug)]
pub struct Part<'q> {
    queries: &'q Queries,
    asked: Cow<'q, [&'static str]>,
}

impl Part<'_> {
    fn contains(&self, query: &str) -> bool {
        self.asked.contains(&query)
    }
}

/// The library query text of the command or answer `line` for the receiver `info`. `None` if
/// [`may_save`] refuses the query, `info` does not offer it (see [`Info::offers`]), the brand has
/// no text for it, or the line does not start with the answer start of the text.
fn query_text(line: &str, info: &Info) -> Option<&'static str> {
    let query = query_for_command(line).filter(|&query| may_save(query) && info.offers(query))?;
    query
        .text(info.brand)
        .filter(|text| line.starts_with(answer_prefix(text)))
}

/// The brand has a query for `text`, a text of [`HEAD`] (see [`Query::text`]). For example
/// `PSRSZ ?` (room size) is Denon only. True for a text that is not a library query.
fn of_brand(text: &str, brand: Brand) -> bool {
    query_for_text(text).is_none_or(|query| query.text(brand).is_some())
}

/// The query may be in [`Queries`]: it asks for a value of the main zone or of the whole receiver,
/// and not for the volume, the mute or the quick select (Smart Select on Marantz). [`read`] keeps
/// only the lines of the main zone. The volume and the mute are never set back: a set back must
/// not make the receiver louder. A quick select is a memory, not a setting: it recalls the source
/// and the volume.
fn may_save(query: Query) -> bool {
    query.zone() == Zone::Main && !matches!(query, Query::Volume | Query::Mute | Query::QuickSelect)
}

/// Saved answer lines and the queries that read them. The kinds of the lines (see
/// [`Queries::answer_kind`]) are places in these queries, so the two stay together.
#[derive(Debug)]
pub struct Saved<'q> {
    queries: &'q Queries,
    lines: Vec<String>,
    /// The queries that had no answer when the read reached [`ANSWER_LIMIT`].
    late: Vec<&'static str>,
    /// The sound mode lines that changed during the read and were left out, see
    /// [`read_for_save`].
    sound_left_out: Vec<String>,
}

impl<'q> Saved<'q> {
    /// The lines `lines`, read with `queries`. The lines must be in the order of the queries:
    /// [`write()`] sends them in this order.
    pub fn new(queries: &'q Queries, lines: Vec<String>) -> Self {
        Self {
            queries,
            lines,
            late: Vec::new(),
            sound_left_out: Vec::new(),
        }
    }

    /// A note for the result text that names the sound mode lines that were left out, see
    /// [`read_for_save`]. Empty if none was left out.
    pub fn sound_note(&self) -> String {
        if self.sound_left_out.is_empty() {
            String::new()
        } else {
            format!(
                ". Sound mode not saved, it changed during the read (it follows the input \
                 signal): {:?}",
                self.sound_left_out
            )
        }
    }

    /// The lines.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Keep only the lines that pass [`Queries::sendable`], so the file, [`write()`] and
    /// [`Answered`] use the same lines.
    pub fn keep_sendable(&mut self) {
        let queries = self.queries;
        self.lines.retain(|line| queries.sendable(line));
    }

    /// Mark the source lines, see [`mark_source`].
    pub fn mark_source(&mut self) {
        mark_source(&mut self.lines);
    }

    /// The number of lines that pass [`Queries::sendable`]: [`write()`] can send only these. A
    /// marked source line does not pass.
    pub fn sent_count(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| self.queries.sendable(l))
            .count()
    }
}

/// The answer lines of the receiver to the queries of `part`, in the order of its [`Queries`].
/// Each answer is also the command that sets the value again. A query with no answer gives no
/// line. [`oracle::ask_wait`] waits for the answers, at most [`ANSWER_LIMIT`]: a query that the
/// receiver does not answer while it answers others, for example `PSPAN ?` in some sound modes,
/// counts as not answered after a short quiet time. While the receiver answers none of the
/// queries, they are asked again. The queries that still have no answer at [`ANSWER_LIMIT`] are
/// late: they are printed and kept in the result. A skip if a value changed during the read, see
/// [`changed_values`]: then it is not known which line is the value. A skip with [`LOST_EVENTS`]
/// if the event channel dropped events: then an answer can be missing. Fails if the connection
/// ends during the read.
pub async fn read<'q>(avr: &Avr, part: &Part<'q>) -> Result<Saved<'q>, Fail> {
    read_with(avr, part, false).await
}

/// Like [`read`], for the lines to save. If only the sound mode changed (it follows the input
/// signal), its lines are left out and the other lines are kept, see [`Saved::sound_note`].
pub async fn read_for_save<'q>(avr: &Avr, part: &Part<'q>) -> Result<Saved<'q>, Fail> {
    read_with(avr, part, true).await
}

/// Text of the skip of [`read`] when the event channel dropped telnet events.
const LOST_EVENTS: &str = "telnet events were lost during the read";

/// [`read`], or [`read_for_save`] if `leave_out_sound` is true.
async fn read_with<'q>(
    avr: &Avr,
    part: &Part<'q>,
    leave_out_sound: bool,
) -> Result<Saved<'q>, Fail> {
    let queries = part.queries;
    if part.asked.is_empty() {
        return Ok(Saved::new(queries, Vec::new()));
    }
    let mut events = avr.telnet_events();
    let asks: Vec<Ask<'_>> = part.asked.iter().map(|q| Ask::Raw(q)).collect();
    let mut wait = std::pin::pin!(oracle::ask_wait(avr, &asks, ANSWER_LIMIT));
    let mut lines: Vec<String> = Vec::new();
    // The channel dropped events: an answer can be missing.
    let mut lost = false;
    let asked = loop {
        tokio::select! {
            biased;
            event = events.recv() => match event {
                Ok(event) => take_answer(part, &event, &mut lines),
                Err(RecvError::Lagged(_)) => lost = true,
                Err(RecvError::Closed) => break wait.as_mut().await?,
            },
            asked = wait.as_mut() => break asked?,
        }
    };
    // The library sends the event of a line before the wait can end, so the events of all
    // answers are in the channel, apart from the events that it dropped.
    loop {
        match events.try_recv() {
            Ok(event) => take_answer(part, &event, &mut lines),
            Err(TryRecvError::Lagged(_)) => lost = true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    if lost {
        return Err(Fail::skip(LOST_EVENTS));
    }
    let late: Vec<&'static str> = if asked.late {
        part.asked
            .iter()
            .copied()
            .filter(|q| asked.unanswered.iter().any(|o| o == q))
            .collect()
    } else {
        Vec::new()
    };
    if !late.is_empty() {
        crate::say(format_args!("      {}", no_answer(&late)));
    }
    lines.sort_by_cached_key(|line| queries.position(line));
    let sound_left_out = leave_out_changed_sound(queries, &mut lines, leave_out_sound)?;
    Ok(Saved {
        queries,
        lines,
        late,
        sound_left_out,
    })
}

/// Fails with a skip if a value changed during the read, see [`changed_values`]. If only the sound
/// mode changed and `leave_out_sound` is true, its lines are removed from `lines` and returned: the
/// receiver keeps one sound mode for each kind of input signal, so a new signal changes it.
fn leave_out_changed_sound(
    queries: &Queries,
    lines: &mut Vec<String>,
    leave_out_sound: bool,
) -> Result<Vec<String>, Fail> {
    let sound = |line: &str| sets(Query::SoundMode, line);
    let changed = changed_values(queries, lines);
    if changed.is_empty() {
        return Ok(Vec::new());
    }
    if !leave_out_sound
        || !changed
            .iter()
            .all(|(first, then)| sound(first) && sound(then))
    {
        let pairs: Vec<String> = changed
            .iter()
            .map(|(first, then)| format!("{first:?} then {then:?}"))
            .collect();
        return Err(Fail::skip(format!(
            "a value changed while the receiver was read: {}",
            pairs.join(", ")
        )));
    }
    Ok(lines.extract_if(.., |line| sound(line)).collect())
}

/// Adds the line of `event` to `lines` if it is a main zone answer to a query of `part` that sets
/// a value, and `lines` does not have it yet.
fn take_answer(part: &Part<'_>, event: &TelnetEvent, lines: &mut Vec<String>) {
    if !for_main_zone(event.zone) {
        return;
    }
    let mut line = format!("{}{}", event.event.code(), event.parameter);
    // Like the library for the source code: spaces at the end are not part of a value.
    line.truncate(line.trim_end().len());
    if let Some(query) = part
        .queries
        .query_of(&line)
        .filter(|query| part.contains(query))
        && sets_value(query, &line)
        && !lines.contains(&line)
    {
        lines.push(line);
    }
}

/// The text that names the queries `late` that had no answer at [`ANSWER_LIMIT`].
pub fn no_answer(late: &[&str]) -> String {
    format!("no answer within {} s to {late:?}", ANSWER_LIMIT.as_secs())
}

/// Pairs of lines of one kind (see [`Queries::answer_kind`]) with different values: the value
/// changed during the read. The first line of the kind comes first. Source lines are left out:
/// [`saved_source`] and [`taken`] do not use two source codes.
fn changed_values<'l>(queries: &Queries, lines: &'l [String]) -> Vec<(&'l str, &'l str)> {
    let kinds: Vec<_> = lines
        .iter()
        .map(|line| {
            (!line.starts_with(SOURCE))
                .then(|| queries.answer_kind(line))
                .flatten()
        })
        .collect();
    let mut pairs = Vec::new();
    for (i, (line, kind)) in lines.iter().zip(&kinds).enumerate() {
        if kind.is_none() {
            continue;
        }
        if let Some(first) = lines[..i]
            .iter()
            .zip(&kinds)
            .find(|(l, k)| *l != line && *k == kind)
            .map(|(l, _)| l)
        {
            pairs.push((first.as_str(), line.as_str()));
        }
    }
    pairs
}

/// The line is about the main zone or all zones. The lines of the other zones look like main zone
/// lines, for example `Z2CD` as `SICD`. All Zone Stereo (`MNZST`) is a line for all zones.
fn for_main_zone(zone: EventZone) -> bool {
    zone.applies_to(Zone::Main)
}

/// The kinds of answer (see [`Queries::answer_kind`]) that the saved settings have, sorted. See
/// [`Answered::can_set_back`].
pub struct Answered<'a> {
    queries: &'a Queries,
    kinds: Vec<(usize, &'a str)>,
    late: &'a [&'static str],
}

impl<'a> Answered<'a> {
    /// The kinds of answer of the saved settings `saved`. Only lines that [`write()`] can send
    /// count.
    pub fn new(saved: &'a Saved<'_>) -> Self {
        let queries = saved.queries;
        let mut kinds: Vec<_> = saved
            .lines
            .iter()
            .filter(|line| queries.sendable(line))
            .filter_map(|line| queries.answer_kind(line))
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        Self {
            queries,
            kinds,
            late: &saved.late,
        }
    }

    /// The queries that had no answer when the read of the saved settings reached
    /// [`ANSWER_LIMIT`].
    pub fn late(&self) -> &[&'static str] {
        self.late
    }

    /// Returns true if a query of the list reads the value of the command `text`.
    pub fn has_query(&self, text: &str) -> bool {
        self.queries.position(text).is_some()
    }

    /// Returns true if [`write()`] can set back the value of the command `text`: a query of the
    /// list reads it, and the saved settings have a line of the same kind (see
    /// [`Queries::answer_kind`]). The saved settings can miss a value: a receiver does not answer
    /// a query that its model or its mode does not have, for example `PSRSZ ?` (room size) in a
    /// sound mode without it, a query with an on or off line (see [`has_on_off_line`]) can come
    /// without its value line, and a sleep timer that counts down is not saved. Source commands
    /// are always allowed: the caller has its own source rule.
    pub fn can_set_back(&self, text: &str) -> bool {
        match self.queries.answer_kind(text) {
            None => false,
            Some((i, _)) if self.queries.0[i] == SOURCE_QUERY => true,
            Some(kind) => self.kinds.binary_search(&kind).is_ok(),
        }
    }
}

/// Send the saved lines of `saved` that differ from the receiver. The reads ask the queries of the
/// lines, and `SI?` when the lines hold a source (also a marked one). Lines that did not come back
/// are sent once more. A source and a speaker preset that differ are sent first, each alone, and
/// the receiver is read again after each. After the speaker preset, [`oracle::wait_after_preset`]
/// waits first until the receiver answers again. The source line is sent with the mute guard (see
/// [`guard::select_telnet`]), which waits until the receiver reports the source. Nothing is sent,
/// or nothing more, if the source differs and `source` is [`SourceSend::Never`] or the main zone is
/// not on, if the saved source does not pass the guard (the guard then selects the source before
/// again, [`SOURCE_LEVELS`]), if the guard could not start ([`GUARD_NOT_STARTED`]), if the receiver
/// did not take the source or the speaker preset, if it does not report the source later (also in
/// the last read after the retry), or if the marked lines (see [`mark_source`]) do not hold exactly
/// one code or another source than that one is selected in any read. If the guard did not unmute,
/// the result is [`Missed::GuardStop`]. An error of the guard is an error of this call, and so is a
/// source code that [`Source::from_name`] does not read (then nothing is sent). Nothing is sent if
/// the lines hold a marked and an unmarked source line with a code, see [`mixed_sources`]. Then all
/// lines without the marked ones are returned as [`Missed::NotSent`], with the reason. Else returns
/// as [`Missed::Lines`] the lines that the receiver did not take: they have a different value when
/// read again. Lines that do not pass [`Queries::sendable`] are never sent, returned or compared.
/// The Auro lines are sent in an Auro sound mode (see [`send`] and [`AuroRoute::pick`]) and judged
/// by the read in that mode (see [`AuroJudge::outcome`]). A retry sends the missed Auro lines (see
/// [`AuroJudge::missed`]) again in the same way. See [`AuroEnd`] for what the Auro passes left.
/// A line that turns the subwoofers off or changes a speaker setting is sent only when
/// [`subwoofer::line_stop`] gives no reason right before it; the lines that were not sent are in
/// [`KeptOn`]. A line that selects a Dirac Live filter is sent after them, see [`send_order`].
pub async fn write(avr: &Avr, saved: &Saved<'_>, source: SourceSend) -> Result<Missed, Fail> {
    let queries = saved.queries;
    let lines = saved.lines.as_slice();
    if mixed_sources(lines) {
        let unmarked = lines
            .iter()
            .filter(|l| !l.starts_with(MARKED_SOURCE) && queries.sendable(l));
        return Ok(Missed::NotSent(unmarked.cloned().collect(), MIXED_SOURCES));
    }
    let allow = allow_lines(avr.info().brand)?;
    let marked = lines.iter().any(|l| l.starts_with(MARKED_SOURCE));
    let start = single_code(lines, MARKED_SOURCE);
    let lines: Vec<String> = lines
        .iter()
        .filter(|l| !l.starts_with(MARKED_SOURCE) && queries.sendable(l))
        .cloned()
        .collect();
    // Each line passes `Link::stop` right before it is sent.
    let link = Guarded::new(avr);
    let lines = lines.as_slice();
    let has_source = marked
        || lines
            .iter()
            .any(|l| l.strip_prefix(SOURCE).and_then(source_code).is_some());
    let ask = write_queries(queries, lines, has_source);
    // Only the lines that differ are sent, so nothing changes that does not need to.
    let mut now = read(avr, &ask).await?.lines;
    // The marked source is not set back, so nothing is sent while another source is selected.
    if not_start_source(marked, start, &now) {
        return Ok(Missed::NotSent(lines.to_vec(), NOT_START_SOURCE));
    }
    // Some settings are kept for each source, and a speaker preset changes the settings of the
    // preset. So both go first and alone, and the other lines are compared with the values of the
    // saved source and preset.
    for prefix in [SOURCE, PRESET] {
        if let Some(line) = lines
            .iter()
            .find(|line| line.starts_with(prefix) && !taken(&now, line))
        {
            if prefix == SOURCE {
                // The caller checked the source rule only for a source line that may be sent.
                let SourceSend::Allowed { start: volume } = source else {
                    return Ok(Missed::NotSent(lines.to_vec(), SOURCE_NOT_ALLOWED));
                };
                // A source command can switch the zone on, at a volume that nothing lowers here.
                if avr.with_state(|state| state.zone(Zone::Main).power) != Some(Power::On) {
                    return Ok(Missed::NotSent(lines.to_vec(), ZONE_NOT_ON));
                }
                let target = line
                    .strip_prefix(SOURCE)
                    .and_then(source_code)
                    .and_then(Source::from_name)
                    .ok_or_else(|| Fail::new(format!("{line} has no known source code")))?;
                let switched = guard::select_telnet(avr, volume, &target, async || {
                    send(
                        &link,
                        &allow,
                        queries,
                        lines,
                        std::slice::from_ref(line),
                        &now,
                    )
                    .await?;
                    Ok(guard::Sent::Sent(()))
                })
                .await?;
                match switched {
                    Switched::Done(_) => {}
                    Switched::Back(why) => {
                        crate::say(format_args!("      {why}"));
                        return Ok(Missed::NotSent(lines.to_vec(), SOURCE_LEVELS));
                    }
                    Switched::NotSent(why) => {
                        crate::say(format_args!("      {why}"));
                        return Ok(Missed::NotSent(lines.to_vec(), GUARD_NOT_STARTED));
                    }
                    Switched::VolumeStop(why) => {
                        return Ok(Missed::GuardStop {
                            lines: lines.to_vec(),
                            why,
                        });
                    }
                }
            } else {
                send(
                    &link,
                    &allow,
                    queries,
                    lines,
                    std::slice::from_ref(line),
                    &now,
                )
                .await?;
            }
            tokio::time::sleep(SLOW_WAIT).await;
            if prefix == PRESET {
                // The receiver answers no query for a while after a speaker preset change.
                oracle::wait_after_preset(avr).await?;
            }
            now = read(avr, &ask).await?.lines;
            if not_start_source(marked, start, &now) {
                return Ok(Missed::NotSent(lines.to_vec(), NOT_START_SOURCE));
            }
            // Without the saved source or preset, the other lines would change the settings of
            // another source or preset.
            if !taken(&now, line) {
                let why = if prefix == SOURCE {
                    SOURCE_NOT_TAKEN
                } else {
                    PRESET_NOT_TAKEN
                };
                return Ok(Missed::NotSent(lines.to_vec(), why));
            }
        }
    }
    let changed = with_detour(queries, lines, &allow, differing(lines, &now));
    if changed.is_empty() {
        return Ok(Missed::Lines {
            lines: changed,
            late: Vec::new(),
            auro: AuroEnd::default(),
            kept_on: link.take_held(),
        });
    }
    // A source line is sent only alone, after the power check above: here the receiver lost the
    // source again, or did not report it.
    if changed.iter().any(|l| l.starts_with(SOURCE)) {
        return Ok(Missed::NotSent(lines.to_vec(), SOURCE_LOST));
    }
    let mut auro = AuroJudge::default();
    auro.add(send(&link, &allow, queries, lines, &changed, &now).await?);
    // The lines can hold a line of [`changes_sound`], and the receiver is busy after many lines.
    tokio::time::sleep(SLOW_WAIT).await;
    let now = read(avr, &ask).await?;
    if not_start_source(marked, start, &now.lines) {
        return Ok(Missed::NotSent(lines.to_vec(), NOT_START_SOURCE));
    }
    let missed = auro.missed(queries, lines, &now.lines);
    if missed.is_empty() {
        return Ok(Missed::Lines {
            lines: missed,
            late: Vec::new(),
            auro: auro.end(queries, &allow, lines, &now.lines),
            kept_on: link.take_held(),
        });
    }
    // A busy receiver can answer too late, or ignore a line while it applies the source, the sound
    // mode or a speaker preset. Send the missed lines again and ask for them and the values they
    // can change, see [`retry_queries`]. The lines that [`with_detour`] adds are checked again too,
    // because the retry changes them. A Dirac change can change the values of
    // [`Setting::quiet_changes`], and a line of [`changes_sound`] can change all settings. A source
    // line is sent only alone, after the power check above. A line that `Link::stop` held back is
    // missed too: the retry asks the receiver again right before the line.
    if missed.iter().any(|l| l.starts_with(SOURCE)) {
        return Ok(Missed::NotSent(lines.to_vec(), SOURCE_LOST));
    }
    let missed = with_detour(queries, lines, &allow, missed);
    auro.add(send(&link, &allow, queries, lines, &missed, &now.lines).await?);
    // The receiver is slow to take the settings after a Dirac filter change.
    let slow = missed
        .iter()
        .any(|l| changes_sound(l) || sets(Query::DiracFilter, l));
    tokio::time::sleep(if slow {
        SLOW_WAIT
    } else {
        Duration::from_secs(1)
    })
    .await;
    let again = retry_queries(&ask, &missed, has_source);
    let now = read(avr, &again).await?;
    if not_start_source(marked, start, &now.lines) {
        return Ok(Missed::NotSent(lines.to_vec(), NOT_START_SOURCE));
    }
    let asked = lines
        .iter()
        .filter(|line| queries.query_of(line).is_some_and(|q| again.contains(q)));
    // The lines that were held back also in the retry are not missed: the note names them.
    let kept_on = link.take_held();
    let mut missed = auro.missed(queries, asked, &now.lines);
    missed.retain(|line| !kept_on.holds(line));
    let end = auro.end(queries, &allow, lines, &now.lines);
    Ok(source_lost(lines, missed, now.late, end, kept_on))
}

/// Another source than the start source `start` of the marked lines is selected in the read `now`,
/// or `now` or the marked lines do not hold exactly one source code. False without marked lines.
/// Sources are compared with [`same_source_code`].
fn not_start_source(marked: bool, start: Option<&str>, now: &[String]) -> bool {
    marked
        && !start
            .is_some_and(|code| single_code(now, SOURCE).is_some_and(|n| same_source_code(code, n)))
}

/// The queries of the reads of [`write()`] before the retry: the query of each of `lines` (see
/// [`Queries::query_of`]), and `SI?` with `source`.
fn write_queries<'q>(queries: &'q Queries, lines: &[String], source: bool) -> Part<'q> {
    let line_queries: Vec<&str> = lines.iter().filter_map(|l| queries.query_of(l)).collect();
    queries.select(|q| line_queries.contains(&q) || source && q == SOURCE_QUERY)
}

/// The queries of the last read of [`write()`], after the retry of the lines `missed`, from the
/// queries of `ask`, the part that the earlier reads asked. The query of each missed line is asked
/// (see [`Queries::query_of`]), and all of `ask` after a line of [`changes_sound`]. The values
/// that a Dirac filter change sets again (see [`Setting::quiet_changes`]) are asked after a Dirac
/// line, also when the earlier reads did not ask them. With `source`, the source is always asked:
/// the read must show a lost source.
fn retry_queries<'q>(ask: &Part<'q>, missed: &[String], source: bool) -> Part<'q> {
    let queries = ask.queries;
    let missed_queries: Vec<&str> = missed
        .iter()
        .filter_map(|line| queries.query_of(line))
        .collect();
    let dirac = missed.iter().any(|line| sets(Query::DiracFilter, line));
    let dirac_quiet = Setting::DiracFilter.quiet_changes(Some(Zone::Main));
    let all = missed.iter().any(|line| changes_sound(line));
    queries.select(|q| {
        missed_queries.contains(&q)
            || dirac && query_for_text(q).is_some_and(|query| dirac_quiet.contains(&query))
            || all && ask.contains(q)
            || source && q == SOURCE_QUERY
    })
}

/// The lines `missed` of the last read of [`write()`] as [`Missed::Lines`], with the queries
/// `late` of that read, the end `auro` of the Auro detours and the lines `kept_on` that were not
/// sent. If they hold a source line, the receiver lost the source in the retry: all `lines` are
/// [`Missed::NotSent`] with [`SOURCE_LOST`], as in the earlier steps of [`write()`].
fn source_lost(
    lines: &[String],
    missed: Vec<String>,
    late: Vec<&'static str>,
    auro: AuroEnd,
    kept_on: KeptOn,
) -> Missed {
    if missed.iter().any(|l| l.starts_with(SOURCE)) {
        Missed::NotSent(lines.to_vec(), SOURCE_LOST)
    } else {
        Missed::Lines {
            lines: missed,
            late,
            auro,
            kept_on,
        }
    }
}

/// The saved lines that [`write()`] did not send, each with its reason of
/// [`subwoofer::line_stop`]: they turn the subwoofers off or change a speaker setting. They are
/// not compared and not kept in [`FILE`].
#[derive(Debug, Default, PartialEq)]
pub struct KeptOn {
    lines: Vec<(String, &'static str)>,
}

impl KeptOn {
    /// Keep the answer `why` of [`Link::stop`] for `line`: a line with a reason is held, with the
    /// last reason, and a line without one is not held anymore. The first time a line is held is
    /// printed. Returns `why`.
    fn decide(&mut self, line: &str, why: Option<&'static str>) -> Option<&'static str> {
        let at = self.lines.iter().position(|(held, _)| held == line);
        match (why, at) {
            (Some(why), Some(at)) => self.lines[at].1 = why,
            (Some(why), None) => {
                crate::say(format_args!("      {line} not sent: {why}"));
                self.lines.push((line.to_owned(), why));
            }
            (None, Some(at)) => {
                self.lines.remove(at);
            }
            (None, None) => {}
        }
        why
    }

    /// `line` was not sent.
    fn holds(&self, line: &str) -> bool {
        self.lines.iter().any(|(held, _)| held == line)
    }

    /// A note that names the lines with their reasons. `None` if no line is held.
    fn note(&self) -> Option<String> {
        (!self.lines.is_empty()).then(|| {
            let lines: Vec<String> = self
                .lines
                .iter()
                .map(|(line, why)| format!("{line} ({why})"))
                .collect();
            format!(
                "Not sent because of the Dirac Live filters: {}",
                lines.join(", ")
            )
        })
    }
}

/// The outcome of a saved line in [`write()`], see [`AuroJudge::outcome`].
#[derive(Debug, PartialEq)]
enum Outcome<'a> {
    /// The receiver has the line.
    Taken,
    /// The receiver does not have the line. The file stays. With the reason of the newest pass
    /// that did not send the line, see [`AuroPass::Refused`] and [`RETRY_NOT_REPORTED`].
    Missed(Option<&'a str>),
    /// The line was not sent: the receiver did not report an Auro sound mode. Only a note: the
    /// file does not keep it.
    Note,
}

/// The passes of [`send`] in one [`write()`] (the first pass and the retry), see [`AuroPass`].
/// [`AuroJudge::outcome`] decides each saved line from them and the last read.
#[derive(Debug, Default)]
struct AuroJudge {
    passes: Vec<AuroPass>,
}

impl AuroJudge {
    /// Add the pass of one [`send`].
    fn add(&mut self, pass: AuroPass) {
        if pass != AuroPass::Plain {
            self.passes.push(pass);
        }
    }

    /// The outcome of the saved line `line`, with the last read `now`. The only place that judges
    /// a line. The passes are looked at from the newest to the oldest:
    ///
    /// - A read in an Auro mode with an answer of the query of `line` decides: taken if the answer
    ///   is `line`. The receiver also answers the Auro queries outside the Auro modes, but there a
    ///   change does not apply. This holds also when a newer pass did not send the line; then the
    ///   reason of that pass is kept ([`RETRY_NOT_REPORTED`] for [`AuroPass::NotReported`]).
    /// - Else `line` is [`Outcome::Taken`] if `now` has it. A read in an Auro mode that asked the
    ///   query but got no answer does not decide: its older answers are out of date.
    /// - Else the newest pass that did not send `line` decides: [`AuroPass::NotReported`] gives
    ///   [`Outcome::Note`], but [`Outcome::Missed`] with [`RETRY_NOT_REPORTED`] if an older read in
    ///   an Auro mode asked the query (the line was sent there); [`AuroPass::Refused`] gives
    ///   [`Outcome::Missed`] with its reason.
    /// - Else `line` is [`Outcome::Missed`].
    fn outcome<'a>(&'a self, queries: &Queries, line: &str, now: &[String]) -> Outcome<'a> {
        let query = queries.query_of(line);
        let mut not_sent: Option<&AuroPass> = None;
        // A read in an Auro mode asked the query of `line` but got no answer.
        let mut sent_in_auro = false;
        for pass in self.passes.iter().rev() {
            match pass {
                AuroPass::Read { asked, lines } if query.is_some_and(|q| asked.contains(&q)) => {
                    let Some(answer) = lines.iter().find(|l| queries.query_of(l) == query) else {
                        // Asked but not answered: the older answers are out of date.
                        sent_in_auro = true;
                        break;
                    };
                    if answer == line {
                        return Outcome::Taken;
                    }
                    return Outcome::Missed(match not_sent {
                        Some(AuroPass::Refused { why, .. }) => Some(why.as_str()),
                        Some(AuroPass::NotReported(_)) => Some(RETRY_NOT_REPORTED),
                        _ => None,
                    });
                }
                AuroPass::NotReported(lines) | AuroPass::Refused { lines, .. }
                    if lines.iter().any(|l| l == line) =>
                {
                    not_sent.get_or_insert(pass);
                }
                _ => {}
            }
        }
        if taken(now, line) {
            return Outcome::Taken;
        }
        match not_sent {
            Some(AuroPass::NotReported(_)) if sent_in_auro => {
                Outcome::Missed(Some(RETRY_NOT_REPORTED))
            }
            Some(AuroPass::NotReported(_)) => Outcome::Note,
            Some(AuroPass::Refused { why, .. }) => Outcome::Missed(Some(why.as_str())),
            _ => Outcome::Missed(None),
        }
    }

    /// The lines of `lines` with [`Outcome::Missed`], see [`AuroJudge::outcome`].
    fn missed<'l>(
        &self,
        queries: &Queries,
        lines: impl IntoIterator<Item = &'l String>,
        now: &[String],
    ) -> Vec<String> {
        lines
            .into_iter()
            .filter(|line| matches!(self.outcome(queries, line, now), Outcome::Missed(_)))
            .cloned()
            .collect()
    }

    /// The [`AuroEnd`] of the write of `lines`, with the last read `now`: the lines with
    /// [`Outcome::Note`], the reasons of the lines with [`Outcome::Missed`], and
    /// [`left_in_auro`].
    fn end(
        &self,
        queries: &Queries,
        allow: &AllowLines,
        lines: &[String],
        now: &[String],
    ) -> AuroEnd {
        let mut end = AuroEnd {
            stayed: left_in_auro(allow, lines, now),
            ..AuroEnd::default()
        };
        for line in lines {
            match self.outcome(queries, line, now) {
                Outcome::Note => end.not_sent.push(line.clone()),
                Outcome::Missed(Some(why)) if !end.refused.iter().any(|r| r == why) => {
                    end.refused.push(why.to_owned());
                }
                _ => {}
            }
        }
        end
    }
}

/// The read `now` shows a sound mode that the sound mode rule of `allow` allows (an Auro mode),
/// but the saved sound mode line of `lines` is not such a mode.
fn left_in_auro(allow: &AllowLines, lines: &[String], now: &[String]) -> bool {
    let Some((rule, _)) = sound_mode_rule(allow) else {
        return false;
    };
    let mode = |list: &'_ [String]| {
        list.iter()
            .find(|line| sets(Query::SoundMode, line))
            .map(|line| allows(rule, line))
    };
    mode(lines) == Some(false) && mode(now) == Some(true)
}

/// What the Auro passes of [`write()`] left, see [`AuroJudge::end`].
#[derive(Debug, Default, PartialEq)]
pub struct AuroEnd {
    /// The lines with [`Outcome::Note`]: the receiver did not report an Auro sound mode. They are
    /// a note, like a sound mode that the receiver did not take.
    not_sent: Vec<String>,
    /// The reasons of the lines with [`Outcome::Missed`] that were not sent, each once.
    refused: Vec<String>,
    /// The receiver is in an Auro sound mode at the end, but the saved sound mode is not one. The
    /// saved sound mode line is then a missed line, not a note.
    stayed: bool,
}

fn differing(lines: &[String], now: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter(|line| !taken(now, line))
        .cloned()
        .collect()
}

/// The number of rules in [`BLOCK_RULES`].
const RULES: usize = BLOCK_RULES.len();

/// Each rule of [`detour_rules`] with its allow line, see [`allow_lines`].
type AllowLines = [(&'static BlockRule, String); RULES];

/// The rules of [`BLOCK_RULES`] that [`send_order`] works around, the inner ones first: a rule
/// comes before the rules that block its setting `by`. For example tone control off blocks bass
/// and treble, and a Dirac filter blocks tone control, so the tone control rule comes before the
/// Dirac rule. Rules of the same level keep the table order.
fn detour_rules() -> [&'static BlockRule; RULES] {
    let mut rules: [&BlockRule; RULES] = std::array::from_fn(|i| &BLOCK_RULES[i]);
    rules.sort_by_key(|rule| std::cmp::Reverse(level(rule.by)));
    rules
}

/// How many rule levels are above `query`, see [`level_within`].
fn level(query: Query) -> usize {
    level_within(query, RULES)
}

/// How many rule levels are above `query`: 0 if no rule blocks it, else one more than the highest
/// level of the settings `by` of the rules that block it. `limit` stops a loop in the table.
fn level_within(query: Query, limit: usize) -> usize {
    let Some(limit) = limit.checked_sub(1) else {
        return 0;
    };
    query
        .block_rules()
        .map(|rule| level_within(rule.by, limit) + 1)
        .max()
        .unwrap_or(0)
}

/// The rules with the setting `by` block `query`, see [`blocks_within`].
fn blocks(by: Query, query: Query) -> bool {
    blocks_within(by, query, RULES)
}

/// The rules with the setting `by` block `query`, directly or through the setting `by` of another
/// rule that they block. `limit` stops a loop in the table.
fn blocks_within(by: Query, query: Query, limit: usize) -> bool {
    let Some(limit) = limit.checked_sub(1) else {
        return false;
    };
    query
        .block_rules()
        .any(|rule| rule.by == by || blocks_within(by, rule.by, limit))
}

/// The line sets the value of `query`, see [`query_for_command`].
fn sets(query: Query, line: &str) -> bool {
    query_for_command(line) == Some(query)
}

/// The line sets a value that `rule` blocks, directly or through nested rules (see [`blocks`]).
fn blocked_by(rule: &BlockRule, line: &str) -> bool {
    query_for_command(line).is_some_and(|query| blocks(rule.by, query))
}

/// Each rule of [`detour_rules`], in the same order, with the line that sets the value of the rule
/// that allows the blocked settings, for `brand`: for example `PSDYNEQ ON`, `PSTONE CTRL ON` and
/// `PSDIRAC OFF`.
fn allow_lines(brand: Brand) -> Result<AllowLines, Fail> {
    let mut fail = None;
    let lines = detour_rules().map(|rule| {
        let mut line = String::new();
        if let Err(e) = rule.allow.write_line(brand, Zone::Main, &mut line) {
            fail.get_or_insert_with(|| {
                Fail::new(format!("{:?} cannot be written: {e}", rule.allow))
            });
        }
        line.truncate(line.trim_end_matches('\r').len());
        (rule, line)
    });
    fail.map_or(Ok(lines), Err)
}

/// Adds the saved lines of the settings `by` of all rules of `allow` (see [`allow_lines`]) that
/// block a line of `list`, directly or through nested rules (see [`blocked_by`]): [`send_order`]
/// needs them. An added line that allows the blocked lines (see [`allows`]) is left out again: the
/// receiver has it. It stays if `list` has a line of an outer rule that blocks it (see
/// [`detoured`]): that line can change it. When a line is added, the result is sorted by
/// [`Queries::position`].
fn with_detour(
    queries: &Queries,
    lines: &[String],
    allow: &AllowLines,
    mut list: Vec<String>,
) -> Vec<String> {
    let mut added = false;
    // For each rule: the added line allows the blocked lines.
    let mut added_allow = [false; RULES];
    for ((rule, _), added_allow) in allow.iter().zip(&mut added_allow) {
        if list.iter().any(|line| blocked_by(rule, line))
            && let Some(line) = lines.iter().find(|line| sets(rule.by, line))
            && !list.contains(line)
        {
            *added_allow = allows(rule, line);
            list.push(line.clone());
            added = true;
        }
    }
    if !added {
        return list;
    }
    // Outer rules first: an inner line at its allow value stays only if an outer line stays.
    for ((rule, _), _) in allow.iter().zip(added_allow).rev().filter(|(_, a)| *a) {
        if !detoured(rule, allow, &list)
            && let Some(i) = list.iter().position(|line| sets(rule.by, line))
        {
            list.swap_remove(i);
        }
    }
    list.sort_by_cached_key(|line| queries.position(line));
    list
}

/// The setting `by` of `rule` must be sent again in `list`: `list` has a line of the setting `by`
/// of an outer rule of `allow` that blocks it. That line changes the outer setting, and the
/// receiver can then change the inner setting without sending it (see [`Setting::quiet_changes`]).
fn detoured(rule: &BlockRule, allow: &AllowLines, list: &[String]) -> bool {
    allow
        .iter()
        .any(|(outer, _)| blocks(outer.by, rule.by) && list.iter().any(|line| sets(outer.by, line)))
}

/// The receiver as [`send`] uses it. [`Avr`] is the real receiver; the tests use a fake.
trait Link {
    /// Send `command` to the main zone on the telnet connection.
    async fn send(&self, command: Command<'_>) -> Result<(), Fail>;
    /// Wait for `time`.
    async fn pause(&self, time: Duration);
    /// The volume of the main zone, asked now, on the scale of the Remote (dB plus 80).
    async fn volume(&self) -> Result<f64, Fail>;
    /// Wait at most `limit` until the state shows a value of the setting `by` of `rule` that lets
    /// the blocked settings change, see [`BlockRule::blocks_now`].
    async fn reports_allowed(&self, rule: &BlockRule, limit: Duration) -> bool;
    /// The answer lines to the queries of `part`, see [`read`].
    async fn read_lines(&self, part: &Part<'_>) -> Result<Vec<String>, Fail>;
    /// Why the line `line` must not be sent now, or `None` if it may, see
    /// [`subwoofer::line_stop`]. The link keeps the line and the reason of the last answer, see
    /// [`KeptOn::decide`].
    async fn stop(&self, line: &str) -> Option<&'static str>;
}

/// The telnet connection of [`write()`]. Each line that it sends must pass [`Link::stop`] right
/// before: a line that was sent before it, for example a speaker preset or a Dirac filter, can
/// change the answer.
struct Guarded<'a> {
    avr: &'a Avr,
    /// The lines that were not sent.
    held: Mutex<KeptOn>,
}

impl<'a> Guarded<'a> {
    fn new(avr: &'a Avr) -> Self {
        Self {
            avr,
            held: Mutex::default(),
        }
    }

    /// Take the lines that were not sent.
    fn take_held(&self) -> KeptOn {
        self.held
            .lock()
            .map(|mut held| std::mem::take(&mut *held))
            .unwrap_or_default()
    }
}

impl Link for Guarded<'_> {
    async fn send(&self, command: Command<'_>) -> Result<(), Fail> {
        self.avr.telnet_send(Zone::Main, command).await?;
        Ok(())
    }

    async fn pause(&self, time: Duration) {
        tokio::time::sleep(time).await;
    }

    async fn volume(&self) -> Result<f64, Fail> {
        oracle::fresh_volume(self.avr).await
    }

    async fn reports_allowed(&self, rule: &BlockRule, limit: Duration) -> bool {
        let mut state = self.avr.state();
        tokio::time::timeout(
            limit,
            state.wait_for(|state| rule.blocks_now(state) == Some(false)),
        )
        .await
        .is_ok_and(|reported| reported.is_ok())
    }

    async fn read_lines(&self, part: &Part<'_>) -> Result<Vec<String>, Fail> {
        Ok(read(self.avr, part).await?.lines)
    }

    async fn stop(&self, line: &str) -> Option<&'static str> {
        let why = subwoofer::line_stop(self.avr, line).await;
        match self.held.lock() {
            Ok(mut held) => held.decide(line, why),
            Err(_) => why,
        }
    }
}

/// The longest wait in [`send`] until the receiver reports an Auro sound mode.
const AURO_WAIT: Duration = Duration::from_secs(5);

/// What one [`send`] did with the lines that the sound mode rule blocks (the Auro lines), see
/// [`AuroJudge`].
#[derive(Debug, PartialEq)]
enum AuroPass {
    /// The list has no Auro line.
    Plain,
    /// The Auro lines `lines` were not sent, for the reason `why`: see [`detour_refused`] and
    /// [`NO_SAVED_MODE`].
    Refused { why: String, lines: Vec<String> },
    /// The receiver did not report an Auro sound mode within [`AURO_WAIT`]. These Auro lines were
    /// not sent.
    NotReported(Vec<String>),
    /// The Auro lines were sent in an Auro sound mode, and the queries `asked` were read there.
    /// `lines` are the answers: a query can have none.
    Read {
        asked: Vec<&'static str>,
        lines: Vec<String>,
    },
}

/// Why [`send`] does not send Auro lines when the saved lines have no sound mode line and the
/// receiver does not report an Auro mode: it could not leave the Auro mode again. See
/// [`AuroRoute::pick`].
const NO_SAVED_MODE: &str = "there is no saved sound mode";

/// Why an Auro line that a read in an Auro mode showed as not taken was not sent again: the
/// receiver did not report an Auro sound mode in the retry.
const RETRY_NOT_REPORTED: &str = "the receiver did not report an Auro sound mode in the retry";

/// How [`send`] reaches an Auro sound mode for the lines that the sound mode rule blocks (the
/// Auro lines), see [`AuroRoute::pick`].
#[derive(Debug, PartialEq)]
enum AuroWay<'a> {
    /// The saved sound mode line is an Auro mode: it is sent first.
    SavedMode(&'a str),
    /// The receiver reports an Auro mode now, or the saved sound mode is an Auro mode that the
    /// receiver has: no sound mode line is sent first.
    AlreadyIn,
    /// The allow line (Auro-3D) is sent first. The saved sound mode goes back after the Auro
    /// lines.
    Detour(&'a str),
    /// No way: the Auro lines are not sent, for this reason ([`detour_refused`] or
    /// [`NO_SAVED_MODE`]).
    Impossible(String),
}

/// The lines of one [`send`] with Auro lines, in their order: `pre`, then the Auro lines, then
/// the rest. The way into the Auro mode and the saved sound mode line `back` are not in it.
struct AuroRoute<'a> {
    list: Vec<&'a str>,
    /// The number of lines before the Auro lines.
    pre: usize,
    /// The number of Auro lines.
    auro: usize,
    /// The saved sound mode line if it is not an Auro mode: it is sent after the Auro lines.
    back: Option<&'a str>,
}

impl<'a> AuroRoute<'a> {
    /// The route of `order` (see [`send_order`]) for `rule`, and the way into the Auro mode:
    ///
    /// 1. [`AuroWay::SavedMode`] if the saved sound mode line of `order` is an Auro mode.
    /// 2. With a saved sound mode line that is not an Auro mode ([`with_detour`] always adds it):
    ///    [`AuroWay::Impossible`] for the reason of [`detour_refused`] (volume, or a sound mode
    ///    that the library cannot select). Else [`AuroWay::AlreadyIn`] if the receiver reports an
    ///    Auro mode now, else [`AuroWay::Detour`]. The saved sound mode goes back after both.
    /// 3. [`AuroWay::AlreadyIn`] if `saved` has a sound mode line: it is an Auro mode that the
    ///    receiver has, so [`with_detour`] left it out.
    /// 4. [`AuroWay::AlreadyIn`] if the receiver reports an Auro mode now: without a saved sound
    ///    mode line, nothing changes the sound mode.
    /// 5. Else [`AuroWay::Impossible`] with [`NO_SAVED_MODE`].
    ///
    /// `None` if `order` has no Auro line.
    async fn pick(
        link: &impl Link,
        rule: &BlockRule,
        allow_line: &'a str,
        order: &[&'a str],
        saved: &[String],
    ) -> Option<(Self, AuroWay<'a>)> {
        let first = order.iter().position(|line| blocked_by(rule, line))?;
        // The places of the allow line of a detour of [`send_order`] and of the saved sound mode
        // line.
        let (detour, mode) = match sound_detour(order, allow_line) {
            Some((start, back)) => (Some(start), Some(back)),
            None => (
                None,
                order.iter().position(|line| sets(Query::SoundMode, line)),
            ),
        };
        let saved_auro = mode.filter(|&i| allows(rule, order[i])).map(|i| order[i]);
        let back = mode.filter(|_| saved_auro.is_none()).map(|i| order[i]);
        let keep = |i: &usize| Some(*i) != detour && Some(*i) != mode;
        let mut list: Vec<&str> = (0..first).filter(keep).map(|i| order[i]).collect();
        let pre = list.len();
        list.extend(order.iter().filter(|line| blocked_by(rule, line)));
        let auro = list.len() - pre;
        list.extend(
            (first..order.len())
                .filter(|i| keep(i) && !blocked_by(rule, order[*i]))
                .map(|i| order[i]),
        );
        let way = if let Some(line) = saved_auro {
            AuroWay::SavedMode(line)
        } else if let Some(back) = back {
            if let Some(why) = detour_refused(link, back).await {
                AuroWay::Impossible(why)
            } else if link.reports_allowed(rule, Duration::ZERO).await {
                AuroWay::AlreadyIn
            } else {
                AuroWay::Detour(allow_line)
            }
        } else if saved.iter().any(|line| sets(Query::SoundMode, line))
            || link.reports_allowed(rule, Duration::ZERO).await
        {
            AuroWay::AlreadyIn
        } else {
            AuroWay::Impossible(NO_SAVED_MODE.to_owned())
        };
        Some((
            Self {
                list,
                pre,
                auro,
                back,
            },
            way,
        ))
    }

    fn auro_lines(&self) -> &[&'a str] {
        &self.list[self.pre..self.pre + self.auro]
    }

    fn auro_owned(&self) -> Vec<String> {
        self.auro_lines()
            .iter()
            .map(|&line| line.to_owned())
            .collect()
    }
}

/// Send `lines` in the order of [`send_order`], see [`send_range`]. The receiver takes the Auro
/// settings only in an Auro sound mode. Without Auro lines, all lines are sent:
/// [`AuroPass::Plain`]. Else [`AuroRoute::pick`] picks the way into an Auro mode (it checks the
/// volume when a saved sound mode that is not an Auro mode goes back), and one flow sends the
/// lines for every way:
///
/// - [`AuroWay::Impossible`]: the Auro lines are not sent, the other lines are. The saved sound
///   mode line is left out if the last read `now` has it: [`with_detour`] added it only for the
///   detour.
/// - Else the lines before the Auro lines are sent, then the line of the way, if any. [`send`]
///   waits up to [`AURO_WAIT`] until the receiver reports an Auro mode. Without the report, the
///   Auro lines are not sent: [`AuroPass::NotReported`]. Else, after [`AURO_SETTLE`], the Auro
///   lines are sent and read in the Auro mode, see [`read_in_auro`]. Then the saved sound mode line
///   goes back if it is not an Auro mode, also after an error, and then the rest.
async fn send(
    link: &impl Link,
    allow: &AllowLines,
    queries: &Queries,
    saved: &[String],
    lines: &[String],
    now: &[String],
) -> Result<AuroPass, Fail> {
    let order = send_order(lines, allow);
    let picked = match sound_mode_rule(allow) {
        Some((rule, allow_line)) => AuroRoute::pick(link, rule, allow_line, &order, saved)
            .await
            .map(|picked| (*rule, picked)),
        None => None,
    };
    let Some((rule, (route, way))) = picked else {
        send_range(link, &order, 0..order.len()).await?;
        return Ok(AuroPass::Plain);
    };
    let list = &route.list;
    let (pre, end) = (route.pre, route.pre + route.auro);
    let reach = match way {
        AuroWay::Impossible(why) => {
            crate::say(format_args!("      the Auro lines are not sent: {why}"));
            let back = route.back.filter(|back| !taken(now, back));
            let rest: Vec<&str> = list[..pre]
                .iter()
                .chain(&back)
                .chain(&list[end..])
                .copied()
                .collect();
            send_range(link, &rest, 0..rest.len()).await?;
            return Ok(AuroPass::Refused {
                why,
                lines: route.auro_owned(),
            });
        }
        AuroWay::SavedMode(line) | AuroWay::Detour(line) => Some(line),
        AuroWay::AlreadyIn => None,
    };
    // All lines in one list, so that [`send_range`] sees the lines that follow each line: the
    // lines before the Auro lines, the line of the way, the Auro lines, the saved sound mode line
    // that goes back, and the rest.
    let mut all: Vec<&str> = Vec::with_capacity(list.len() + 2);
    all.extend_from_slice(&list[..pre]);
    all.extend(reach);
    let auro = all.len();
    all.extend_from_slice(&list[pre..end]);
    let back_at = all.len();
    all.extend(route.back);
    let rest = all.len();
    all.extend_from_slice(&list[end..]);
    send_range(link, &all, 0..pre).await?;
    let sent = async {
        send_range(link, &all, pre..auro).await?;
        if !link.reports_allowed(rule, AURO_WAIT).await {
            crate::say(
                "      the receiver did not report an Auro sound mode: the Auro lines are not sent",
            );
            return Ok(AuroPass::NotReported(route.auro_owned()));
        }
        link.pause(AURO_SETTLE).await;
        send_range(link, &all, auro..back_at).await?;
        read_in_auro(link, queries, rule, &all[auro..back_at]).await
    }
    .await;
    let Some(back) = route.back else {
        let sent = sent?;
        send_range(link, &all, rest..all.len()).await?;
        return Ok(sent);
    };
    // The receiver must not stay in the Auro mode: the saved sound mode goes back also after an
    // error.
    let not_back = |e: Fail| format!("The saved sound mode {back} was not sent back: {}", e.msg);
    match sent {
        Ok(sent) => {
            send_range(link, &all, back_at..rest)
                .await
                .map_err(|e| Fail::new(not_back(e)))?;
            send_range(link, &all, rest..all.len()).await?;
            Ok(sent)
        }
        // No line follows the saved sound mode here: no wait after it.
        Err(e) => match send_range(link, &all[..rest], back_at..rest).await {
            Ok(()) => Err(e),
            Err(back_e) => Err(Fail::new(format!("{}. {}", e.msg, not_back(back_e)))),
        },
    }
}

/// The wait after the receiver reports an Auro sound mode, before [`send`] sends the Auro lines.
const AURO_SETTLE: Duration = Duration::from_millis(500);

/// After 1 s, read the queries of the lines of `sent` that `rule` blocks (the Auro lines), in an
/// Auro sound mode: [`AuroPass::Read`].
async fn read_in_auro(
    link: &impl Link,
    queries: &Queries,
    rule: &BlockRule,
    sent: &[&str],
) -> Result<AuroPass, Fail> {
    // The receiver needs time to take the settings.
    link.pause(Duration::from_secs(1)).await;
    let part = queries.select(|q| {
        sent.iter()
            .any(|line| blocked_by(rule, line) && queries.query_of(line) == Some(q))
    });
    let lines = link.read_lines(&part).await?;
    Ok(AuroPass::Read {
        asked: part.asked.into_owned(),
        lines,
    })
}

/// The detour of [`send_order`] for the sound mode rule in `order`: the place of its allow line
/// `allow_line`, and the place of the saved sound mode line after the lines that the rule
/// blocks. `None` if `order` has no such detour.
fn sound_detour(order: &[&str], allow_line: &str) -> Option<(usize, usize)> {
    let start = order.iter().position(|line| *line == allow_line)?;
    let back = start
        + 1
        + order[start + 1..]
            .iter()
            .position(|line| sets(Query::SoundMode, line))?;
    Some((start, back))
}

/// The rule of `allow` with the setting `by` sound mode, and its allow line (Auro-3D).
fn sound_mode_rule(allow: &AllowLines) -> Option<&(&'static BlockRule, String)> {
    allow.iter().find(|(rule, _)| rule.by == Query::SoundMode)
}

/// Why [`send`] may not make a sound mode detour that ends with the saved sound mode line `back`.
/// `None` if it may: the library can select `back` (see [`command_of`]), and the volume is known
/// and at or below [`checks::MAX_VOLUME`]. An Auro sound mode can use more speakers.
async fn detour_refused(link: &impl Link, back: &str) -> Option<String> {
    if command_of(back).is_none() {
        return Some(format!(
            "the library cannot select the saved sound mode {back}"
        ));
    }
    match link.volume().await {
        Ok(volume) if volume <= checks::MAX_VOLUME => None,
        Ok(volume) => Some(format!(
            "the volume {volume} is above the limit {}",
            checks::MAX_VOLUME
        )),
        Err(e) => Some(format!("the volume is not known: {}", e.msg)),
    }
}

/// The command that sends a saved line. A sound mode line selects the group of its raw sound mode
/// (see [`SoundModeGroup::from_raw`] and [`SoundModeGroup::select_code`]): the raw name that the
/// receiver reports is not a command. Every other line is sent as it is. `None` for a sound mode
/// that the library cannot select.
fn command_of(line: &str) -> Option<Command<'_>> {
    match line.strip_prefix(SOUND_MODE) {
        Some(raw) if sets(Query::SoundMode, line) => SoundModeGroup::from_raw(raw)?
            .select_code()
            .map(Command::SelectSoundMode),
        _ => Some(Command::Raw(line)),
    }
}

/// Send the lines of `order` in `range`, see [`command_of`]. A sound mode that the library cannot
/// select is not sent, and neither is a line that [`Link::stop`] gives a reason for. Waits
/// [`SLOW_WAIT`] after a line of [`changes_sound`] when more lines of `order` follow, and 1 s after
/// a Dirac line when a line follows that the Dirac filter blocks, directly or through nested rules
/// (see [`blocks`]). The lines that follow can be outside `range`: a caller that sends a list in
/// parts passes the whole list each time.
async fn send_range(
    link: &impl Link,
    order: &[&str],
    range: impl IntoIterator<Item = usize>,
) -> Result<(), Fail> {
    for i in range {
        let line = order[i];
        let Some(command) = command_of(line) else {
            crate::say(format_args!(
                "      {line}: the library cannot select this sound mode, not sent"
            ));
            continue;
        };
        if link.stop(line).await.is_some() {
            continue;
        }
        link.send(command).await?;
        let rest = &order[i + 1..];
        if changes_sound(line) && !rest.is_empty() {
            link.pause(SLOW_WAIT).await;
        }
        // The receiver may ignore the blocked settings while it changes the Dirac filter.
        if sets(Query::DiracFilter, line)
            && rest.iter().any(|line| {
                query_for_command(line).is_some_and(|query| blocks(Query::DiracFilter, query))
            })
        {
            link.pause(Duration::from_secs(1)).await;
        }
    }
    Ok(())
}

/// The line sets a value of the setting `by` of `rule` that lets the blocked settings change, see
/// [`BlockRule::blocks_now`]. False if the library does not know the value.
fn allows(rule: &BlockRule, line: &str) -> bool {
    let Some(message) = Message::parse(line) else {
        return false;
    };
    let mut state = State::new(false);
    state.apply_message(&message);
    rule.blocks_now(&state) == Some(false)
}

/// The lines in the order to send them. The receiver ignores the settings that a rule of
/// [`detour_rules`] blocks while its setting `by` does not have a value that allows them. For
/// each rule of `allow` (see [`allow_lines`]), inner rules first: when a line that the rule blocks
/// (see [`blocked_by`]) comes after the line of `by`, and that line does not allow them (see
/// [`allows`]), the line of `by` is replaced by the allow line, and is sent after the last line
/// that the rule blocks. So an inner setting goes back to its value before an outer one, while the
/// outer allow value is still in place.
///
/// Then a line that selects a Dirac Live filter (see [`selects_filter`]) goes after the last line
/// that changes a speaker setting: a selected filter holds these lines back, see
/// [`subwoofer::line_stop`]. The filter line only moves to a later place, so it stays after the
/// lines that its rule blocks, and an allow line of its rule stays where it is. No rule blocks
/// the filter itself.
fn send_order<'a>(lines: &'a [String], allow: &'a AllowLines) -> Vec<&'a str> {
    let mut order: Vec<&str> = lines.iter().map(String::as_str).collect();
    for (rule, allow) in allow {
        if let Some(last) = order.iter().rposition(|line| blocked_by(rule, line))
            && let Some(i) = order.iter().position(|line| sets(rule.by, line))
            && i < last
            && !allows(rule, order[i])
        {
            let saved = std::mem::replace(&mut order[i], allow);
            order.insert(last + 1, saved);
        }
    }
    if let Some(i) = order.iter().position(|line| selects_filter(line))
        && let Some(last) = order.iter().rposition(|line| changes_speakers(line, ""))
        && i < last
    {
        let filter = order.remove(i);
        order.insert(last, filter);
    }
    order
}

/// The line selects a Dirac Live filter: it sets the filter to another value than off.
fn selects_filter(line: &str) -> bool {
    sets(Query::DiracFilter, line) && line.trim_end() != DIRAC_OFF
}

/// The line that turns the Dirac Live filter off.
const DIRAC_OFF: &str = "PSDIRAC OFF";

/// Starts of the lines of [`changes_sound`]: the source, the input mode, the digital codec, the
/// sound mode and the speaker preset.
const CHANGES_SOUND: &[&str] = &[SOURCE, INPUT_MODE, DIGITAL_CODEC, SOUND_MODE, PRESET];

/// The wait after a line of [`changes_sound`]. [`write()`] also waits this long before its last
/// read when the retry sends such a line or a Dirac line, else 1 s.
const SLOW_WAIT: Duration = Duration::from_secs(2);

/// The receiver needs time for the line, and may reset the sound settings while it applies it:
/// after it, the sound settings must be read again.
fn changes_sound(line: &str) -> bool {
    CHANGES_SOUND.iter().any(|prefix| line.starts_with(prefix))
}

/// If [`write()`] may send a source line that differs from the receiver.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SourceSend {
    /// The caller checked that the saved source and the current source may be selected. [`write()`]
    /// does not check the source of its own first read against the source that the caller checked.
    /// The source line is sent with the mute guard (see [`guard::select_telnet`]). `start` is the
    /// receiver volume before the set back, on the scale of the Remote (dB plus 80), for the unmute
    /// of the guard.
    Allowed { start: f64 },
    /// A source line that differs stops the write: [`Missed::NotSent`].
    Never,
}

/// The saved lines that are not set back, see [`write()`].
#[derive(Debug, PartialEq)]
pub enum Missed {
    /// Lines that were sent, but the receiver did not take.
    Lines {
        /// The lines.
        lines: Vec<String>,
        /// The queries of the last read that had no answer at [`ANSWER_LIMIT`]: a line of such a
        /// query can be taken but not reported.
        late: Vec<&'static str>,
        /// What the Auro passes left.
        auro: AuroEnd,
        /// The lines that were not sent for a Dirac Live rule.
        kept_on: KeptOn,
    },
    /// [`write()`] stopped early because of the source or the speaker preset, for the reason in the
    /// text. Some of these lines may already be sent, but they were not checked.
    NotSent(Vec<String>, &'static str),
    /// [`write()`] stopped because the mute guard of the source line did not unmute
    /// ([`Switched::VolumeStop`]). `simple_commands` handles it as a rise that was not lowered; at
    /// the start of a run the file stays. `why` is the text of the guard.
    GuardStop { lines: Vec<String>, why: String },
}

/// Reasons of [`Missed::NotSent`].
const NOT_START_SOURCE: &str =
    "the start source is not selected, or the receiver did not report a single source";
const SOURCE_NOT_ALLOWED: &str = "the receiver source is not the saved source or is not known, and \
     this set back may not select a source";
const ZONE_NOT_ON: &str = "the source differs or is not known, and the main zone is not on";
const SOURCE_NOT_TAKEN: &str = "the receiver did not take the saved source";
const SOURCE_LEVELS: &str = "the saved source did not pass the mute guard (input levels above 0 \
     dB, not known, or not read), so the source before was selected again";
const GUARD_NOT_STARTED: &str = "the mute guard could not start (mute state or source not known, \
     the mute failed, or the guard holds its mute), so no source was selected. The settings stay \
     changed until the next remote-sim run: it sets them back at its start";
const PRESET_NOT_TAKEN: &str = "the receiver did not take the saved speaker preset";
const SOURCE_LOST: &str = "the receiver lost the saved source again, or did not report it";
const MIXED_SOURCES: &str = "the lines have a marked and an unmarked source line with a code";

impl Missed {
    /// The text of the guard if [`write()`] stopped with [`Missed::GuardStop`].
    pub fn guard_stop(&self) -> Option<&str> {
        match self {
            Self::GuardStop { why, .. } => Some(why),
            _ => None,
        }
    }

    /// Why [`write()`] stopped early, or `None` for [`Missed::Lines`].
    pub fn stopped(&self) -> Option<&str> {
        match self {
            Self::Lines { .. } => None,
            Self::NotSent(_, why) => Some(why),
            Self::GuardStop { why, .. } => Some(why),
        }
    }

    /// Take the sound mode lines out of lines that the receiver did not take. The receiver refuses
    /// a sound mode that does not fit the input signal, so such a line is only a note: it does not
    /// keep [`FILE`]. A sound mode line stays if the receiver stayed in an Auro mode (see
    /// [`AuroEnd::stayed`]). Lines that were not sent are kept.
    fn take_sound_mode(&mut self) -> Vec<String> {
        match self {
            Self::Lines { lines, auro, .. } => {
                if auro.stayed {
                    Vec::new()
                } else {
                    lines
                        .extract_if(.., |line| line.starts_with(SOUND_MODE))
                        .collect()
                }
            }
            Self::NotSent(..) | Self::GuardStop { .. } => Vec::new(),
        }
    }

    /// The [`Notes`]: the sound mode lines taken out (see [`Missed::take_sound_mode`]), the Auro
    /// lines of [`AuroEnd::not_sent`] taken out, and the note of [`Missed::late_note`], with
    /// [`AURO_NOT_REPORTED`] and those lines, the reasons of [`AuroEnd::refused`] and
    /// [`AURO_STAYED`] when they apply. The note is made first, so a late `MS?` is named also when
    /// the only missed line is a sound mode line. The lines of [`KeptOn`] are named in the note
    /// and counted as not sent.
    pub fn take_notes(&mut self) -> Notes {
        let mut note = self.late_note();
        let mut unsent = 0;
        if let Self::Lines { auro, kept_on, .. } = self {
            if let Some(kept) = kept_on.note() {
                unsent += kept_on.lines.len();
                let _ = write!(note, ". {kept}");
            }
            // The Auro lines that were not sent are only named in the note: they do not keep
            // [`FILE`].
            let not_sent = std::mem::take(&mut auro.not_sent);
            if !not_sent.is_empty() {
                unsent += not_sent.len();
                let _ = write!(note, "{AURO_NOT_REPORTED}{not_sent:?}");
            }
            for why in &auro.refused {
                let _ = write!(note, ". The Auro lines were not sent: {why}");
            }
            if auro.stayed {
                note.push_str(AURO_STAYED);
            }
        }
        Notes {
            sound: self.take_sound_mode(),
            unsent,
            note,
        }
    }

    /// A note that names the late queries of [`Missed::Lines`], to add after the missed lines.
    /// Empty if there are no late queries or no missed lines.
    pub fn late_note(&self) -> String {
        match self {
            Self::Lines { lines, late, .. } if !lines.is_empty() && !late.is_empty() => {
                format!(". The receiver gave {}", no_answer(late))
            }
            _ => String::new(),
        }
    }

    /// All lines, sent or not, with the Auro lines of [`AuroEnd::not_sent`] that
    /// [`Missed::take_notes`] did not take.
    pub fn into_lines(self) -> Vec<String> {
        match self {
            Self::Lines {
                mut lines, auro, ..
            } => {
                lines.extend(auro.not_sent);
                lines
            }
            Self::NotSent(lines, _) | Self::GuardStop { lines, .. } => lines,
        }
    }
}

/// Text after a sound mode that the receiver did not take.
pub const SOUND_NOTE: &str = " (the input signal can limit the sound modes)";

/// Start of the note of [`Missed::take_notes`] for [`AuroEnd::not_sent`]. The lines follow.
const AURO_NOT_REPORTED: &str =
    ". The receiver did not report an Auro sound mode, so these Auro lines were not sent: ";

/// What [`Missed::take_notes`] takes out of [`Missed::Lines`].
#[derive(Debug, PartialEq)]
pub struct Notes {
    /// The sound mode lines that are only a note, see [`Missed::take_sound_mode`].
    pub sound: Vec<String>,
    /// The number of Auro lines that were not sent because the receiver did not report an Auro
    /// sound mode (see [`AuroEnd::not_sent`]), and of lines that were not sent for a Dirac Live
    /// rule (see [`KeptOn`]). The note names them. They are not set back.
    pub unsent: usize,
    /// The note to add after the missed lines.
    pub note: String,
}

/// Note of [`Missed::take_notes`] for [`AuroEnd::stayed`].
const AURO_STAYED: &str = ". The receiver stayed in an Auro sound mode";

const SOURCE: &str = "SI";
const SOURCE_QUERY: &str = "SI?";
const INPUT_MODE: &str = "SD";
const DIGITAL_CODEC: &str = "DC";
const SOUND_MODE: &str = "MS";
const PRESET: &str = "SPPR";

/// Start of a line that holds the start source but is never sent.
const MARKED_SOURCE: &str = "#SI";

/// Mark the source lines: [`write()`] never sends them, but sends no other line while another
/// source is selected. Some settings are kept for each source.
pub fn mark_source(lines: &mut [String]) {
    for line in lines.iter_mut().filter(|l| l.starts_with(SOURCE)) {
        line.insert(0, '#');
    }
}

/// The receiver has `line`. A source line counts only if the receiver gave exactly one source: with
/// two, the source changed during the read. Sources are compared with [`same_source_code`]. A
/// source line without a code sets nothing, so it counts as taken.
fn taken(now: &[String], line: &str) -> bool {
    match line.strip_prefix(SOURCE) {
        Some(code) => source_code(code).is_none_or(|code| {
            single_code(now, SOURCE).is_some_and(|now| same_source_code(code, now))
        }),
        None => now.iter().any(|l| l == line),
    }
}

/// The source codes `a` and `b` name the same input, see [`Source::is_same`]: for example `IRADIO`
/// and `IRP`.
fn same_source_code(a: &str, b: &str) -> bool {
    a == b
        || Source::from_name(a)
            .zip(Source::from_name(b))
            .is_some_and(|(a, b)| a.is_same(&b))
}

/// Skip a check that saves the settings when the start source is not known: without it, the
/// settings could be set back on another source.
pub fn ensure_source(lines: &[String]) -> Result<(), Fail> {
    if saved_source(lines).is_none() {
        return Err(Fail::skip(format!(
            "the start source is not known. Read: {lines:?}"
        )));
    }
    Ok(())
}

/// The source of the saved lines. `None` if no line has a source code, or more than one does: the
/// source changed during the read, and none of them is known to be the start source.
pub fn saved_source(lines: &[String]) -> Option<&str> {
    single_code(lines, SOURCE)
}

/// The source code after `SI`, without spaces at the end, like the library reads it. `None` for a
/// blank code.
fn source_code(code: &str) -> Option<&str> {
    Some(code.trim_end()).filter(|code| !code.is_empty())
}

/// The source code of the only line that starts with `prefix`. `None` if there is no such line, or
/// more than one. Lines with a blank code are left out.
fn single_code<'a>(lines: &'a [String], prefix: &str) -> Option<&'a str> {
    let mut codes = lines
        .iter()
        .filter_map(|l| l.strip_prefix(prefix).and_then(source_code));
    match (codes.next(), codes.next()) {
        (Some(code), None) => Some(code),
        _ => None,
    }
}

/// Write the saved lines to [`FILE`].
pub async fn save(lines: &[String]) -> Result<(), Fail> {
    tokio::fs::write(&*FILE, lines.join("\n") + "\n")
        .await
        .map_err(|e| Fail::new(format!("{}: {e}", FILE.display())))
}

/// Skip a check that saves the settings while [`FILE`] still holds the settings of an earlier run:
/// the check would replace them.
pub fn ensure_nothing_left() -> Result<(), Fail> {
    if FILE.exists() {
        return Err(Fail::skip(format!(
            "settings of the last run are not set back. They are in {}",
            FILE.display()
        )));
    }
    Ok(())
}

/// Remove [`FILE`] after all settings are set back.
pub async fn forget() {
    let _ = tokio::fs::remove_file(&*FILE).await;
}

/// Set back the settings of a run that stopped early. Nothing is sent and the file stays if
/// [`file_source`] gives a reason. The file also stays when a setting was not set back. When all
/// was set back but the receiver does not offer the query of a line (see [`not_offered`]), the file
/// keeps only those lines and the marked source, see [`lines_to_keep`]. The volume is read before
/// the write, and after the write a volume above it is lowered (see [`lower_to`]). If that read
/// fails, or the volume is above -40 dB, nothing is sent, nothing is lowered and the file stays
/// (see [`set_back_volume`]). The write itself is not watched: a rise is lowered only after it.
/// The queries come from the lines of the file and the receiver info, see [`Queries::for_lines`].
/// Returns what was done, with the lines of the file that [`load`] leaves out: the lines of
/// [`not_offered`] apart from the lines that are never sent. `None` if there is nothing to set
/// back. Without a connection the lines that are left out are not known.
pub async fn after_early_stop(opt: &Options) -> Option<String> {
    let text = tokio::fs::read_to_string(&*FILE).await.ok()?;
    let oracle = match Oracle::connect(&opt.address).await {
        Ok(oracle) => oracle,
        Err(e) => {
            return Some(format!(
                "settings of the last run not set back: {}. They stay in {}",
                e.msg,
                FILE.display()
            ));
        }
    };
    let queries = Queries::for_lines(&oracle.avr().info(), text.lines().map(str::trim_end));
    let (saved, left_out) = load(&queries, &text);
    let lost = not_offered(&queries, &left_out);
    let result = async {
        // The write or the owner can change the volume, for example with a speaker preset. In
        // standby nothing is sent (see `file_source`), so the volume is not asked then.
        let start = if oracle.main_on() {
            oracle.fresh_volume().await
        } else {
            Err(Fail::new("the main zone is not on"))
        };
        let known = start.as_ref().ok().copied();
        let source = match file_source(&oracle, opt, saved.lines(), known).await {
            Ok(source) => source,
            Err(mut why) => {
                // The reason of a failed volume read, for the owner.
                if let Err(e) = start
                    && why == VOLUME_NOT_KNOWN
                {
                    let _ = write!(why, " ({})", e.msg);
                }
                oracle.close().await;
                return Ok(Err(why));
            }
        };
        let missed = write(oracle.avr(), &saved, source).await;
        // `file_source` gives a reason without a volume at or below the limit.
        let limit = known.map_or(checks::MAX_VOLUME, |s| s.min(checks::MAX_VOLUME));
        let volume = lower_to(&oracle, limit).await;
        oracle.close().await;
        match missed {
            Ok(missed) => Ok(Ok((missed, volume))),
            Err(e) => Err(Fail::new(e.msg + &volume)),
        }
    }
    .await;
    let mut note = match result {
        Ok(Ok((ref missed, ref volume))) if let Some(why) = missed.stopped() => {
            let muted = if missed.guard_stop().is_some() {
                ". The mute guard holds its mute (the receiver can be muted): unmute it by hand"
            } else {
                ""
            };
            format!(
                "settings of the last run not set back, the set back stopped: {why}. They stay in {}{volume}{muted}",
                FILE.display()
            )
        }
        Ok(Ok((mut missed, volume))) => {
            let Notes {
                sound,
                unsent,
                note: late,
            } = missed.take_notes();
            let mut missed = missed.into_lines();
            if !missed.is_empty() {
                // The file stays: the next run tries again.
                missed.extend(sound);
                missed.sort_by_cached_key(|line| queries.position(line));
                format!(
                    "settings of the last run set back, not taken: {missed:?}{late}. They stay in {}{volume}",
                    FILE.display()
                )
            } else {
                let set = saved.sent_count().saturating_sub(sound.len() + unsent);
                let mut note = if sound.is_empty() {
                    format!("{set} settings of the last run set back{late}{volume}")
                } else {
                    format!(
                        "{set} settings of the last run set back, sound mode not taken: {sound:?}{SOUND_NOTE}{late}{volume}"
                    )
                };
                // A setting that this receiver info does not offer is kept for a later run.
                match lines_to_keep(saved.lines(), &lost) {
                    None => forget().await,
                    Some(kept) => match save(&kept).await {
                        Ok(()) => {
                            let _ = write!(
                                note,
                                ". Only the lines that this receiver does not offer now and the \
                                 marked source stay in {}. If the receiver will not offer these \
                                 settings again, remove the file by hand",
                                FILE.display()
                            );
                        }
                        Err(e) => {
                            let _ = write!(
                                note,
                                ". The file could not be written with only the lines that this \
                                 receiver does not offer now: {}. Check {}",
                                e.msg,
                                FILE.display()
                            );
                        }
                    },
                }
                note
            }
        }
        Ok(Err(why)) => format!(
            "settings of the last run not set back: {why}. They stay in {}",
            FILE.display()
        ),
        Err(e) => format!(
            "settings of the last run not set back: {}. They stay in {}",
            e.msg,
            FILE.display()
        ),
    };
    if !lost.is_empty() {
        let _ = write!(
            note,
            ". Lines that this receiver does not offer now, not sent: {lost:?}"
        );
    }
    let never: Vec<&str> = left_out
        .iter()
        .map(String::as_str)
        .filter(|line| !lost.contains(line))
        .collect();
    if !never.is_empty() {
        let _ = write!(note, ". Lines of the file that are never sent: {never:?}");
    }
    Some(note)
}

// `lower_to` sends the limit with `Volume::from_db_above_min_rounded`: a limit with a whole or a
// half dB value is sent exactly. A volume that the receiver reports is in half dB steps.
const _: () = assert!((checks::MAX_VOLUME * 2.0) as i64 as f64 == checks::MAX_VOLUME * 2.0);

/// Lower the volume of the main zone to [`checks::MAX_VOLUME`] if the receiver has a higher one,
/// see [`lower_to`].
pub async fn cap_volume(oracle: &Oracle) -> String {
    lower_to(oracle, checks::MAX_VOLUME).await
}

/// Lower the volume of the main zone to `limit` if the receiver has a higher one. Nothing is sent
/// if the volume is not above `limit`. The volume is read just before the send: a volume that
/// someone lowers in that short time can be set to `limit`. Returns a note that starts with `. `,
/// or an empty text only if the volume is known and not above the limit.
async fn lower_to(oracle: &Oracle, limit: f64) -> String {
    let volume = match oracle.fresh_volume().await {
        Ok(v) if v <= limit => return String::new(),
        Ok(v) => v,
        Err(e) => return format!(". The volume is not known: {}", e.msg),
    };
    // The scale of the Remote is dB plus 80.
    let Some(target) = Volume::from_db_above_min_rounded(limit as f32) else {
        return format!(". The volume {volume} is above the limit {limit}, not lowered");
    };
    if let Err(e) = oracle
        .avr()
        .telnet_send(Zone::Main, Command::SetVolume(target))
        .await
    {
        return format!(". The volume {volume} is above the limit {limit}, not lowered: {e}");
    }
    match oracle.fresh_volume().await {
        Ok(after) if after <= limit => {
            format!(". The volume {volume} was above the limit {limit}, it was lowered to {after}")
        }
        Ok(after) => format!(
            ". The volume {volume} is above the limit {limit}, it is {after} after the lowering"
        ),
        Err(e) => format!(
            ". The volume {volume} was above the limit {limit}, it was lowered, but the volume after it is not known: {}",
            e.msg
        ),
    }
}

/// The lines of the text of [`FILE`] that [`write()`] may get, with `queries` (see
/// [`Queries::for_lines`]), and the lines that are left out. A line is kept if
/// [`Queries::is_saved`] takes it, or if it is a source line. `#` marks only a source line. Like
/// [`read`], spaces at the end of a line are removed. A source line with a blank code is kept, so
/// that a file with only a blank source line is refused. All source lines are kept, so that a file
/// with two source codes is refused. Of the other lines, only the first answer of each kind (see
/// [`Queries::answer_kind`]) is kept. A line that is left out counts as the answer of its kind too
/// if [`Queries::is_saved`] takes it without a `#` before it, so a later line of that kind is left
/// out. A line that sets no value, such as `MSQUICK1`, does not count. An All Zone Stereo line
/// other than `MNZST OFF` is left out, see [`all_zone_stereo_ok`], and so is a sleep timer that
/// counts down, see [`sleep_counts`]. Blank lines are not returned. The kept lines are sorted as
/// [`read`] sorts them, by the place of their query, with the marked source lines first. The sort
/// is stable.
fn load<'q>(queries: &'q Queries, text: &str) -> (Saved<'q>, Vec<String>) {
    let mut kept: Vec<String> = Vec::new();
    let mut left_out = Vec::new();
    // The kinds of the value lines before, kept or left out.
    let mut seen: Vec<(usize, &str)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let after_mark = line.strip_prefix('#');
        let unmarked = after_mark.unwrap_or(line);
        if unmarked.starts_with(SOURCE) {
            kept.push(line.to_owned());
            continue;
        }
        let kind = queries.answer_kind(unmarked);
        let first = match kind {
            Some(_) if !queries.is_saved(unmarked) => true,
            Some(kind) if seen.contains(&kind) => false,
            Some(kind) => {
                seen.push(kind);
                true
            }
            None => true,
        };
        if first && after_mark.is_none() && queries.sendable(line) {
            kept.push(line.to_owned());
        } else {
            left_out.push(line.to_owned());
        }
    }
    kept.sort_by_cached_key(|line| (!line.starts_with(MARKED_SOURCE), queries.position(line)));
    (Saved::new(queries, kept), left_out)
}

/// The lines of `left_out` (see [`load`]) that set a setting, but whose query is not in
/// `queries`: the library has a query for the line that [`may_save`] allows, but this receiver
/// does not offer it (see [`Info::offers`]) or its brand has no text for it. The receiver info can
/// differ from the run that saved the line, so [`after_early_stop`] keeps them, see
/// [`lines_to_keep`]. Lines that start with `#` are never sent, so they are not returned. Lines
/// with no library query, or with the volume, the mute or the quick select, are not returned
/// either.
fn not_offered<'l>(queries: &Queries, left_out: &'l [String]) -> Vec<&'l str> {
    left_out
        .iter()
        .map(String::as_str)
        .filter(|line| {
            !line.starts_with('#')
                && queries.position(line).is_none()
                && query_for_command(line).is_some_and(may_save)
        })
        .collect()
}

/// The lines that [`FILE`] keeps after all sendable `lines` were set back, with the lines `lost`
/// of [`not_offered`]: the source lines, marked (see [`mark_source`]), then `lost`. A later run
/// then sends only the lost lines, and only while the saved source is selected. `None` if `lost`
/// is empty: then nothing is kept and the file is removed.
fn lines_to_keep(lines: &[String], lost: &[&str]) -> Option<Vec<String>> {
    if lost.is_empty() {
        return None;
    }
    let mut kept: Vec<String> = lines
        .iter()
        .filter(|line| line.starts_with(SOURCE) || line.starts_with(MARKED_SOURCE))
        .cloned()
        .collect();
    mark_source(&mut kept);
    kept.extend(lost.iter().map(|line| (*line).to_owned()));
    Some(kept)
}

/// The line is a sleep timer that counts down. Its value goes down each minute, so an old value
/// would set a longer time: it is not saved and not sent.
pub fn sleep_counts(line: &str) -> bool {
    line.starts_with("SLP") && line != "SLPOFF"
}

/// The line is not an All Zone Stereo line, or it is exactly `MNZST OFF`. All Zone Stereo can
/// switch on other zones, so no other spelling is sent.
fn all_zone_stereo_ok(line: &str) -> bool {
    !line.starts_with("MNZST") || line == "MNZST OFF"
}

/// What [`write()`] may do with the source of the file `lines`, or why nothing is sent. The source
/// lines must pass [`source_lines_refused`]. A marked source (see [`mark_source`]) is never set
/// back. Some settings are kept for each source, so without the saved source no setting is sent.
/// Nothing is sent while the main zone is not on: a receiver in standby answers few queries.
/// [`SourceSend::Allowed`] only if the saved source is not the source now and may be set back. If
/// it is the source now, [`SourceSend::Never`]: the source rule is not checked, so [`write()`]
/// sends no source line if the source changes before it. `start` is the receiver volume before the
/// set back, on the scale of the Remote (dB plus 80). It is the limit of the lowering after the
/// write and the start volume of the mute guard: nothing is sent if [`set_back_volume`] gives a
/// reason for it.
async fn file_source(
    oracle: &Oracle,
    opt: &Options,
    lines: &[String],
    start: Option<f64>,
) -> Result<SourceSend, String> {
    let state = oracle.state();
    let on = state.zone(Zone::Main).power == Some(Power::On);
    match file_source_plan(lines, on, start, |source| state.main_source_is(source))? {
        FileSource::Never => Ok(SourceSend::Never),
        FileSource::SetBack { saved, start } => {
            match checks::source_set_back(oracle, opt, &saved).await {
                Some(why) => Err(why),
                None => Ok(SourceSend::Allowed { start }),
            }
        }
    }
}

/// What [`file_source_plan`] found for the source of the file.
enum FileSource {
    /// The saved source is the source now: [`SourceSend::Never`].
    Never,
    /// The source `saved` is not the source now. If it may be set back, [`SourceSend::Allowed`]
    /// with `start`.
    SetBack { saved: Source, start: f64 },
}

/// The part of [`file_source`] that asks the receiver nothing. `on` is true if the main zone is
/// on, `start` is the receiver volume before the set back, and `is_now` says if a source is the
/// source of the main zone now. The volume rule comes before the source: without a start volume
/// at or below the limit nothing is sent, also if the saved source is the source now or the
/// source is marked.
fn file_source_plan(
    lines: &[String],
    on: bool,
    start: Option<f64>,
    is_now: impl Fn(&Source) -> bool,
) -> Result<FileSource, String> {
    if let Some(why) = source_lines_refused(lines) {
        return Err(why.to_owned());
    }
    if !on {
        return Err("the main zone is not on".to_owned());
    }
    let start = match set_back_volume(start) {
        Ok(start) => start,
        Err(why) => return Err(why.to_owned()),
    };
    if lines.iter().any(|l| l.starts_with(MARKED_SOURCE)) {
        return match single_code(lines, MARKED_SOURCE) {
            Some(code) if Source::from_name(code).is_some_and(|s| is_now(&s)) => {
                Ok(FileSource::Never)
            }
            Some(code) => Err(format!(
                "the start source {code} is not selected, and this file does not set it back"
            )),
            None => Err("no single saved source".to_owned()),
        };
    }
    match saved_source(lines).and_then(Source::from_name) {
        Some(saved) if is_now(&saved) => Ok(FileSource::Never),
        None => Err("no single saved source".to_owned()),
        Some(saved) => Ok(FileSource::SetBack { saved, start }),
    }
}

/// Why [`after_early_stop`] sends nothing: the volume before the set back is not known.
const VOLUME_NOT_KNOWN: &str = "the volume before the set back is not known, so nothing is sent";
/// Why [`after_early_stop`] sends nothing: the volume before the set back is above the limit.
const VOLUME_TOO_HIGH: &str = "the volume before the set back is above -40 dB, so nothing is sent";

/// The volume `start` before the set back of [`FILE`], on the scale of the Remote (dB plus 80),
/// if the set back may send at it: it is known and at or below [`checks::MAX_VOLUME`]. Else why
/// nothing is sent. A setting can make the sound louder, and a rise can be seen and lowered only
/// from a known volume.
fn set_back_volume(start: Option<f64>) -> Result<f64, &'static str> {
    match start {
        None => Err(VOLUME_NOT_KNOWN),
        Some(start) if start <= checks::MAX_VOLUME => Ok(start),
        Some(_) => Err(VOLUME_TOO_HIGH),
    }
}

/// Why the source lines of the file `lines` are refused, or `None`. A file without a source line
/// is refused: the settings could go to another source. A file with a marked source line and an
/// unmarked source line with a code, see [`mixed_sources`], is refused too.
fn source_lines_refused(lines: &[String]) -> Option<&'static str> {
    if !lines
        .iter()
        .any(|l| l.starts_with(SOURCE) || l.starts_with(MARKED_SOURCE))
    {
        return Some("the file has no source line, so the settings could go to another source");
    }
    mixed_sources(lines).then_some(
        "the file has a marked and an unmarked source line, and the unmarked one would be sent",
    )
}

/// The lines have a marked source line and also an unmarked source line with a code. [`write()`]
/// would send the unmarked line and select another source than the marked one.
fn mixed_sources(lines: &[String]) -> bool {
    lines.iter().any(|l| l.starts_with(MARKED_SOURCE))
        && lines
            .iter()
            .any(|l| l.strip_prefix(SOURCE).and_then(source_code).is_some())
}

/// Info of a receiver of the brand `brand` with the communication API `version` and three zones,
/// for tests. Its device information lists the features `features`. With `None` the device
/// information has no feature list, so all features count as present.
#[cfg(test)]
pub fn test_info(
    brand: Brand,
    version: &str,
    features: Option<denon_marantz::DeviceFeatures>,
) -> Info {
    let mut info = Info::new("receiver", denon_marantz::ReceiverType::AvrX2016, 8080);
    info.type_proof = denon_marantz::TypeProof::Read;
    info.brand = brand;
    info.comm_api_version = Some(version.into());
    info.dirac_live = true;
    info.features = features;
    info.set_zone_count(Some(3));
    info
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn owned(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|l| (*l).to_owned()).collect()
    }

    /// The lines `lines` with [`HEAD_QUERIES`].
    fn saved(lines: &[&str]) -> Saved<'static> {
        Saved::new(&HEAD_QUERIES, owned(lines))
    }

    /// A current Denon receiver. The device information has no feature list, so all features count
    /// as present.
    fn current() -> Info {
        test_info(Brand::Denon, "0301", None)
    }

    fn position(line: &str) -> Option<usize> {
        HEAD_QUERIES.position(line)
    }

    fn is_saved(line: &str) -> bool {
        HEAD_QUERIES.is_saved(line)
    }

    fn changed_values(lines: &[String]) -> Vec<(&str, &str)> {
        super::changed_values(&HEAD_QUERIES, lines)
    }

    /// The kept and the left out lines of [`super::load`] with [`HEAD_QUERIES`].
    fn load(text: &str) -> (Vec<String>, Vec<String>) {
        let (saved, left_out) = super::load(&HEAD_QUERIES, text);
        (saved.lines, left_out)
    }

    #[test]
    fn a_read_without_the_marked_start_source_stops_the_write() {
        let start = Some("CD");
        assert!(!not_start_source(false, None, &owned(&["SITV"])));
        assert!(!not_start_source(
            true,
            start,
            &owned(&["SICD", "MSSTEREO"])
        ));
        assert!(not_start_source(true, start, &owned(&["SITV"])));
        assert!(not_start_source(true, start, &owned(&["MSSTEREO"])));
        assert!(not_start_source(true, start, &owned(&["SICD", "SITV"])));
        assert!(not_start_source(true, None, &owned(&["SICD"])));
    }

    #[test]
    fn the_last_read_asks_for_the_source_when_the_lines_hold_one() {
        let q = &HEAD_QUERIES;
        let whole = q.whole();
        let missed = owned(&["PSRSTR OFF", "PSDIRAC OFF"]);
        let asked = |part: Part<'_>| part.asked.into_owned();
        let order = |texts: &[&str]| asked(q.only(texts));
        let dirac = [
            "PSRSTR ?",
            "PSDIRAC ?",
            "PSMULTEQ: ?",
            "PSDYNEQ ?",
            "PSREFLEV ?",
            "PSDYNVOL ?",
            "PSTONE CTRL ?",
            "PSBAS ?",
            "PSTRE ?",
        ];
        assert_eq!(asked(retry_queries(&whole, &missed, false)), order(&dirac));
        assert_eq!(
            asked(retry_queries(&whole, &missed, true)),
            order(&[&dirac[..], &["SI?"]].concat())
        );
        let source_and_preset = q.only(&["SI?", "SPPR ?"]);
        let preset = owned(&["SPPR 1"]);
        assert_eq!(
            asked(retry_queries(&source_and_preset, &preset, true)),
            ["SI?", "SPPR ?"]
        );
        let sound = ["MSSTEREO".to_owned()];
        assert_eq!(
            asked(retry_queries(&source_and_preset, &sound, false)),
            ["SI?", "MS?", "SPPR ?"],
            "a sound mode can change the other settings"
        );
        let with_input = Queries::for_commands(&current(), ["SDHDMI"]);
        let input_and_sound = with_input.only(&["SD?", "MS?"]);
        assert_eq!(
            asked(retry_queries(&input_and_sound, &owned(&["SDHDMI"]), false)),
            ["SD?", "MS?"],
            "an input mode can change the sound mode"
        );
        assert_eq!(
            asked(retry_queries(&q.only(&["PSRSTR ?"]), &missed, false)),
            order(&dirac),
            "the Dirac dependent values are asked even when the earlier reads did not ask them"
        );
    }

    #[test]
    fn a_guard_stop_keeps_the_lines_and_the_reason() {
        let lines = || vec!["SIBD".to_owned(), "MSDOLBY AUDIO-DSUR".to_owned()];
        let why = "the volume -30 dB is above -40 dB, the guard did not unmute";
        let mut stop = Missed::GuardStop {
            lines: lines(),
            why: why.to_owned(),
        };
        assert_eq!(stop.guard_stop(), Some(why));
        assert_eq!(stop.stopped(), Some(why));
        assert!(stop.late_note().is_empty());
        assert!(stop.take_sound_mode().is_empty());
        assert_eq!(stop.into_lines(), lines());
        let not_sent = Missed::NotSent(lines(), SOURCE_LOST);
        assert_eq!(not_sent.guard_stop(), None);
        assert_eq!(not_sent.stopped(), Some(SOURCE_LOST));
        let missed = Missed::Lines {
            lines: lines(),
            late: Vec::new(),
            auro: AuroEnd::default(),
            kept_on: KeptOn::default(),
        };
        assert_eq!(missed.guard_stop(), None);
        assert_eq!(missed.stopped(), None);
    }

    #[test]
    fn sound_mode_lines_are_taken_out_only_after_a_send() {
        let lines = || vec!["MSDOLBY AUDIO-DSUR".to_owned(), "PSRSTR OFF".to_owned()];
        let mut missed = Missed::Lines {
            lines: lines(),
            late: vec!["PSRSTR ?"],
            auro: AuroEnd::default(),
            kept_on: KeptOn::default(),
        };
        assert_eq!(missed.take_sound_mode(), ["MSDOLBY AUDIO-DSUR"]);
        assert!(missed.take_sound_mode().is_empty());
        assert_eq!(
            missed.late_note(),
            ". The receiver gave no answer within 15 s to [\"PSRSTR ?\"]"
        );
        assert_eq!(missed.into_lines(), ["PSRSTR OFF"]);
        let mut not_sent = Missed::NotSent(lines(), SOURCE_LOST);
        assert!(not_sent.late_note().is_empty());
        assert!(not_sent.take_sound_mode().is_empty());
        assert_eq!(not_sent.into_lines(), lines());
        let nothing_missed = Missed::Lines {
            lines: Vec::new(),
            late: vec!["MS?"],
            auro: AuroEnd::default(),
            kept_on: KeptOn::default(),
        };
        assert!(nothing_missed.late_note().is_empty());
    }

    #[test]
    fn a_late_sound_mode_query_is_named() {
        let mut missed = Missed::Lines {
            lines: vec!["MSSTEREO".to_owned()],
            late: vec!["MS?"],
            auro: AuroEnd::default(),
            kept_on: KeptOn::default(),
        };
        let Notes {
            sound, note: late, ..
        } = missed.take_notes();
        assert_eq!(sound, ["MSSTEREO"]);
        assert_eq!(
            late,
            ". The receiver gave no answer within 15 s to [\"MS?\"]"
        );
        assert!(missed.into_lines().is_empty());
    }

    #[test]
    fn the_lines_that_were_not_sent_are_named_and_counted() {
        let mut kept = KeptOn::default();
        assert_eq!(kept.note(), None);
        // A line without a reason is not held.
        assert_eq!(kept.decide("PSRSTR OFF", None), None);
        assert!(!kept.holds("PSRSTR OFF"));
        assert_eq!(
            kept.decide("PSSWR OFF", Some(subwoofer::HAS_FILTER)),
            Some(subwoofer::HAS_FILTER)
        );
        kept.decide("CVFL 50", Some(subwoofer::FILTER_NOT_KNOWN));
        kept.decide("PSSWL 50", Some(subwoofer::FILTER_ACTIVE));
        // The last answer counts: a new reason, or the line is sent.
        kept.decide("CVFL 50", Some(subwoofer::FILTER_ACTIVE));
        kept.decide("PSSWL 50", None);
        assert!(kept.holds("PSSWR OFF") && kept.holds("CVFL 50") && !kept.holds("PSSWL 50"));
        let note = kept.note().expect("a note");
        assert_eq!(
            note,
            format!(
                "Not sent because of the Dirac Live filters: PSSWR OFF ({}), CVFL 50 ({})",
                subwoofer::HAS_FILTER,
                subwoofer::FILTER_ACTIVE
            )
        );
        // The note is in the result, and the lines count as not sent, with the Auro lines.
        let mut missed = Missed::Lines {
            lines: Vec::new(),
            late: Vec::new(),
            auro: AuroEnd {
                not_sent: vec!["PSAUROPR MED".to_owned()],
                ..AuroEnd::default()
            },
            kept_on: kept,
        };
        let Notes { unsent, note, .. } = missed.take_notes();
        assert_eq!(unsent, 3);
        assert!(note.contains("PSSWR OFF") && note.contains(subwoofer::HAS_FILTER));
        assert!(note.contains("PSAUROPR MED"));
        assert!(missed.into_lines().is_empty());
    }

    #[test]
    fn a_source_line_in_the_last_read_stops_the_write() {
        let lines = vec!["SITV".to_owned(), "PSRSTR OFF".to_owned()];
        let missed = vec!["PSRSTR OFF".to_owned()];
        assert_eq!(
            source_lost(
                &lines,
                missed.clone(),
                vec!["PSRSTR ?"],
                AuroEnd::default(),
                KeptOn::default()
            ),
            Missed::Lines {
                lines: missed,
                late: vec!["PSRSTR ?"],
                auro: AuroEnd::default(),
                kept_on: KeptOn::default(),
            }
        );
        assert_eq!(
            source_lost(
                &lines,
                Vec::new(),
                Vec::new(),
                AuroEnd::default(),
                KeptOn::default()
            ),
            Missed::Lines {
                lines: Vec::new(),
                late: Vec::new(),
                auro: AuroEnd::default(),
                kept_on: KeptOn::default(),
            }
        );
        assert_eq!(
            source_lost(
                &lines,
                vec!["SITV".to_owned()],
                vec!["SI?"],
                AuroEnd::default(),
                KeptOn::default()
            ),
            Missed::NotSent(lines.clone(), SOURCE_LOST)
        );
    }

    #[test]
    fn the_write_asks_the_queries_of_its_lines() {
        let q = &HEAD_QUERIES;
        let lines = owned(&["PSRSTR OFF", "MSSTEREO", "PSRSTR ON"]);
        assert_eq!(
            write_queries(q, &lines, false).asked,
            q.only(&["MS?", "PSRSTR ?"]).asked
        );
        assert_eq!(
            write_queries(q, &lines, true).asked,
            q.only(&["SI?", "MS?", "PSRSTR ?"]).asked
        );
        assert!(write_queries(q, &[], false).asked.is_empty());
        assert_eq!(*q.whole().asked, *HEAD);
        assert_eq!(*q.only(&["SLP?", "SI?"]).asked, ["SI?", "SLP?"]);
    }

    #[test]
    #[should_panic(expected = "is not a part of the queries")]
    fn only_takes_queries_of_the_list() {
        let _ = HEAD_QUERIES.only(&["PW?"]);
    }

    #[test]
    fn any_of_leaves_out_a_query_that_is_not_in_the_list() {
        let part = HEAD_QUERIES.any_of(&["PW?", "SI?"]);
        assert_eq!(["SI?"], part.asked[..]);
    }

    #[test]
    fn the_input_mode_and_the_digital_codec_change_the_sound() {
        for line in ["SITV", "SDHDMI", "DCAUTO", "MSSTEREO", "SPPR 1"] {
            assert!(changes_sound(line), "{line}");
        }
        for line in ["PSRSTR OFF", "PSDIRAC OFF", "DIM OFF"] {
            assert!(!changes_sound(line), "{line}");
        }
    }

    #[test]
    fn a_dc_command_alone_goes_early_without_the_input_mode() {
        let q = Queries::for_commands(&current(), ["DCAUTO"]);
        assert_eq!(q.all()[..3], ["SI?", "DC?", "MS?"]);
        assert!(!q.all().contains(&"SD?"));
    }

    #[test]
    fn answers_are_kept_in_the_order_of_the_queries() {
        let mut lines = vec!["PSBAS 50", "MSSTEREO", "PSTONE CTRL ON", "CVFL 50"];
        lines.sort_by_cached_key(|l| position(l));
        assert_eq!(
            vec!["MSSTEREO", "PSTONE CTRL ON", "PSBAS 50", "CVFL 50"],
            lines
        );
    }

    #[test]
    fn only_one_saved_source_is_used() {
        let lines = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(Some("TV"), saved_source(&lines(&["SITV", "MSSTEREO"])));
        assert_eq!(None, saved_source(&lines(&["MSSTEREO"])));
        assert_eq!(
            None,
            saved_source(&lines(&["SITV", "SIBD"])),
            "changed during the read"
        );
        let mut marked = lines(&["SIBD", "MSSTEREO"]);
        mark_source(&mut marked);
        assert_eq!(lines(&["#SIBD", "MSSTEREO"]), marked);
        assert_eq!(None, saved_source(&marked), "never sent");
        assert_eq!(Some("BD"), single_code(&marked, MARKED_SOURCE));
        assert!(ensure_source(&lines(&["SITV"])).is_ok());
        assert!(ensure_source(&marked).is_err(), "marked");
        assert!(ensure_source(&lines(&["SITV", "SIBD"])).is_err());
        let two = lines(&["SITV", "SIBD", "MSSTEREO"]);
        assert!(!taken(&two, "SITV"), "changed during the read");
        assert!(taken(&two, "MSSTEREO"));
        assert!(taken(&lines(&["SITV"]), "SITV"));
    }

    #[test]
    fn source_codes_are_trimmed_and_blank_codes_are_ignored() {
        let lines = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(Some("TV"), saved_source(&lines(&["SITV  ", "MSSTEREO"])));
        assert_eq!(Some("TV"), saved_source(&lines(&["SITV", "SI", "SI  "])));
        assert_eq!(None, saved_source(&lines(&["SI", "MSSTEREO"])));
        assert_eq!(None, saved_source(&lines(&["SI "])));
        assert_eq!(
            Some("BD"),
            single_code(&lines(&["#SIBD ", "#SI"]), MARKED_SOURCE)
        );
        assert!(taken(&lines(&["SITV "]), "SITV"));
        assert!(taken(&lines(&["SITV"]), "SITV "));
        assert!(taken(&lines(&["SITV", "SI"]), "SITV"), "blank code");
        assert!(taken(&lines(&["SIBD"]), "SI "), "sets nothing");
        assert!(!taken(&lines(&["SIBD"]), "SITV "));
        assert!(!is_saved("SI"));
        assert!(!is_saved("SI  "));
        assert!(is_saved("SITV"));
    }

    #[test]
    fn a_marked_and_an_unmarked_source_are_mixed() {
        let lines = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(mixed_sources(&lines(&["#SIBD", "SITV", "MSSTEREO"])));
        assert!(mixed_sources(&lines(&["SITV", "#SI"])), "blank marked code");
        assert!(!mixed_sources(&lines(&["#SIBD", "SI"])), "blank code");
        assert!(!mixed_sources(&lines(&["#SIBD", "MSSTEREO"])));
        assert!(!mixed_sources(&lines(&["SITV", "MSSTEREO"])));
        assert!(!mixed_sources(&[]));
    }

    #[test]
    fn lines_of_the_file_are_trimmed_on_load() {
        let (kept, left_out) = load("SITV  \n#SIBD \nSI \nMSSTEREO \nPSDEL 000 \nMSDOLBY \n");
        assert_eq!(vec!["#SIBD", "SITV", "SI", "MSSTEREO", "PSDEL 000"], kept);
        assert_eq!(vec!["MSDOLBY"], left_out, "second answer");
        let (kept, left_out) = load("");
        assert!(kept.is_empty() && left_out.is_empty());
    }

    #[test]
    fn lines_of_the_file_that_set_no_saved_value_are_left_out() {
        let (kept, left_out) =
            load("SITV\nMV80\nPWON\n\n  \nCVEND\nMSQUICK1\n#MSSTEREO\n##SIBD\nPSBAS 50\n#SI\n");
        assert_eq!(vec!["#SI", "SITV", "PSBAS 50"], kept);
        assert!(mixed_sources(&kept), "refused");
        assert_eq!(
            vec!["MV80", "PWON", "CVEND", "MSQUICK1", "#MSSTEREO", "##SIBD"],
            left_out
        );
    }

    #[test]
    fn lines_of_the_file_are_loaded_in_the_order_of_the_queries() {
        let (kept, left_out) =
            load("PSBAS 50\nCVFR 50\nMSSTEREO\nSITV\nPSTRE 50\nCVFL 50\n#SIBD\n");
        assert_eq!(
            vec![
                "#SIBD", "SITV", "MSSTEREO", "PSBAS 50", "PSTRE 50", "CVFR 50", "CVFL 50"
            ],
            kept,
            "the channel lines keep their order"
        );
        assert!(left_out.is_empty());
    }

    #[test]
    fn all_zone_stereo_on_is_left_out_of_the_file() {
        let (kept, left_out) = load("SITV\nMNZST ON\nPSBAS 50\n");
        assert_eq!(vec!["SITV", "PSBAS 50"], kept);
        assert_eq!(vec!["MNZST ON"], left_out);
        let (kept, left_out) = load("SITV\nMNZST OFF\n");
        assert_eq!(vec!["SITV", "MNZST OFF"], kept);
        assert!(left_out.is_empty());
        let (kept, left_out) = load("SITV\nMNZST  ON\n");
        assert_eq!(vec!["SITV"], kept, "another spelling");
        assert_eq!(vec!["MNZST  ON"], left_out);
        let (kept, left_out) = load("SITV\nMNZST ON \n");
        assert_eq!(vec!["SITV"], kept);
        assert_eq!(vec!["MNZST ON"], left_out);
    }

    #[test]
    fn only_the_first_answer_to_a_query_is_loaded() {
        let (kept, left_out) = load("SITV\nPSBAS 50\nPSBAS 48\nCVFL 50\nCVFR 50\nPSTRE 50\n");
        assert_eq!(
            vec!["SITV", "PSBAS 50", "PSTRE 50", "CVFL 50", "CVFR 50"],
            kept,
            "in the order of the queries"
        );
        assert_eq!(vec!["PSBAS 48"], left_out);
        // All source lines stay, so that two source codes refuse the file.
        let (kept, left_out) = load("SITV\nSIBD\nMSSTEREO\n");
        assert_eq!(vec!["SITV", "SIBD", "MSSTEREO"], kept);
        assert!(left_out.is_empty());
        assert_eq!(None, saved_source(&kept));
    }

    #[test]
    fn a_line_that_is_left_out_counts_as_the_answer_of_its_kind() {
        let (kept, left_out) = load("SITV\nMNZST ON\nMNZST OFF\nPSBAS 50\n");
        assert_eq!(vec!["SITV", "PSBAS 50"], kept);
        assert_eq!(vec!["MNZST ON", "MNZST OFF"], left_out);
        let (kept, left_out) = load("SITV\n#MSSTEREO\nMSDOLBY AUDIO-DSUR\nPSBAS 50\n");
        assert_eq!(vec!["SITV", "PSBAS 50"], kept);
        assert_eq!(vec!["#MSSTEREO", "MSDOLBY AUDIO-DSUR"], left_out);
        let (kept, left_out) = load("SITV\n#CVFL 50\nCVFL 48\nCVFR 50\n");
        assert_eq!(vec!["SITV", "CVFR 50"], kept, "per channel");
        assert_eq!(vec!["#CVFL 50", "CVFL 48"], left_out);
        let (kept, left_out) = load("SITV\nMSQUICK1\nMSSTEREO\nSSTTR END\nSSTTR ON\n");
        assert_eq!(vec!["SITV", "MSSTEREO", "SSTTR ON"], kept, "no value");
        assert_eq!(vec!["MSQUICK1", "SSTTR END"], left_out);
    }

    #[test]
    fn a_value_that_changed_during_the_read_is_found() {
        let lines = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let read = lines(&[
            "SITV", "MSSTEREO", "PSBAS 50", "PSBAS 52", "CVFL 50", "CVFR 50",
        ]);
        assert_eq!(vec![("PSBAS 50", "PSBAS 52")], changed_values(&read));
        let read = lines(&["SITV", "BTTX ON", "BTTX SP", "CVTTR OFF", "CVTTR 50"]);
        assert!(changed_values(&read).is_empty(), "on or off and a value");
        let read = lines(&["BTTX ON", "BTTX OFF", "CVFL 50", "CVFL 48"]);
        assert_eq!(
            vec![("BTTX ON", "BTTX OFF"), ("CVFL 50", "CVFL 48")],
            changed_values(&read)
        );
        // Two source codes are handled by `saved_source` and `taken`.
        assert!(changed_values(&lines(&["SITV", "SIBD", "MSSTEREO"])).is_empty());
        assert!(changed_values(&[]).is_empty());
    }

    #[test]
    fn only_a_changed_sound_mode_is_left_out_of_the_read() {
        let lines = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let mut read = lines(&["SITV", "MSSTEREO", "MSDOLBY ATMOS", "PSBAS 50"]);
        let left_out = super::leave_out_changed_sound(&HEAD_QUERIES, &mut read, true)
            .unwrap_or_else(|e| panic!("{}", e.msg));
        assert_eq!(lines(&["MSSTEREO", "MSDOLBY ATMOS"]), left_out);
        assert_eq!(lines(&["SITV", "PSBAS 50"]), read);
        // The reads of the set back refuse a changed sound mode and keep all lines.
        let mut read = lines(&["SITV", "MSSTEREO", "MSDOLBY ATMOS", "PSBAS 50"]);
        let Err(e) = super::leave_out_changed_sound(&HEAD_QUERIES, &mut read, false) else {
            panic!("not refused");
        };
        assert!(
            e.msg.contains(r#""MSSTEREO" then "MSDOLBY ATMOS""#),
            "{}",
            e.msg
        );
        assert_eq!(4, read.len());
        // Another changed value refuses the read.
        let mut read = lines(&["SITV", "MSSTEREO", "MSDOLBY ATMOS", "PSBAS 50", "PSBAS 52"]);
        let Err(e) = super::leave_out_changed_sound(&HEAD_QUERIES, &mut read, true) else {
            panic!("not refused");
        };
        assert!(e.msg.contains(r#""PSBAS 50" then "PSBAS 52""#), "{}", e.msg);
        // Without a change, nothing is left out.
        let mut read = lines(&["SITV", "MSSTEREO"]);
        let left_out = super::leave_out_changed_sound(&HEAD_QUERIES, &mut read, true)
            .unwrap_or_else(|e| panic!("{}", e.msg));
        assert!(left_out.is_empty());
        assert_eq!(2, read.len());
    }

    #[test]
    fn the_transducer_on_line_and_level_line_are_both_loaded() {
        let (kept, left_out) = load("SITV\nCVTTR ON\nCVTTR 50\nCVTTR OFF\nCVTTR 48\n");
        assert_eq!(vec!["SITV", "CVTTR ON", "CVTTR 50"], kept);
        assert_eq!(vec!["CVTTR OFF", "CVTTR 48"], left_out);
    }

    #[test]
    fn only_the_first_line_of_each_channel_is_loaded() {
        let (kept, left_out) = load("SITV\nCVFL 50\nCVFR 50\nCVFL 48\nCVC 50\n");
        assert_eq!(vec!["SITV", "CVFL 50", "CVFR 50", "CVC 50"], kept);
        assert_eq!(vec!["CVFL 48"], left_out);
    }

    #[test]
    fn a_file_without_a_source_line_is_refused() {
        let lines = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(source_lines_refused(&lines(&["PSBAS 50", "MSSTEREO"])).is_some());
        assert!(source_lines_refused(&[]).is_some());
        assert!(
            source_lines_refused(&lines(&["#SIBD", "SITV"])).is_some(),
            "mixed"
        );
        assert_eq!(None, source_lines_refused(&lines(&["SITV", "PSBAS 50"])));
        assert_eq!(None, source_lines_refused(&lines(&["#SIBD", "PSBAS 50"])));
        // A blank source line passes here and is refused later: no single saved source.
        assert_eq!(None, source_lines_refused(&lines(&["SI", "PSBAS 50"])));
    }

    #[test]
    fn only_lines_that_can_be_sent_are_counted() {
        assert_eq!(2, saved(&["SITV", "PSBAS 50"]).sent_count());
        assert_eq!(1, saved(&["#SIBD", "PSBAS 50"]).sent_count());
        assert_eq!(2, saved(&["SITV", "SI", "SI  ", "MSSTEREO"]).sent_count());
        assert_eq!(0, saved(&[]).sent_count());
    }

    #[test]
    fn lines_of_the_main_zone_and_all_zones_are_read() {
        assert!(for_main_zone(EventZone::Main));
        assert!(for_main_zone(EventZone::All));
        assert!(!for_main_zone(EventZone::Zone2));
        assert!(!for_main_zone(EventZone::Zone3));
    }

    #[test]
    fn list_ends_and_quick_selects_are_not_saved() {
        assert!(!is_saved("CVEND"));
        assert!(!is_saved("MSQUICK1"));
        assert!(!is_saved("MSSMART1"));
        assert!(!is_saved("MSSMART2 MEMORY"));
        assert!(!is_saved("MVMAX 98"));
        assert!(is_saved("VSAUDIO TV"));
        assert!(is_saved("BTTX SP"));
        assert!(!is_saved("SSTTR END"));
        assert!(is_saved("SSTTR ON"));
        assert!(sleep_counts("SLP045"));
        assert!(!sleep_counts("SLPOFF"));
        let mut lines = saved(&["SLP045", "PSBAS 50", "MNZST ON", "MNZST OFF"]);
        lines.keep_sendable();
        assert_eq!(vec!["PSBAS 50", "MNZST OFF"], lines.lines());
        assert_eq!(
            (vec!["PSBAS 50".to_owned()], vec!["SLP045".to_owned()]),
            load("SLP045\nPSBAS 50\n"),
            "a counting sleep timer is left out"
        );
    }

    #[test]
    fn both_bluetooth_answer_lines_are_loaded() {
        let (kept, left_out) = load("SITV\nBTTX OFF\nBTTX SP\nBTTX ON\nBTTX BT\n");
        assert_eq!(vec!["SITV", "BTTX OFF", "BTTX SP"], kept);
        assert_eq!(vec!["BTTX ON", "BTTX BT"], left_out);
    }

    #[test]
    fn a_line_answers_the_longest_query_it_starts_with() {
        let query = |line| HEAD_QUERIES.query_of(line);
        assert_eq!(Some("SSTTRLEV ?"), query("SSTTRLEV 50"));
        assert_eq!(Some("SSTTR ?"), query("SSTTR OFF"));
        assert_eq!(Some("PSDELAY ?"), query("PSDELAY 000"));
        assert_eq!(Some("PSDEL ?"), query("PSDEL 000"));
        assert_eq!(Some("PSIMAX ?"), query("PSIMAX OFF"));
        assert_eq!(Some("PSIMAXAUD ?"), query("PSIMAXAUD AUTO"));
        assert_eq!(Some("PSIMAXHPF ?"), query("PSIMAXHPF 080"));
        assert_eq!(Some("PSIMAXLPF ?"), query("PSIMAXLPF 120"));
        // The tactile channel is also in the `CV?` list, and goes back after the transducer.
        assert_eq!(Some("CVTTR ?"), query("CVTTR 50"));
        assert!(position("SSTTR OFF").unwrap() < position("CVTTR ON").unwrap());
        assert_eq!(Some("SPPR ?"), query("SPPR 2"));
        assert_eq!(Some("PSAUROPR ?"), query("PSAUROPR SMA"));
        assert!(position("SPPR 2").unwrap() < position("PSDIRAC 1").unwrap());
        assert_eq!(Some("SI?"), query("SISAT/CBL"));
        assert!(position("SIMPLAY").unwrap() < position("MSSTEREO").unwrap());
        assert_eq!(None, query("PWON"));
    }

    #[test]
    fn can_set_back_needs_a_saved_line_of_the_same_kind() {
        let all = saved(&["MSSTEREO", "PSAUROST 4", "BTTX OFF", "CVFL 50"]);
        let answered = Answered::new(&all);
        assert!(answered.can_set_back("MSDIRECT"));
        assert!(answered.can_set_back("PSAUROST UP"));
        assert!(!answered.can_set_back("PSAUROPR SMA"));
        assert!(!answered.can_set_back("PSAUROMODE DRCT"));
        // The on or off line and the value line of a two-line answer are kinds of their own.
        assert!(answered.can_set_back("BTTX ON"));
        assert!(answered.can_set_back("BTTX ON/OFF"));
        assert!(!answered.can_set_back("BTTX SP"));
        let can = |lines: &[&str], text| Answered::new(&saved(lines)).can_set_back(text);
        assert!(!can(&["BTTX SP"], "BTTX ON/OFF"));
        // `write()` never sends All Zone Stereo on, so it cannot set back an All Zone Stereo off.
        assert!(!can(&["MNZST ON"], "MNZST OFF"));
        // A sleep timer that counts down and an end line are never sent either.
        assert!(!can(&["SLP030", "SSTTR END"], "SLP060"));
        assert!(!can(&["SLP030", "SSTTR END"], "SSTTR ON"));
        assert!(can(&["MNZST OFF"], "MNZST ON"));
        // Each channel of `CV?` is a kind of its own.
        assert!(answered.can_set_back("CVFL UP"));
        assert!(!answered.can_set_back("CVFR UP"));
        // No query reads it: the value cannot be set back. The source has its own rule.
        assert!(!answered.can_set_back("PWON"));
        assert!(!answered.has_query("PWON"));
        assert!(!answered.can_set_back("RCKSK0410945 / RCRC52708105"));
        assert!(answered.has_query("PSAUROPR SMA"));
        assert!(can(&[], "SICD"));
        assert!(!can(&[], "MSDIRECT"));
    }

    #[test]
    fn the_subwoofer_on_line_is_a_kind_of_its_own() {
        let q = Queries::for_lines(&current(), ["PSSWL 49"]);
        let (loaded, left_out) = super::load(&q, "PSSWL ON\nPSSWL 49\nPSSWL2 49\n");
        assert_eq!(loaded.lines().len(), 3);
        assert!(left_out.is_empty());
        let read = owned(&["PSSWL ON", "PSSWL 49", "PSSWL2 49"]);
        assert!(super::changed_values(&q, &read).is_empty());
        let kinds: Vec<_> = read.iter().filter_map(|l| q.answer_kind(l)).collect();
        assert_eq!(kinds.len(), 3);
        assert_eq!(kinds[0].1, "ON/OFF");
        assert_eq!(kinds[1].1, "PSSWL");
        assert_eq!(kinds[2].1, "PSSWL2");
        let saved = Saved::new(&q, read);
        let answered = Answered::new(&saved);
        assert!(answered.can_set_back("PSSWL OFF"));
        assert!(answered.can_set_back("PSSWL UP"));
    }

    #[test]
    fn the_cvsw_on_line_is_a_kind_of_its_own() {
        let q = Queries::for_lines(&current(), ["CVSW 50"]);
        let (loaded, left_out) = super::load(&q, "CVFL 50\nCVSW 50\nCVSW ON\n");
        assert_eq!(loaded.lines().len(), 3);
        assert!(left_out.is_empty());
        let read = owned(&["CVFL 50", "CVSW 50", "CVSW ON"]);
        assert!(super::changed_values(&q, &read).is_empty());
        let cv = q.position("CVSW 50").expect("CV?");
        assert_eq!(Some((cv, "ON/OFF")), q.answer_kind("CVSW OFF"));
        assert_eq!(Some((cv, "CVSW")), q.answer_kind("CVSW UP"));
        let saved = Saved::new(&q, owned(&["CVSW 50"]));
        let answered = Answered::new(&saved);
        assert!(answered.can_set_back("CVSW UP"));
        assert!(!answered.can_set_back("CVSW ON"));
        let saved = Saved::new(&q, owned(&["CVSW OFF"]));
        let answered = Answered::new(&saved);
        assert!(answered.can_set_back("CVSW ON/OFF"));
        assert!(!answered.can_set_back("CVSW UP"));
    }

    #[test]
    fn each_trigger_is_a_kind_of_its_own() {
        let q = Queries::for_lines(&current(), ["TR1 ON"]);
        let tr = q.position("TR1 ON").expect("TR?");
        assert_eq!(Some((tr, "TR1")), q.answer_kind("TR1 ON"));
        assert_eq!(Some((tr, "TR2")), q.answer_kind("TR2 OFF"));
    }

    #[test]
    fn each_subwoofer_level_is_a_kind_of_its_own() {
        let q = Queries::for_lines(&current(), ["PSSWL 49", "PSSWL2 49"]);
        assert_eq!(Some("PSSWL ?"), q.query_of("PSSWL2 49"));
        let read = owned(&["PSSWL 49", "PSSWL2 49"]);
        assert!(super::changed_values(&q, &read).is_empty());
        let read = owned(&["PSSWL 49", "PSSWL 50"]);
        assert_eq!(
            vec![("PSSWL 49", "PSSWL 50")],
            super::changed_values(&q, &read)
        );
        let saved = Saved::new(&q, owned(&["PSSWL 49"]));
        let answered = Answered::new(&saved);
        assert!(answered.can_set_back("PSSWL UP"));
        assert!(!answered.can_set_back("PSSWL2 UP"));
        assert!(answered.has_query("PSSWL2 UP"));
    }

    #[test]
    fn the_dialog_level_on_line_and_level_line_are_kinds_of_their_own() {
        // The dialog level is a query of the Denon receivers of 2015 and of the current ones.
        let q = Queries::for_lines(&test_info(Brand::Denon, "0300", None), ["PSDIL ON"]);
        assert!(q.all().contains(&"PSDIL ?"));
        let read = owned(&["PSDIL ON", "PSDIL 00"]);
        assert!(super::changed_values(&q, &read).is_empty());
        let saved = Saved::new(&q, owned(&["PSDIL ON"]));
        let answered = Answered::new(&saved);
        assert!(answered.can_set_back("PSDIL ON/OFF"));
        assert!(!answered.can_set_back("PSDIL UP"));
    }

    #[test]
    fn the_file_adds_the_query_of_each_saved_line() {
        let text = "SITV\nDIM OFF\nPSSWL 49\nPSSWL2 49\nSTBY60M\nSDHDMI\nMV80\nMUOFF\nMSQUICK1\n\
                    DCAUTO\nPVSTD\nPSDIL ON\nCVTTR 50\n";
        // The dialog level is a query of the Denon receivers of 2015 and of the current ones.
        let q = Queries::for_lines(&test_info(Brand::Denon, "0300", None), text.lines());
        let (saved, left_out) = super::load(&q, text);
        assert_eq!(
            vec![
                "SITV",
                "SDHDMI",
                "DCAUTO",
                "CVTTR 50",
                "DIM OFF",
                "PSSWL 49",
                "PSSWL2 49",
                "STBY60M",
                "PVSTD",
                "PSDIL ON"
            ],
            saved.lines()
        );
        assert_eq!(
            vec!["MV80", "MUOFF", "MSQUICK1"],
            left_out,
            "never the volume, the mute or a quick select"
        );
        assert_eq!(
            q.all()[..3],
            ["SI?", "SD?", "DC?"],
            "the input mode and the digital codec go early"
        );
        assert_eq!(q.all()[3..HEAD.len() + 2], HEAD[1..]);
        assert_eq!(
            q.all()[HEAD.len() + 2..],
            ["DIM ?", "PSSWL ?", "STBY?", "PV?", "PSDIL ?"]
        );
        assert_eq!(Queries::head().all(), HEAD);
    }

    #[test]
    fn a_saved_setting_that_the_receiver_does_not_offer_keeps_the_file() {
        // Audyssey DSX is a query only of older receivers.
        let text = "SITV\nPSDSX ONH\n#PSDSX OFF\nMV80\nMUOFF\nMSQUICK1\nPSSWL 49\nPSSWL 50\nCVEND\n\
                    Z2PSBAS 50\n";
        let q = Queries::for_lines(&current(), text.lines());
        let (_, left_out) = super::load(&q, text);
        assert!(left_out.iter().any(|l| l == "Z2PSBAS 50"));
        assert_eq!(
            not_offered(&q, &left_out),
            ["PSDSX ONH"],
            "not a marked line, the volume, the mute, a quick select, a second answer, an end line \
             or a line of another zone"
        );
        let saved = owned(&["SITV", "PSSWL 49"]);
        assert_eq!(
            lines_to_keep(&saved, &["PSDSX ONH"]),
            Some(owned(&["#SITV", "PSDSX ONH"])),
            "only the lost lines, on the start source"
        );
        assert_eq!(
            lines_to_keep(&owned(&["#SICD", "PSSWL 49"]), &["PSDSX ONH"]),
            Some(owned(&["#SICD", "PSDSX ONH"]))
        );
        assert_eq!(
            lines_to_keep(&saved, &[]),
            None,
            "nothing lost: the file is removed"
        );
        // A file written by `lines_to_keep`, read by a later run.
        let kept = "#SITV\nPSDSX ONH\n";
        let offered = Queries::for_lines(&test_info(Brand::Denon, "0300", None), kept.lines());
        let (saved, left_out) = super::load(&offered, kept);
        assert_eq!(saved.lines(), ["#SITV", "PSDSX ONH"]);
        assert_eq!(saved.sent_count(), 1);
        assert!(left_out.is_empty());
        let not_now = Queries::for_lines(&current(), kept.lines());
        let (saved, left_out) = super::load(&not_now, kept);
        assert_eq!(saved.lines(), ["#SITV"]);
        assert_eq!(not_offered(&not_now, &left_out), ["PSDSX ONH"]);
        let older = Queries::for_lines(&test_info(Brand::Denon, "0300", None), text.lines());
        let (_, left_out) = super::load(&older, text);
        assert!(not_offered(&older, &left_out).is_empty());
    }

    #[test]
    fn a_marked_line_of_a_file_query_counts_as_its_kind() {
        let text = "SITV\n#PSSWL 49\nPSSWL 50\n";
        let q = Queries::for_lines(&current(), text.lines());
        assert!(!HEAD.contains(&"PSSWL ?"));
        assert!(q.all().contains(&"PSSWL ?"));
        let (saved, left_out) = super::load(&q, text);
        assert_eq!(saved.lines(), ["SITV"]);
        assert_eq!(left_out, ["#PSSWL 49", "PSSWL 50"]);
    }

    #[test]
    fn the_file_queries_follow_the_receiver() {
        let lines = [
            "MSSMART1",
            "PSSB:ON",
            "PSSWL 49",
            "PSNEURAL ON",
            "Z2PSBAS 50",
            "#SITV",
        ];
        // A Marantz receiver has no surround back query, and a quick select is never asked. Its
        // list has no Denon only query of HEAD.
        let q = Queries::for_lines(&test_info(Brand::Marantz, "0210", None), lines);
        let denon_only = ["PSRSTR ?", "PSDEL ?", "PSRSZ ?"];
        let head = HEAD.len() - denon_only.len();
        assert!(denon_only.iter().all(|query| !q.all().contains(query)));
        assert_eq!(
            q.all()[..head],
            HEAD.iter()
                .filter(|query| !denon_only.contains(query))
                .copied()
                .collect::<Vec<_>>()
        );
        assert_eq!(q.all()[head..], ["PSSWL ?", "PSNEURAL ?"]);
        // A Denon receiver of 2013 has the surround back query.
        let q = Queries::for_lines(&test_info(Brand::Denon, "0210", None), lines);
        assert_eq!(q.all()[HEAD.len()..], ["PSSB: ?", "PSSWL ?", "PSNEURAL ?"]);
        // A receiver whose device information has an empty feature list has no Neural:X.
        let none = test_info(
            Brand::Denon,
            "0301",
            Some(denon_marantz::DeviceFeatures::default()),
        );
        let q = Queries::for_lines(&none, lines);
        assert_eq!(q.all()[HEAD.len()..], ["PSSWL ?"]);
    }

    #[test]
    fn a_line_with_a_longer_library_query_answers_no_query_of_the_list() {
        let q = Queries::for_commands(&test_info(Brand::Denon, "0210", None), ["PVMOV"]);
        assert!(q.all().contains(&"PV?"));
        // Picture modes answer `PV?`, also those that start like a picture adjustment.
        assert_eq!(Some("PV?"), q.query_of("PVSTM"));
        assert_eq!(Some("PV?"), q.query_of("PVBRL"));
        assert!(q.is_saved("PVSTM"));
        // Picture adjustments have queries of their own that are not in the list.
        assert_eq!(None, q.query_of("PVCN 50"));
        assert!(!q.is_saved("PVCN 50"));
        assert!(!q.is_saved("PVST 50"));
        let read = owned(&["PVMOV", "PVCN 50"]);
        assert!(super::changed_values(&q, &read).is_empty());
        // The sim queries of the transducer are longer than the library query `SSTTR ?`.
        assert_eq!(Some("SSTTRLPF ?"), q.query_of("SSTTRLPF 80"));
        assert_eq!(None, q.query_of("MSQUICK1"));
        assert_eq!(None, q.query_of("MSSMART2 MEMORY"));
    }

    #[test]
    fn list_queries_end_with_their_end_line() {
        assert!(is_list_end("CV?", "CVEND"));
        assert!(is_list_end("SSTTR ?", "SSTTR END"));
        assert!(!is_list_end("SSTTR ?", "SSTTR ON"));
        for query in ["PV?", "MS?", "PSSWL ?", "SSTTRLEV ?", "SI?"] {
            let end = format!("{}END", answer_prefix(query));
            assert!(!is_list_end(query, &end), "{query}");
        }
    }

    #[test]
    fn the_answer_kinds_follow_the_library_answer_shapes() {
        for query in ["BTTX ?", "CVTTR ?", "PSDIL ?", "PSSWL ?", "CV?"] {
            assert!(has_on_off_line(query), "{query}");
        }
        assert_eq!(answer_shape("CV?"), AnswerShape::List);
        assert_eq!(answer_shape("PSSWL ?"), AnswerShape::PerChannel);
        // `SSTTR ?` is a list with one value line and its end line.
        assert_eq!(answer_shape("SSTTR ?"), AnswerShape::List);
        // The other queries of the list have one value line.
        for query in HEAD
            .iter()
            .filter(|q| !["BTTX ?", "CVTTR ?", "CV?", "SSTTR ?"].contains(q))
        {
            assert!(!has_on_off_line(query), "{query}");
            assert_eq!(answer_shape(query), AnswerShape::Single, "{query}");
        }
    }

    #[test]
    fn head_queries_are_the_library_queries() {
        // The library reads these values with the `SSTTR ?` list. The sim asks for them alone too.
        const SIM_ONLY: [&str; 2] = ["SSTTRLEV ?", "SSTTRLPF ?"];
        for query in EARLY {
            assert!(
                query_for_text(query).is_some(),
                "{query} is not a library query"
            );
        }
        // The retry after a Dirac line can ask only the queries of the list.
        for query in Setting::DiracFilter.quiet_changes(Some(Zone::Main)) {
            for brand in [Brand::Denon, Brand::Marantz] {
                let text = query.text(brand).expect("query text");
                assert!(HEAD.contains(&text), "{text} is not in HEAD for {brand:?}");
            }
        }
        for query in HEAD {
            match query_for_text(query) {
                Some(found) => {
                    // A brand without the query: see [`of_brand`].
                    for brand in [Brand::Denon, Brand::Marantz] {
                        let text = found.text(brand);
                        assert!(text.is_none_or(|text| text == *query), "{query} {brand:?}");
                    }
                    assert_eq!(found.text(Brand::Denon), Some(*query), "{query}");
                }
                None => assert!(SIM_ONLY.contains(query), "{query} is not a library query"),
            }
        }
    }

    /// The allow lines of a Denon receiver, see [`allow_lines`].
    fn denon_allow() -> AllowLines {
        allow_lines(Brand::Denon).unwrap_or_else(|e| panic!("{}", e.msg))
    }

    /// A line that sets `query` to `value`, made from the Denon query text.
    fn line_of(query: Query, value: &str) -> String {
        let text = query.text(Brand::Denon).expect("query text");
        format!("{} {value}", answer_prefix(text))
    }

    #[test]
    fn the_detour_rules_are_the_library_rules_inner_first() {
        let rules = detour_rules();
        for rule in BLOCK_RULES {
            assert!(rules.iter().any(|r| r.by == rule.by), "{:?}", rule.by);
        }
        // An earlier rule never blocks the setting of a later rule.
        for (i, inner) in rules.iter().enumerate() {
            for outer in &rules[i + 1..] {
                assert!(!blocks(inner.by, outer.by), "{:?}", inner.by);
            }
        }
        assert!(blocks(Query::DiracFilter, Query::ToneControl));
        assert!(blocks(Query::DiracFilter, Query::Bass));
        assert!(blocks(Query::DynamicEq, Query::ReferenceLevel));
        assert!(!blocks(Query::ToneControl, Query::ReferenceLevel));
        let tone = BLOCK_RULES
            .iter()
            .find(|rule| rule.by == Query::ToneControl)
            .unwrap();
        assert!(blocked_by(tone, "PSBAS 50"));
        assert!(blocked_by(tone, "PSTRE 48"));
        assert!(!blocked_by(tone, "Z2PSBAS 50"));
        assert!(sets(Query::DiracFilter, "PSDIRAC 2"));
        assert!(sets(Query::ToneControl, "PSTONE CTRL OFF"));
        let denon = allow_lines(Brand::Denon).unwrap_or_else(|e| panic!("{}", e.msg));
        let marantz = allow_lines(Brand::Marantz).unwrap_or_else(|e| panic!("{}", e.msg));
        for (((rule, denon), (marantz_rule, marantz)), detour) in
            denon.iter().zip(&marantz).zip(rules)
        {
            assert!(std::ptr::eq(*rule, detour), "{:?}", rule.by);
            assert!(std::ptr::eq(*marantz_rule, detour), "{:?}", rule.by);
            assert_eq!(denon, marantz);
        }
    }

    #[test]
    fn head_has_each_blocker_before_the_settings_it_blocks() {
        let head = HEAD_QUERIES.all();
        for brand in [Brand::Denon, Brand::Marantz] {
            let place = |query: Query| {
                query
                    .text(brand)
                    .and_then(|text| head.iter().position(|q| *q == text))
            };
            for rule in BLOCK_RULES {
                let by = place(rule.by)
                    .unwrap_or_else(|| panic!("{:?} is not in HEAD for {brand:?}", rule.by));
                for &query in rule.blocks {
                    if let Some(blocked) = place(query) {
                        assert!(by < blocked, "{:?} after {query:?} for {brand:?}", rule.by);
                    }
                }
            }
        }
    }

    #[test]
    fn every_block_rule_is_worked_around() {
        let all = allow_lines(Brand::Denon).unwrap_or_else(|e| panic!("{}", e.msg));
        for (rule, allow) in &all {
            assert!(sets(rule.by, allow), "{allow}");
            let blocker = line_of(rule.by, "BLOCKS");
            assert_ne!(&blocker, allow);
            for &query in rule.blocks {
                // A Dirac line waits before each line that the filter blocks.
                if rule.by == Query::DiracFilter {
                    assert!(blocks(Query::DiracFilter, query), "{query:?}");
                }
                let blocked = line_of(query, "50");
                // The last line is no speaker setting: a Dirac filter line would go after one.
                let lines = [blocker.clone(), blocked.clone(), "DIM OFF".to_owned()];
                assert_eq!(
                    vec![allow.as_str(), &blocked, &blocker, "DIM OFF"],
                    send_order(&lines, &all),
                    "{query:?}"
                );
                // A blocker at the allow value is sent once, in its place.
                let lines = [allow.clone(), blocked.clone()];
                assert_eq!(vec![allow.as_str(), &blocked], send_order(&lines, &all));
            }
        }
    }

    #[test]
    fn dynamic_eq_is_on_while_the_reference_level_is_sent() {
        let allow = allow_lines(Brand::Denon).unwrap_or_else(|e| panic!("{}", e.msg));
        let lines = ["PSDYNEQ OFF", "PSREFLEV 5", "CVFL 50"].map(String::from);
        assert_eq!(
            vec!["PSDYNEQ ON", "PSREFLEV 5", "PSDYNEQ OFF", "CVFL 50"],
            send_order(&lines, &allow)
        );
        // Dynamic EQ already on: no detour.
        let lines = ["PSDYNEQ ON", "PSREFLEV 5"].map(String::from);
        assert_eq!(vec!["PSDYNEQ ON", "PSREFLEV 5"], send_order(&lines, &allow));
        // Without a reference level line the order stays.
        let lines = ["PSDYNEQ OFF", "CVFL 50"].map(String::from);
        assert_eq!(vec!["PSDYNEQ OFF", "CVFL 50"], send_order(&lines, &allow));
    }

    #[test]
    fn the_dirac_filter_is_off_while_the_settings_it_blocks_are_sent() {
        let allow = allow_lines(Brand::Denon).unwrap_or_else(|e| panic!("{}", e.msg));
        for blocked in [
            "PSDYNEQ ON",
            "PSDYNEQ OFF",
            "PSREFLEV 5",
            "PSDYNVOL OFF",
            "PSLFC ON",
            "PSCNTAMT 05",
        ] {
            let lines = ["PSDIRAC 2", "PSMULTEQ:OFF", blocked].map(String::from);
            assert_eq!(
                vec!["PSDIRAC OFF", "PSMULTEQ:OFF", blocked, "PSDIRAC 2"],
                send_order(&lines, &allow),
                "{blocked}"
            );
            // The Dirac filter already off: no detour.
            let lines = ["PSDIRAC OFF", blocked].map(String::from);
            assert_eq!(vec!["PSDIRAC OFF", blocked], send_order(&lines, &allow));
        }
    }

    /// [`AuroRoute::pick`] sends the lines after the first Auro line that are not Auro lines after
    /// the saved sound mode. With the order of [`HEAD`], the Auro lines have no other line between
    /// them, and every library query that the sound mode rule blocks is in [`HEAD`].
    #[test]
    fn the_auro_queries_are_together_in_head() {
        let rule = sound_rule();
        let auro: Vec<usize> = HEAD
            .iter()
            .enumerate()
            .filter(|(_, text)| query_for_text(text).is_some_and(|q| blocks(rule.by, q)))
            .map(|(i, _)| i)
            .collect();
        let (first, last) = (auro[0], auro[auro.len() - 1]);
        assert_eq!(
            auro,
            (first..=last).collect::<Vec<_>>(),
            "{:?}",
            &HEAD[first..=last]
        );
        for query in rule.blocks {
            let text = query.text(Brand::Denon).expect("query text");
            assert!(HEAD.contains(&text), "{text} is not in HEAD");
        }
    }

    /// The block rule of the sound mode: it blocks the Auro settings outside the Auro modes.
    fn sound_rule() -> &'static BlockRule {
        BLOCK_RULES
            .iter()
            .find(|rule| rule.by == Query::SoundMode)
            .expect("sound mode rule")
    }

    /// A receiver for [`send`]. It has a sound mode and the values of other settings, and takes an
    /// Auro value only in an Auro sound mode.
    struct FakeLink {
        /// The lines that [`send`] sent, as the library writes them.
        sent: RefCell<Vec<String>>,
        /// The raw sound mode.
        mode: RefCell<String>,
        /// The other values, one line for each query.
        values: RefCell<Vec<String>>,
        /// The volume on the scale of the Remote. None: the read fails.
        volume: Option<f64>,
        /// The receiver does not take the Auro-3D sound mode.
        no_auro: bool,
        /// The receiver does not leave an Auro sound mode.
        stays: bool,
        /// The send of an Auro line fails.
        auro_fails: bool,
        /// The send of a sound mode that is not an Auro mode fails.
        back_fails: bool,
        /// The receiver does not take the Auro lines, also in an Auro sound mode.
        ignores: bool,
        /// The read in [`send`] has no answers to the Auro queries.
        late: bool,
        /// The waits of [`send`], with the number of lines sent before each.
        pauses: RefCell<Vec<(usize, Duration)>>,
        /// The lines that [`Link::stop`] held back.
        held: RefCell<KeptOn>,
    }

    impl FakeLink {
        /// In `STEREO`, with the volume 30 and the values `values`.
        fn new(values: &[&str]) -> Self {
            Self {
                sent: RefCell::new(Vec::new()),
                mode: RefCell::new("STEREO".to_owned()),
                values: RefCell::new(owned(values)),
                volume: Some(30.0),
                no_auro: false,
                stays: false,
                auro_fails: false,
                back_fails: false,
                ignores: false,
                late: false,
                pauses: RefCell::new(Vec::new()),
                held: RefCell::default(),
            }
        }

        /// The sound mode line and the values.
        fn lines(&self) -> Vec<String> {
            let mut lines = vec![format!("MS{}", self.mode.borrow())];
            lines.extend(self.values.borrow().iter().cloned());
            lines
        }

        /// The receiver is in an Auro sound mode.
        fn in_auro(&self) -> bool {
            allows(sound_rule(), &format!("MS{}", self.mode.borrow()))
        }
    }

    impl Link for FakeLink {
        async fn send(&self, command: Command<'_>) -> Result<(), Fail> {
            let mut line = String::new();
            command
                .write_line(Brand::Denon, Zone::Main, &mut line)
                .map_err(|e| Fail::new(e.to_string()))?;
            line.truncate(line.trim_end_matches('\r').len());
            self.sent.borrow_mut().push(line.clone());
            if let Some(raw) = line.strip_prefix(SOUND_MODE) {
                let auro = allows(sound_rule(), &line);
                if !auro && self.back_fails {
                    return Err(Fail::new("the sound mode was not sent"));
                }
                if auro && !self.no_auro || !auro && !(self.stays && self.in_auro()) {
                    raw.clone_into(&mut self.mode.borrow_mut());
                }
                return Ok(());
            }
            if blocked_by(sound_rule(), &line) {
                if self.auro_fails {
                    return Err(Fail::new("the connection ended"));
                }
                if self.ignores || !self.in_auro() {
                    return Ok(());
                }
            }
            let query = query_for_command(&line);
            let mut values = self.values.borrow_mut();
            values.retain(|value| query_for_command(value) != query);
            values.push(line);
            Ok(())
        }

        async fn pause(&self, wait: Duration) {
            let sent = self.sent.borrow().len();
            self.pauses.borrow_mut().push((sent, wait));
        }

        async fn volume(&self) -> Result<f64, Fail> {
            self.volume.ok_or_else(|| Fail::new("no answer"))
        }

        async fn reports_allowed(&self, rule: &BlockRule, _: Duration) -> bool {
            allows(rule, &format!("MS{}", self.mode.borrow()))
        }

        /// A line that changes a speaker setting is held back while the values have a Dirac
        /// filter that is not off.
        async fn stop(&self, line: &str) -> Option<&'static str> {
            let active = self
                .values
                .borrow()
                .iter()
                .any(|value| value.starts_with("PSDIRAC") && value != "PSDIRAC OFF");
            let why = (active && crate::speaker_text::changes_speakers(line, ""))
                .then_some(subwoofer::FILTER_ACTIVE);
            self.held.borrow_mut().decide(line, why)
        }

        async fn read_lines(&self, part: &Part<'_>) -> Result<Vec<String>, Fail> {
            let mut lines = self.lines();
            lines.retain(|line| {
                part.queries
                    .query_of(line)
                    .is_some_and(|q| part.contains(q))
                    && !(self.late && blocked_by(sound_rule(), line))
            });
            Ok(lines)
        }
    }

    /// The saved lines of the Auro tests. The fake receiver of these tests starts with `STEREO`,
    /// `PSAUROPR SMA` and `CVFL 49`.
    const AURO_SAVED: [&str; 3] = ["MSSTEREO", "PSAUROPR MED", "CVFL 50"];

    /// Send the lines of `saved` that differ from `fake`, as [`write()`] does. Returns the result
    /// and the lines that `fake` got.
    async fn send_to(fake: &FakeLink, saved: &[String]) -> (Result<AuroPass, Fail>, Vec<String>) {
        let allow = denon_allow();
        let list = with_detour(
            &HEAD_QUERIES,
            saved,
            &allow,
            differing(saved, &fake.lines()),
        );
        let result = send(fake, &allow, &HEAD_QUERIES, saved, &list, &fake.lines()).await;
        (result, fake.sent.take())
    }

    /// The saved filter line goes after the last line that changes a speaker setting, also after
    /// subwoofer off: the filter is still off when these lines are sent, so they are not held
    /// back. A filter line that turns the filter off stays where it is.
    #[tokio::test]
    async fn a_line_that_selects_a_dirac_filter_is_sent_after_the_speaker_lines() {
        let allow = denon_allow();
        let lines = owned(&[
            "PSSWL 50",
            "PSDIRAC 2",
            "CVFL 50",
            "PSRSTR OFF",
            "PSSWR OFF",
            "DIM OFF",
        ]);
        let order = send_order(&lines, &allow);
        let expected = [
            "PSSWL 50",
            "CVFL 50",
            "PSRSTR OFF",
            "PSSWR OFF",
            "PSDIRAC 2",
            "DIM OFF",
        ];
        assert_eq!(expected.to_vec(), order);
        let fake = FakeLink::new(&["PSDIRAC OFF"]);
        send_range(&fake, &order, 0..order.len())
            .await
            .map_err(|e| e.msg)
            .expect("sent");
        assert_eq!(fake.sent.take(), expected);
        for line in &expected {
            assert!(!fake.held.borrow().holds(line), "{line}");
        }
        let lines = owned(&["PSDIRAC OFF", "CVFL 50", "PSSWL 50"]);
        assert_eq!(
            vec!["PSDIRAC OFF", "CVFL 50", "PSSWL 50"],
            send_order(&lines, &allow)
        );
    }

    /// The receiver is asked right before each line. A filter that is active at the start holds
    /// the speaker settings back, also the ones before the saved filter line, and a later send
    /// gets them through once the filter is off.
    #[tokio::test]
    async fn a_speaker_line_is_held_back_while_a_dirac_filter_is_active() {
        let allow = denon_allow();
        let fake = FakeLink::new(&["PSDIRAC 1"]);
        let lines = owned(&["PSSWL 50", "PSRSTR OFF", "PSDIRAC 2", "CVFL 50"]);
        let order = send_order(&lines, &allow);
        assert_eq!(
            vec!["PSSWL 50", "PSRSTR OFF", "CVFL 50", "PSDIRAC 2"],
            order
        );
        send_range(&fake, &order, 0..order.len())
            .await
            .map_err(|e| e.msg)
            .expect("sent");
        assert_eq!(fake.sent.take(), ["PSRSTR OFF", "PSDIRAC 2"]);
        {
            let held = fake.held.borrow();
            assert!(held.holds("PSSWL 50") && held.holds("CVFL 50"));
            assert!(!held.holds("PSRSTR OFF") && !held.holds("PSDIRAC 2"));
        }
        let retry = ["PSDIRAC OFF", "CVFL 50"];
        send_range(&fake, &retry, 0..retry.len())
            .await
            .map_err(|e| e.msg)
            .expect("sent");
        assert_eq!(fake.sent.take(), ["PSDIRAC OFF", "CVFL 50"]);
        let held = fake.held.borrow();
        assert!(held.holds("PSSWL 50") && !held.holds("CVFL 50"));
    }

    #[tokio::test]
    async fn auro_lines_are_sent_in_an_auro_mode_and_read_there() {
        let fake = FakeLink::new(&["PSAUROPR SMA", "CVFL 49"]);
        let saved = owned(&AURO_SAVED);
        let (result, sent) = send_to(&fake, &saved).await;
        assert_eq!(
            sent,
            ["MSAURO3D", "PSAUROPR MED", "MSSTEREO", "CVFL 50"],
            "the saved sound mode goes back right after the Auro lines"
        );
        assert_eq!(
            result.map_err(|e| e.msg),
            Ok(AuroPass::Read {
                asked: vec!["PSAUROPR ?"],
                lines: owned(&["PSAUROPR MED"]),
            })
        );
    }

    #[test]
    fn the_file_source_plan_sends_nothing_without_a_volume_at_or_below_the_limit() {
        let owned = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let same = owned(&["SITV", "PSBAS 50"]);
        let marked = owned(&["#SITV", "PSBAS 50"]);
        for lines in [&same, &marked] {
            for is_now in [true, false] {
                let plan = |start| file_source_plan(lines, true, start, |_| is_now).err();
                assert_eq!(
                    Some(VOLUME_NOT_KNOWN.to_owned()),
                    plan(None),
                    "{lines:?}, selected: {is_now}"
                );
                assert_eq!(
                    Some(VOLUME_TOO_HIGH.to_owned()),
                    plan(Some(checks::MAX_VOLUME + 0.5)),
                    "{lines:?}, selected: {is_now}"
                );
            }
            assert!(matches!(
                file_source_plan(lines, true, Some(checks::MAX_VOLUME), |_| true),
                Ok(FileSource::Never)
            ));
            assert_eq!(
                Some("the main zone is not on".to_owned()),
                file_source_plan(lines, false, Some(checks::MAX_VOLUME), |_| true).err()
            );
        }
        assert!(matches!(
            file_source_plan(&same, true, Some(40.0), |_| false),
            Ok(FileSource::SetBack { start, .. }) if start == 40.0
        ));
        assert_eq!(
            Some(
                "the start source TV is not selected, and this file does not set it back"
                    .to_owned()
            ),
            file_source_plan(&marked, true, Some(40.0), |_| false).err()
        );
    }

    #[test]
    fn the_set_back_of_the_file_needs_a_known_volume_at_or_below_the_limit() {
        assert_eq!(Err(VOLUME_NOT_KNOWN), set_back_volume(None));
        assert_eq!(
            Err(VOLUME_TOO_HIGH),
            set_back_volume(Some(checks::MAX_VOLUME + 0.5))
        );
        assert_eq!(Err(VOLUME_TOO_HIGH), set_back_volume(Some(98.0)));
        assert_eq!(
            Ok(checks::MAX_VOLUME),
            set_back_volume(Some(checks::MAX_VOLUME))
        );
        assert_eq!(Ok(0.0), set_back_volume(Some(0.0)));
        assert_eq!(Ok(25.5), set_back_volume(Some(25.5)));
    }

    #[tokio::test]
    async fn no_detour_without_a_known_volume_at_or_below_the_limit() {
        for volume in [Some(checks::MAX_VOLUME + 0.5), None] {
            let fake = FakeLink {
                volume,
                ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
            };
            let saved = owned(&AURO_SAVED);
            let (result, sent) = send_to(&fake, &saved).await;
            assert_eq!(
                sent,
                ["CVFL 50"],
                "{volume:?}: the receiver has the sound mode"
            );
            let why = match volume {
                Some(_) => "the volume 40.5 is above the limit 40",
                None => "the volume is not known: no answer",
            };
            assert_eq!(
                result.map_err(|e| e.msg),
                Ok(AuroPass::Refused {
                    why: why.to_owned(),
                    lines: owned(&["PSAUROPR MED"]),
                })
            );
        }
        // A sound mode that differs is sent without the detour.
        let fake = FakeLink {
            volume: None,
            ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
        };
        fake.mode.replace("DOLBY DIGITAL".to_owned());
        let saved = owned(&AURO_SAVED);
        let (result, sent) = send_to(&fake, &saved).await;
        assert_eq!(sent, ["MSSTEREO", "CVFL 50"]);
        assert!(matches!(result, Ok(AuroPass::Refused { .. })));
        // At the limit the detour is made.
        let fake = FakeLink {
            volume: Some(checks::MAX_VOLUME),
            ..FakeLink::new(&["PSAUROPR SMA"])
        };
        let (_, sent) = send_to(&fake, &owned(&AURO_SAVED[..2])).await;
        assert_eq!(sent, ["MSAURO3D", "PSAUROPR MED", "MSSTEREO"]);
    }

    #[tokio::test]
    async fn an_error_in_the_detour_still_sends_the_saved_sound_mode() {
        let fake = FakeLink {
            auro_fails: true,
            ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
        };
        let (result, sent) = send_to(&fake, &owned(&AURO_SAVED)).await;
        assert_eq!(
            result.map_err(|e| e.msg),
            Err("the connection ended".to_owned())
        );
        assert_eq!(sent, ["MSAURO3D", "PSAUROPR MED", "MSSTEREO"]);
        assert_eq!(*fake.mode.borrow(), "STEREO");
        // The send of the saved sound mode fails too: the error names both.
        let fake = FakeLink {
            auro_fails: true,
            back_fails: true,
            ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
        };
        let (result, sent) = send_to(&fake, &owned(&AURO_SAVED)).await;
        assert_eq!(
            result.map_err(|e| e.msg),
            Err(
                "the connection ended. The saved sound mode MSSTEREO was not sent back: the \
                 sound mode was not sent"
                    .to_owned()
            )
        );
        assert_eq!(sent, ["MSAURO3D", "PSAUROPR MED", "MSSTEREO"]);
    }

    #[tokio::test]
    async fn a_failed_send_of_the_saved_sound_mode_after_the_detour_names_it() {
        let fake = FakeLink {
            back_fails: true,
            ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
        };
        let (result, sent) = send_to(&fake, &owned(&AURO_SAVED)).await;
        assert_eq!(
            result.map_err(|e| e.msg),
            Err(
                "The saved sound mode MSSTEREO was not sent back: the sound mode was not sent"
                    .to_owned()
            )
        );
        assert_eq!(
            sent,
            ["MSAURO3D", "PSAUROPR MED", "MSSTEREO"],
            "no line after the failed sound mode"
        );
    }

    #[tokio::test]
    async fn no_detour_for_a_saved_sound_mode_that_cannot_be_selected() {
        let fake = FakeLink::new(&["PSAUROPR SMA"]);
        let saved = owned(&["MSNEW MODE", "PSAUROPR MED"]);
        let (result, sent) = send_to(&fake, &saved).await;
        assert!(sent.is_empty(), "{sent:?}");
        assert_eq!(
            result.map_err(|e| e.msg),
            Ok(AuroPass::Refused {
                why: "the library cannot select the saved sound mode MSNEW MODE".to_owned(),
                lines: owned(&["PSAUROPR MED"]),
            })
        );
        assert_eq!(*fake.mode.borrow(), "STEREO");
    }

    #[tokio::test]
    async fn no_auro_line_is_sent_without_a_saved_sound_mode() {
        let fake = FakeLink::new(&["PSAUROPR SMA", "CVFL 49"]);
        let (result, sent) = send_to(&fake, &owned(&AURO_SAVED[1..])).await;
        assert_eq!(sent, ["CVFL 50"]);
        assert_eq!(
            result.map_err(|e| e.msg),
            Ok(AuroPass::Refused {
                why: NO_SAVED_MODE.to_owned(),
                lines: owned(&["PSAUROPR MED"]),
            })
        );
    }

    #[tokio::test]
    async fn each_way_into_an_auro_mode_sends_the_auro_lines_only_there() {
        // The saved sound mode is an Auro mode that the receiver does not take.
        let fake = FakeLink {
            no_auro: true,
            ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
        };
        let saved = owned(&["MSAURO3D", "PSAUROPR MED", "CVFL 50"]);
        let (result, sent) = send_to(&fake, &saved).await;
        assert_eq!(sent, ["MSAURO3D", "CVFL 50"]);
        assert_eq!(
            result.map_err(|e| e.msg),
            Ok(AuroPass::NotReported(owned(&["PSAUROPR MED"])))
        );
        // The receiver is in an Auro mode: no allow line, the saved sound mode goes back.
        let fake = FakeLink::new(&["PSAUROPR SMA", "CVFL 49"]);
        fake.mode.replace("AURO3D".to_owned());
        let (result, sent) = send_to(&fake, &owned(&AURO_SAVED)).await;
        assert_eq!(sent, ["PSAUROPR MED", "MSSTEREO", "CVFL 50"]);
        assert!(matches!(result, Ok(AuroPass::Read { .. })));
        assert_eq!(*fake.mode.borrow(), "STEREO");
    }

    #[tokio::test]
    async fn the_waits_follow_the_sound_mode_lines() {
        const READ: Duration = Duration::from_secs(1);
        // Detour: the allow line and the saved sound mode are each followed by more lines.
        let fake = FakeLink::new(&["PSAUROPR SMA", "CVFL 49"]);
        let (_, sent) = send_to(&fake, &owned(&AURO_SAVED)).await;
        assert_eq!(sent, ["MSAURO3D", "PSAUROPR MED", "MSSTEREO", "CVFL 50"]);
        assert_eq!(
            fake.pauses.take(),
            [(1, SLOW_WAIT), (1, AURO_SETTLE), (2, READ), (3, SLOW_WAIT)]
        );
        // An error in the detour: no wait after the saved sound mode, nothing follows it.
        let fake = FakeLink {
            auro_fails: true,
            ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
        };
        let (_, sent) = send_to(&fake, &owned(&AURO_SAVED)).await;
        assert_eq!(sent, ["MSAURO3D", "PSAUROPR MED", "MSSTEREO"]);
        assert_eq!(fake.pauses.take(), [(1, SLOW_WAIT), (1, AURO_SETTLE)]);
        // No way into an Auro mode: the saved sound mode is followed by the other lines.
        let fake = FakeLink {
            volume: None,
            ..FakeLink::new(&["PSAUROPR SMA", "CVFL 49"])
        };
        fake.mode.replace("DOLBY DIGITAL".to_owned());
        let (_, sent) = send_to(&fake, &owned(&AURO_SAVED)).await;
        assert_eq!(sent, ["MSSTEREO", "CVFL 50"]);
        assert_eq!(fake.pauses.take(), [(1, SLOW_WAIT)]);
    }

    #[tokio::test]
    async fn the_lines_before_the_auro_lines_go_first_with_their_waits() {
        // The input mode is a query of [`EARLY`]: it comes before the sound mode, and it is a line
        // of [`changes_sound`].
        let queries = Queries::for_commands(&current(), ["SDHDMI"]);
        let saved = owned(&["SDHDMI", "MSSTEREO", "PSAUROPR MED", "CVFL 50"]);
        let fake = FakeLink::new(&["SDAUTO", "PSAUROPR SMA", "CVFL 49"]);
        let allow = denon_allow();
        let list = with_detour(&queries, &saved, &allow, differing(&saved, &fake.lines()));
        let result = send(&fake, &allow, &queries, &saved, &list, &fake.lines()).await;
        assert!(
            matches!(result, Ok(AuroPass::Read { .. })),
            "{:?}",
            result.map_err(|e| e.msg)
        );
        assert_eq!(
            fake.sent.take(),
            ["SDHDMI", "MSAURO3D", "PSAUROPR MED", "MSSTEREO", "CVFL 50"]
        );
        assert_eq!(
            fake.pauses.take(),
            [
                (1, SLOW_WAIT),
                (2, SLOW_WAIT),
                (2, AURO_SETTLE),
                (3, Duration::from_secs(1)),
                (4, SLOW_WAIT),
            ]
        );
    }

    /// What the fake receiver does in one pass of [`auro_lines_get_one_outcome`].
    #[derive(Clone, Copy, Debug)]
    enum Act {
        /// The receiver takes the lines.
        Normal,
        /// The volume is above [`checks::MAX_VOLUME`].
        Loud,
        /// The volume is not known.
        NoVolume,
        /// The receiver does not report an Auro sound mode.
        NoAuro,
        /// The receiver does not take the Auro lines.
        Ignores,
        /// The read in the Auro mode has no Auro answers. The receiver takes the lines.
        Late,
        /// As [`Act::Late`], but the receiver does not take the Auro lines.
        LateIgnored,
        /// The send of an Auro line fails.
        Fails,
        /// The receiver does not leave the Auro mode.
        Stays,
    }

    impl Act {
        fn apply(self, fake: &mut FakeLink) {
            fake.volume = match self {
                Self::Loud => Some(50.0),
                Self::NoVolume => None,
                _ => Some(30.0),
            };
            fake.no_auro = matches!(self, Self::NoAuro);
            fake.ignores = matches!(self, Self::Ignores | Self::LateIgnored);
            fake.late = matches!(self, Self::Late | Self::LateIgnored);
            fake.auro_fails = matches!(self, Self::Fails);
            fake.stays = matches!(self, Self::Stays);
        }
    }

    /// The passes of [`write()`] with [`AuroJudge`]: one pass for each act of `acts`, while lines
    /// are missed. Returns the number of passes and the [`Missed::Lines`] after the last read.
    async fn judged(
        fake: &mut FakeLink,
        saved: &[String],
        acts: &[Act],
    ) -> Result<(usize, Missed), Fail> {
        let allow = denon_allow();
        let mut judge = AuroJudge::default();
        let mut list = with_detour(
            &HEAD_QUERIES,
            saved,
            &allow,
            differing(saved, &fake.lines()),
        );
        let mut passes = 0;
        for act in acts {
            if list.is_empty() {
                break;
            }
            act.apply(fake);
            let now = fake.lines();
            judge.add(send(&*fake, &allow, &HEAD_QUERIES, saved, &list, &now).await?);
            passes += 1;
            let missed = judge.missed(&HEAD_QUERIES, saved, &fake.lines());
            list = with_detour(&HEAD_QUERIES, saved, &allow, missed);
        }
        let now = fake.lines();
        Ok((
            passes,
            Missed::Lines {
                lines: judge.missed(&HEAD_QUERIES, saved, &now),
                late: Vec::new(),
                auro: judge.end(&HEAD_QUERIES, &allow, saved, &now),
                kept_on: KeptOn::default(),
            },
        ))
    }

    /// The expected end of [`judged`]: the passes, the sound mode notes, the number of Auro lines
    /// that were not sent, the note, and the lines that keep the file.
    struct Expect {
        passes: usize,
        sound: &'static [&'static str],
        unsent: usize,
        note: String,
        lines: &'static [&'static str],
    }

    /// A case of [`auro_lines_get_one_outcome`]: the start values of the fake receiver, the saved
    /// lines, the acts, and the expected end or error.
    type Row = (
        &'static [&'static str],
        &'static [&'static str],
        &'static [Act],
        Result<Expect, &'static str>,
    );

    #[tokio::test]
    async fn auro_lines_get_one_outcome() {
        use Act::*;
        let refused = |why: &str| format!(". The Auro lines were not sent: {why}");
        let loud = refused("the volume 50 is above the limit 40");
        let unknown = refused("the volume is not known: no answer");
        let not_reported = format!("{AURO_NOT_REPORTED}[\"PSAUROPR MED\"]");
        let fine = |passes| {
            Ok(Expect {
                passes,
                sound: &[],
                unsent: 0,
                note: String::new(),
                lines: &[],
            })
        };
        let missed = |passes, note: &str| {
            Ok(Expect {
                passes,
                sound: &[],
                unsent: 0,
                note: note.to_owned(),
                lines: &["PSAUROPR MED"],
            })
        };
        let note = |passes| {
            Ok(Expect {
                passes,
                sound: &[],
                unsent: 1,
                note: not_reported.clone(),
                lines: &[],
            })
        };
        let stayed = |passes| {
            Ok(Expect {
                passes,
                sound: &[],
                unsent: 0,
                note: AURO_STAYED.to_owned(),
                lines: &["MSSTEREO"],
            })
        };
        let failed = || Err("the connection ended");
        let start: &[&str] = &["PSAUROPR SMA", "CVFL 49"];
        let saved: &[&str] = &AURO_SAVED;
        let no_mode: &[&str] = &AURO_SAVED[1..];
        let in_auro: &[&str] = &["MSAURO3D", "PSAUROPR SMA", "CVFL 49"];
        let auro_mode: &[&str] = &["MSAURO3D", "PSAUROPR MED", "CVFL 50"];
        let new_mode: &[&str] = &["MSNEW MODE", "PSAUROPR MED"];
        let rows: Vec<Row> = vec![
            // No detour needed.
            (&["PSAUROPR MED", "CVFL 49"], saved, &[Normal], fine(1)),
            // Read taken.
            (start, saved, &[Normal], fine(1)),
            // Not reported: a note, no retry.
            (start, saved, &[NoAuro], note(1)),
            // Error in the detour.
            (start, saved, &[Fails], failed()),
            // A read without an answer is judged by the last read.
            (start, saved, &[Late], fine(1)),
            (start, saved, &[LateIgnored, Normal], fine(2)),
            (start, saved, &[LateIgnored, LateIgnored], missed(2, "")),
            // Refused by the volume, then each retry.
            (start, saved, &[Loud, Normal], fine(2)),
            (start, saved, &[Loud, Loud], missed(2, &loud)),
            (start, saved, &[Loud, NoVolume], missed(2, &unknown)),
            (start, saved, &[Loud, NoAuro], note(2)),
            (start, saved, &[Loud, Ignores], missed(2, "")),
            (start, saved, &[Loud, Late], fine(2)),
            (start, saved, &[Loud, LateIgnored], missed(2, "")),
            (start, saved, &[Loud, Fails], failed()),
            (start, saved, &[Loud, Stays], stayed(2)),
            // Refused for an unknown volume.
            (start, saved, &[NoVolume, Normal], fine(2)),
            (start, saved, &[NoVolume, NoVolume], missed(2, &unknown)),
            // Read not taken, then each retry. A read answer decides over a later pass that did
            // not send the line.
            (start, saved, &[Ignores, Normal], fine(2)),
            (start, saved, &[Ignores, Loud], missed(2, &loud)),
            (start, saved, &[Ignores, NoVolume], missed(2, &unknown)),
            (
                start,
                saved,
                &[Ignores, NoAuro],
                missed(2, &refused(RETRY_NOT_REPORTED)),
            ),
            // The Auro read had no answer, and the retry got no Auro report: as above.
            (
                start,
                saved,
                &[LateIgnored, NoAuro],
                missed(2, &refused(RETRY_NOT_REPORTED)),
            ),
            (start, saved, &[Ignores, Ignores], missed(2, "")),
            (start, saved, &[Ignores, Late], fine(2)),
            (start, saved, &[Ignores, LateIgnored], missed(2, "")),
            (start, saved, &[Ignores, Fails], failed()),
            (start, saved, &[Ignores, Stays], stayed(2)),
            // Stayed in Auro: the retry sends only the saved sound mode.
            (start, saved, &[Stays, Normal], fine(2)),
            (start, saved, &[Stays, Stays], stayed(2)),
            // Refused: the saved sound mode cannot be selected. The retry is refused again.
            (
                start,
                new_mode,
                &[Normal, Normal],
                Ok(Expect {
                    passes: 2,
                    sound: &["MSNEW MODE"],
                    unsent: 0,
                    note: refused("the library cannot select the saved sound mode MSNEW MODE"),
                    lines: &["PSAUROPR MED"],
                }),
            ),
            // No saved sound mode. The retry is refused again.
            (
                start,
                no_mode,
                &[Normal, Normal],
                missed(2, &refused(NO_SAVED_MODE)),
            ),
            // No saved sound mode, but the receiver is in an Auro mode: the lines are sent and
            // read there.
            (in_auro, no_mode, &[Normal], fine(1)),
            (in_auro, no_mode, &[Ignores, Normal], fine(2)),
            (in_auro, no_mode, &[Ignores, Ignores], missed(2, "")),
            (in_auro, no_mode, &[LateIgnored, LateIgnored], missed(2, "")),
            (in_auro, no_mode, &[Fails], failed()),
            // The receiver is in an Auro mode, the saved sound mode is not: no allow line, the
            // saved sound mode goes back after the Auro lines. The volume is checked too.
            (in_auro, saved, &[Normal], fine(1)),
            (in_auro, saved, &[Loud, Loud], missed(2, &loud)),
            (in_auro, saved, &[NoVolume, Normal], fine(2)),
            // A saved sound mode that the library cannot select: refused, the receiver stays in
            // its Auro mode.
            (
                in_auro,
                new_mode,
                &[Normal, Normal],
                Ok(Expect {
                    passes: 2,
                    sound: &[],
                    unsent: 0,
                    note: format!(
                        "{}{AURO_STAYED}",
                        refused("the library cannot select the saved sound mode MSNEW MODE")
                    ),
                    lines: &["MSNEW MODE", "PSAUROPR MED"],
                }),
            ),
            (in_auro, saved, &[Ignores, Ignores], missed(2, "")),
            (in_auro, saved, &[Fails], failed()),
            // The saved sound mode is an Auro mode: it is sent first. The retry finds the receiver
            // in the Auro mode.
            (start, auro_mode, &[Normal], fine(1)),
            (start, auro_mode, &[Ignores, Normal], fine(2)),
            (start, auro_mode, &[Ignores, Ignores], missed(2, "")),
            (start, auro_mode, &[Fails], failed()),
            // The receiver does not take the saved Auro mode: the Auro lines are a note, and so is
            // the sound mode.
            (
                start,
                auro_mode,
                &[NoAuro, NoAuro],
                Ok(Expect {
                    passes: 2,
                    sound: &["MSAURO3D"],
                    unsent: 1,
                    note: not_reported.clone(),
                    lines: &[],
                }),
            ),
        ];
        for (start, saved, acts, expect) in rows {
            // A sound mode line of `start` sets the sound mode of the fake receiver.
            let (mode, values): (Vec<&str>, Vec<&str>) =
                start.iter().partition(|line| line.starts_with(SOUND_MODE));
            let mut fake = FakeLink::new(&values);
            if let Some(mode) = mode.first() {
                fake.mode.replace(mode[SOUND_MODE.len()..].to_owned());
            }
            let result = judged(&mut fake, &owned(saved), acts).await;
            let case = format!("{start:?} {saved:?} {acts:?}");
            let ((passes, mut missed), expect) = match (result, expect) {
                (Ok(result), Ok(expect)) => (result, expect),
                (Err(e), Err(expect)) => {
                    assert_eq!(e.msg, expect, "{case}");
                    continue;
                }
                (result, _) => panic!("{case}: {:?}", result.map(|(p, _)| p).map_err(|e| e.msg)),
            };
            assert_eq!(passes, expect.passes, "{case}");
            let notes = missed.take_notes();
            assert_eq!(notes.sound, expect.sound, "{case}");
            assert_eq!(notes.unsent, expect.unsent, "{case}");
            assert_eq!(notes.note, expect.note, "{case}");
            assert_eq!(
                missed.into_lines(),
                expect.lines,
                "{case}: the lines that keep the file"
            );
        }
    }

    #[test]
    fn the_detour_adds_the_saved_sound_mode_in_its_place() {
        let allow = denon_allow();
        let saved = owned(&["MSSTEREO", "PSAUROST 4", "PSAUROPR MED", "CVFL 50"]);
        // The list of a retry is not in the order of the queries.
        let list = with_detour(
            &HEAD_QUERIES,
            &saved,
            &allow,
            owned(&["CVFL 50", "PSAUROPR MED"]),
        );
        assert_eq!(list, ["MSSTEREO", "PSAUROPR MED", "CVFL 50"]);
        assert_eq!(
            send_order(&list, &allow),
            ["MSAURO3D", "PSAUROPR MED", "MSSTEREO", "CVFL 50"]
        );
        // A saved Auro mode allows the Auro lines: no detour.
        let saved = owned(&["MSAURO2DSURR", "PSAUROPR MED", "CVFL 50"]);
        let list = with_detour(
            &HEAD_QUERIES,
            &saved,
            &allow,
            owned(&["CVFL 50", "PSAUROPR MED"]),
        );
        assert_eq!(list, ["PSAUROPR MED", "CVFL 50"]);
        let list = owned(&["MSAURO-3D", "PSAUROPR MED"]);
        assert_eq!(send_order(&list, &allow), ["MSAURO-3D", "PSAUROPR MED"]);
    }

    #[test]
    fn a_retry_makes_the_detour_again() {
        let allow = denon_allow();
        let saved = owned(&AURO_SAVED);
        let retry = with_detour(&HEAD_QUERIES, &saved, &allow, owned(&["PSAUROPR MED"]));
        assert_eq!(
            send_order(&retry, &allow),
            ["MSAURO3D", "PSAUROPR MED", "MSSTEREO"]
        );
        // The receiver stayed in the Auro mode: the retry sends the saved sound mode again.
        assert_eq!(
            with_detour(&HEAD_QUERIES, &saved, &allow, owned(&["MSSTEREO"])),
            ["MSSTEREO"]
        );
    }

    #[test]
    fn a_saved_sound_mode_is_selected_by_its_group() {
        let text = |line| {
            let mut out = String::new();
            command_of(line).map(|command| {
                command
                    .write_line(Brand::Denon, Zone::Main, &mut out)
                    .map(|()| out.trim_end().to_owned())
            })
        };
        assert_eq!(
            text("MSDOLBY AUDIO-DSUR").map(Result::ok),
            Some(Some("MSDOLBY DIGITAL".to_owned()))
        );
        assert_eq!(
            text("MSNEURAL").map(Result::ok),
            Some(Some("MSDTS SURROUND".to_owned()))
        );
        assert_eq!(
            text("MSAURO-3D").map(Result::ok),
            Some(Some("MSAURO3D".to_owned()))
        );
        assert!(text("MSALL ZONE STEREO").is_none(), "no sound mode code");
        assert!(text("MSNEW MODE").is_none(), "not known");
        assert_eq!(
            text("PSAUROPR MED").map(Result::ok),
            Some(Some("PSAUROPR MED".to_owned()))
        );
    }

    #[test]
    fn the_receiver_left_in_auro_is_found_in_the_read() {
        let allow = denon_allow();
        let saved = owned(&["MSSTEREO", "PSAUROPR MED"]);
        assert!(left_in_auro(&allow, &saved, &owned(&["MSAURO3D"])));
        assert!(!left_in_auro(&allow, &saved, &owned(&["MSSTEREO"])));
        assert!(!left_in_auro(&allow, &saved, &[]), "no sound mode read");
        let auro = owned(&["MSAURO2DSURR"]);
        assert!(!left_in_auro(&allow, &auro, &owned(&["MSAURO3D"])));
    }

    #[test]
    fn nested_blockers_are_restored_once_inner_first() {
        let allow = allow_lines(Brand::Denon).unwrap_or_else(|e| panic!("{}", e.msg));
        let lines = [
            "PSDIRAC 2",
            "PSDYNEQ OFF",
            "PSREFLEV 5",
            "PSTONE CTRL OFF",
            "PSBAS 50",
            "CVFL 50",
        ]
        .map(String::from);
        let order = send_order(&lines, &allow);
        assert_eq!(
            vec![
                "PSDIRAC OFF",
                "PSDYNEQ ON",
                "PSREFLEV 5",
                "PSDYNEQ OFF",
                "PSTONE CTRL ON",
                "PSBAS 50",
                "PSTONE CTRL OFF",
                "CVFL 50",
                "PSDIRAC 2"
            ],
            order
        );
        for saved in ["PSDIRAC 2", "PSDYNEQ OFF", "PSTONE CTRL OFF"] {
            assert_eq!(1, order.iter().filter(|line| **line == saved).count());
        }
        // A blocked line needs the saved lines of all its blockers.
        let now = [
            "PSDIRAC 2",
            "PSDYNEQ OFF",
            "PSREFLEV 0",
            "PSTONE CTRL OFF",
            "PSBAS 50",
            "CVFL 50",
        ]
        .map(String::from);
        assert_eq!(
            vec!["PSDIRAC 2", "PSDYNEQ OFF", "PSREFLEV 5"],
            with_detour(
                &HEAD_QUERIES,
                &lines,
                &denon_allow(),
                differing(&lines, &now)
            )
        );
        let now = [
            "PSDIRAC 2",
            "PSDYNEQ OFF",
            "PSREFLEV 5",
            "PSTONE CTRL OFF",
            "PSBAS 49",
            "CVFL 50",
        ]
        .map(String::from);
        assert_eq!(
            vec!["PSDIRAC 2", "PSTONE CTRL OFF", "PSBAS 50"],
            with_detour(
                &HEAD_QUERIES,
                &lines,
                &denon_allow(),
                differing(&lines, &now)
            )
        );
    }

    #[test]
    fn only_lines_that_differ_are_sent() {
        let lines = [
            "MSSTEREO",
            "PSDIRAC 2",
            "PSTONE CTRL OFF",
            "PSBAS 50",
            "CVFL 50",
        ]
        .map(String::from);
        let now = [
            "MSSTEREO",
            "PSDIRAC 2",
            "PSTONE CTRL OFF",
            "PSBAS 50",
            "CVFL 48",
        ]
        .map(String::from);
        assert_eq!(
            vec!["CVFL 50"],
            with_detour(
                &HEAD_QUERIES,
                &lines,
                &denon_allow(),
                differing(&lines, &now)
            )
        );
        // A different bass needs the Dirac and tone control lines.
        let now = [
            "MSSTEREO",
            "PSDIRAC 2",
            "PSTONE CTRL OFF",
            "PSBAS 49",
            "CVFL 50",
        ]
        .map(String::from);
        assert_eq!(
            vec!["PSDIRAC 2", "PSTONE CTRL OFF", "PSBAS 50"],
            with_detour(
                &HEAD_QUERIES,
                &lines,
                &denon_allow(),
                differing(&lines, &now)
            )
        );
        assert!(differing(&lines, &lines).is_empty());
    }

    #[test]
    fn tone_control_is_on_while_bass_and_treble_are_sent() {
        let allow = allow_lines(Brand::Denon).unwrap_or_else(|e| panic!("{}", e.msg));
        assert_eq!(
            allow.each_ref().map(|(_, line)| line.as_str()),
            [
                "PSDYNEQ ON",
                "PSTONE CTRL ON",
                "PSDIRAC OFF",
                "SSTTR ON",
                "MSAURO3D"
            ]
        );
        let lines = ["PSTONE CTRL OFF", "PSBAS 50", "PSTRE 48", "CVFL 50"].map(String::from);
        assert_eq!(
            vec![
                "PSTONE CTRL ON",
                "PSBAS 50",
                "PSTRE 48",
                "PSTONE CTRL OFF",
                "CVFL 50"
            ],
            send_order(&lines, &allow)
        );
        let lines = ["PSDIRAC 2", "PSMULTEQ:OFF", "PSTONE CTRL OFF", "PSBAS 50"].map(String::from);
        assert_eq!(
            vec![
                "PSDIRAC OFF",
                "PSMULTEQ:OFF",
                "PSTONE CTRL ON",
                "PSBAS 50",
                "PSTONE CTRL OFF",
                "PSDIRAC 2"
            ],
            send_order(&lines, &allow)
        );
        // A saved value that allows bass and treble is sent once.
        let lines = ["PSDIRAC OFF", "PSTONE CTRL ON", "PSBAS 50"].map(String::from);
        assert_eq!(
            vec!["PSDIRAC OFF", "PSTONE CTRL ON", "PSBAS 50"],
            send_order(&lines, &allow)
        );
        // Without a blocked line there is no detour. The filter line goes after the speaker line.
        let lines = ["PSDIRAC 2", "PSMULTEQ:OFF", "CVFL 50"].map(String::from);
        assert_eq!(
            vec!["PSMULTEQ:OFF", "CVFL 50", "PSDIRAC 2"],
            send_order(&lines, &allow)
        );
        // Without a speaker line after it, the filter line stays.
        let lines = ["CVFL 50", "PSDIRAC 2", "PSMULTEQ:OFF"].map(String::from);
        assert_eq!(
            vec!["CVFL 50", "PSDIRAC 2", "PSMULTEQ:OFF"],
            send_order(&lines, &allow)
        );
        // Tone control alone is blocked by the Dirac filter.
        let lines = ["PSDIRAC 2", "PSTONE CTRL OFF", "CVFL 50"].map(String::from);
        assert_eq!(
            vec!["PSDIRAC OFF", "PSTONE CTRL OFF", "CVFL 50", "PSDIRAC 2"],
            send_order(&lines, &allow)
        );
    }

    #[test]
    fn an_added_blocker_at_its_allow_value_is_not_sent_again() {
        let allow = denon_allow();
        let detour = |saved: &[&str], now: &[&str]| {
            let (saved, now) = (owned(saved), owned(now));
            with_detour(&HEAD_QUERIES, &saved, &allow, differing(&saved, &now))
        };
        assert_eq!(
            vec!["PSREFLEV 5"],
            detour(
                &["PSDIRAC OFF", "PSDYNEQ ON", "PSREFLEV 5"],
                &["PSDIRAC OFF", "PSDYNEQ ON", "PSREFLEV 0"]
            )
        );
        // Dynamic EQ saved off blocks the reference level: detour around it.
        let list = detour(
            &["PSDIRAC OFF", "PSDYNEQ OFF", "PSREFLEV 5"],
            &["PSDIRAC OFF", "PSDYNEQ OFF", "PSREFLEV 0"],
        );
        assert_eq!(vec!["PSDYNEQ OFF", "PSREFLEV 5"], list);
        assert_eq!(
            vec!["PSDYNEQ ON", "PSREFLEV 5", "PSDYNEQ OFF"],
            send_order(&list, &allow)
        );
        assert_eq!(
            vec!["PSBAS 50"],
            detour(
                &["PSDIRAC OFF", "PSTONE CTRL ON", "PSBAS 50"],
                &["PSDIRAC OFF", "PSTONE CTRL ON", "PSBAS 49"]
            )
        );
        // A blocker at its allow value that differs is sent. It can change Dynamic EQ, so Dynamic
        // EQ is sent again too.
        assert_eq!(
            vec!["PSDIRAC OFF", "PSDYNEQ ON", "PSREFLEV 5"],
            detour(
                &["PSDIRAC OFF", "PSDYNEQ ON", "PSREFLEV 5"],
                &["PSDIRAC 2", "PSDYNEQ ON", "PSREFLEV 0"]
            )
        );
    }

    #[test]
    fn an_inner_blocker_at_its_allow_value_is_restored_after_an_outer_detour() {
        let allow = denon_allow();
        let saved = owned(&["PSDIRAC 2", "PSDYNEQ ON", "PSREFLEV 5", "CVFL 50"]);
        let now = owned(&["PSDIRAC 2", "PSDYNEQ ON", "PSREFLEV 0", "CVFL 50"]);
        let list = with_detour(&HEAD_QUERIES, &saved, &allow, differing(&saved, &now));
        assert_eq!(vec!["PSDIRAC 2", "PSDYNEQ ON", "PSREFLEV 5"], list);
        assert_eq!(
            vec!["PSDIRAC OFF", "PSDYNEQ ON", "PSREFLEV 5", "PSDIRAC 2"],
            send_order(&list, &allow)
        );
        let saved = owned(&["PSDIRAC 2", "PSTONE CTRL ON", "PSBAS 50"]);
        let now = owned(&["PSDIRAC 2", "PSTONE CTRL ON", "PSBAS 49"]);
        let list = with_detour(&HEAD_QUERIES, &saved, &allow, differing(&saved, &now));
        assert_eq!(vec!["PSDIRAC 2", "PSTONE CTRL ON", "PSBAS 50"], list);
    }

    #[test]
    fn internet_radio_codes_are_the_same_source() {
        let now = owned(&["SIIRP"]);
        assert!(taken(&now, "SIIRADIO"));
        assert!(!not_start_source(true, Some("IRADIO"), &now));
        let now = owned(&["SIIRADIO"]);
        assert!(taken(&now, "SIIRP"));
        assert!(!not_start_source(true, Some("IRP"), &now));
        assert!(!taken(&now, "SIBD"));
        assert!(not_start_source(true, Some("BD"), &now));
        assert!(
            differing(
                &owned(&["SIIRADIO", "MSSTEREO"]),
                &owned(&["SIIRP", "MSSTEREO"])
            )
            .is_empty()
        );
    }

    #[test]
    fn an_end_line_is_never_a_value() {
        assert!(!is_list_end("PSDYNEQ ?", "PSDYNEQ END"));
        assert!(!sets_value("PSDYNEQ ?", "PSDYNEQ END"));
        assert!(!sets_value("CV?", "CVEND"));
        assert!(sets_value("PSDYNEQ ?", "PSDYNEQ ON"));
    }
}
