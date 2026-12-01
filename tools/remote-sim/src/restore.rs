// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Saves the receiver settings that the `simple_commands` check changes, and the source (see
//! [`mark_source`]), and sets them back. The saved lines are also written to a file. If a run stops
//! before the settings are set back, the next run sets them back at its start.

use crate::guard::{self, Switched};
use crate::oracle::{self, ANSWER_LIMIT, Oracle};
use crate::{Fail, Options, checks};
use denon_marantz::proto::telnet::{
    AnswerShape, EventZone, answer_prefix, answer_shape, answered_query, has_on_off_line,
    is_list_end, query_for_command, query_for_text,
};
use denon_marantz::proto::{BLOCK_RULES, BlockRule, Power, Volume};
use denon_marantz::{Ask, Avr, Brand, Command, Info, Query, Setting, Source, TelnetEvent, Zone};
use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

/// The file with the saved settings, in the repository folder. It exists only while settings are
/// changed.
pub static FILE: LazyLock<PathBuf> =
    LazyLock::new(|| crate::repo_root().join("remote-sim-restore.txt"));

/// Queries of the settings, in the order in which they are set back. The source goes first: some
/// settings are kept for each source. The sound mode goes next: it can change the sound settings.
/// The speaker preset goes before the Dirac filter: each preset has its own filter. The Dirac
/// filter goes before MultEQ, and the tone control before bass and treble. [`send_order`] changes
/// this order for the settings of the library block rules, and [`write()`] sends a source and a
/// speaker preset that differ first. A caller that does not set the source back marks the source
/// line with [`mark_source`].
/// [`Queries`] puts the queries of [`EARLY`] that the commands have and the receiver offers right
/// after the source, and adds the queries of the other commands at the end.
pub const HEAD: &[&str] = &[
    "SI?",
    "MS?",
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
    "PSAUROST ?",
    "PSAUROMODE ?",
    "PSAUROPR ?",
    "PSDIC ?",
    "PSDELAY ?",
    "PSDEL ?",
    "PSRSZ ?",
    "PSTONE CTRL ?",
    "PSBAS ?",
    "PSTRE ?",
    // The receiver takes the tactile channel only while the transducer is on.
    "CVTTR ?",
    "SSTTR ?",
    "SSTTRLEV ?",
    "SSTTRLPF ?",
    "CV?",
];

/// Queries of values that limit the sound modes: the input mode and the digital codec. When the
/// commands have them and the receiver offers them, [`Queries`] puts them right after the source,
/// in this order, so that they are set back before the sound mode.
const EARLY: &[&str] = &["SD?", "DC?"];

/// The queries that the tests and the checks with a fixed list use: only [`HEAD`].
pub static HEAD_QUERIES: Queries = Queries::head();

/// The queries of the saved settings, each once: the source, the offered queries of [`EARLY`],
/// the rest of [`HEAD`], then the other library queries of the commands that a check sends. The
/// answer lines are sorted and set back in this order, except that [`write()`] sends a source and
/// a speaker preset that differ first, each alone: the speaker preset goes right after the source,
/// before the input mode and the digital codec.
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
        list.extend_from_slice(rest);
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
    /// [`has_on_off_line`]), the on or off line and the `ON/OFF` toggle command have the part
    /// `ON/OFF`. Else, for a query whose answer has one line for each channel or subwoofer (see
    /// [`AnswerShape::PerChannel`] and [`AnswerShape::List`]), the part is the text before the
    /// space, for example the channel `CVFL` or the subwoofer `PSSWL2`. For all other lines the
    /// part is empty.
    fn answer_kind<'l>(&self, line: &'l str) -> Option<(usize, &'l str)> {
        self.position(line).map(|i| {
            let query = self.0[i];
            let part = if has_on_off_line(query)
                && line
                    .strip_prefix(answer_prefix(query))
                    .is_some_and(|rest| matches!(rest.trim_end(), " ON" | " OFF" | " ON/OFF"))
            {
                "ON/OFF"
            } else if matches!(
                answer_shape(query),
                AnswerShape::PerChannel | AnswerShape::List
            ) {
                line.split_once(' ').map_or(line, |(channel, _)| channel)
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
}

impl<'q> Saved<'q> {
    /// The lines `lines`, read with `queries`. The lines must be in the order of the queries:
    /// [`write()`] sends them in this order.
    pub fn new(queries: &'q Queries, lines: Vec<String>) -> Self {
        Self {
            queries,
            lines,
            late: Vec::new(),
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
/// [`changed_values`]: then it is not known which line is the value. Fails if the connection ends
/// during the read.
pub async fn read<'q>(avr: &Avr, part: &Part<'q>) -> Result<Saved<'q>, Fail> {
    let queries = part.queries;
    if part.asked.is_empty() {
        return Ok(Saved::new(queries, Vec::new()));
    }
    let mut events = avr.telnet_events();
    let asks: Vec<Ask<'_>> = part.asked.iter().map(|q| Ask::Raw(q)).collect();
    let mut wait = std::pin::pin!(oracle::ask_wait(avr, &asks, ANSWER_LIMIT));
    let mut lines: Vec<String> = Vec::new();
    let asked = loop {
        tokio::select! {
            biased;
            event = events.recv() => match event {
                Ok(event) => take_answer(part, &event, &mut lines),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break wait.as_mut().await?,
            },
            asked = wait.as_mut() => break asked?,
        }
    };
    // The library sends the event of a line before the wait can end, so the events of all
    // answers are here.
    loop {
        match events.try_recv() {
            Ok(event) => take_answer(part, &event, &mut lines),
            Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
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
        eprintln!("      {}", no_answer(&late));
    }
    lines.sort_by_cached_key(|line| queries.position(line));
    let changed = changed_values(queries, &lines);
    if !changed.is_empty() {
        let pairs: Vec<String> = changed
            .iter()
            .map(|(first, then)| format!("{first:?} then {then:?}"))
            .collect();
        return Err(Fail::skip(format!(
            "a value changed while the receiver was read: {}",
            pairs.join(", ")
        )));
    }
    Ok(Saved {
        queries,
        lines,
        late,
    })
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
    /// a query that its model or its mode does not have, for example `PSAUROPR ?` outside the
    /// Auro modes, a query with an on or off line (see [`has_on_off_line`]) can come without its
    /// value line, and a sleep timer that counts down is not saved. Source commands are always
    /// allowed: the caller has its own source rule.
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
/// the receiver is read again after each. The source line is sent with the mute guard (see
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
                if avr.snapshot().zone(Zone::Main).power != Some(Power::On) {
                    return Ok(Missed::NotSent(lines.to_vec(), ZONE_NOT_ON));
                }
                let target = line
                    .strip_prefix(SOURCE)
                    .and_then(source_code)
                    .and_then(Source::from_name)
                    .ok_or_else(|| Fail::new(format!("{line} has no known source code")))?;
                let switched = guard::select_telnet(avr, volume, &target, async || {
                    send(avr, &allow, std::slice::from_ref(line)).await?;
                    Ok(guard::Sent::Sent(()))
                })
                .await?;
                match switched {
                    Switched::Done(_) => {}
                    Switched::Back(why) => {
                        eprintln!("      {why}");
                        return Ok(Missed::NotSent(lines.to_vec(), SOURCE_LEVELS));
                    }
                    Switched::NotSent(why) => {
                        eprintln!("      {why}");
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
                send(avr, &allow, std::slice::from_ref(line)).await?;
            }
            tokio::time::sleep(SLOW_WAIT).await;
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
        });
    }
    // A source line is sent only alone, after the power check above: here the receiver lost the
    // source again, or did not report it.
    if changed.iter().any(|l| l.starts_with(SOURCE)) {
        return Ok(Missed::NotSent(lines.to_vec(), SOURCE_LOST));
    }
    send(avr, &allow, &changed).await?;
    // The lines can hold a line of [`changes_sound`], and the receiver is busy after many lines.
    tokio::time::sleep(SLOW_WAIT).await;
    let now = read(avr, &ask).await?;
    if not_start_source(marked, start, &now.lines) {
        return Ok(Missed::NotSent(lines.to_vec(), NOT_START_SOURCE));
    }
    let missed = differing(lines, &now.lines);
    if missed.is_empty() {
        return Ok(Missed::Lines {
            lines: missed,
            late: Vec::new(),
        });
    }
    // A busy receiver can answer too late, or ignore a line while it applies the source, the sound
    // mode or a speaker preset. Send the missed lines again and ask for them and the values they
    // can change, see [`retry_queries`]. The lines that [`with_detour`] adds are checked again too,
    // because the retry changes them. A Dirac change can change the values of
    // [`Setting::quiet_changes`], and a line of [`changes_sound`] can change all settings. A source
    // line is sent only alone, after the power check above.
    if missed.iter().any(|l| l.starts_with(SOURCE)) {
        return Ok(Missed::NotSent(lines.to_vec(), SOURCE_LOST));
    }
    let missed = with_detour(queries, lines, &allow, missed);
    send(avr, &allow, &missed).await?;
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
    Ok(source_lost(
        lines,
        lines
            .iter()
            .filter(|line| queries.query_of(line).is_some_and(|q| again.contains(q)))
            .filter(|line| !taken(&now.lines, line))
            .cloned()
            .collect(),
        now.late,
    ))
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
/// `late` of that read. If they hold a source line, the receiver lost the source in the retry:
/// all `lines` are [`Missed::NotSent`] with [`SOURCE_LOST`], as in the earlier steps of
/// [`write()`].
fn source_lost(lines: &[String], missed: Vec<String>, late: Vec<&'static str>) -> Missed {
    if missed.iter().any(|l| l.starts_with(SOURCE)) {
        Missed::NotSent(lines.to_vec(), SOURCE_LOST)
    } else {
        Missed::Lines {
            lines: missed,
            late,
        }
    }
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
/// needs them. An added line that is the allow line of its rule is left out again: the receiver
/// has it, and it already allows the blocked lines. It stays if `list` has a line of an outer rule
/// that blocks it (see [`detoured`]): that line can change it.
fn with_detour(
    queries: &Queries,
    lines: &[String],
    allow: &AllowLines,
    mut list: Vec<String>,
) -> Vec<String> {
    let mut added = false;
    // For each rule: an allow line was added.
    let mut added_allow = [false; RULES];
    for ((rule, allow_line), added_allow) in allow.iter().zip(&mut added_allow) {
        if list.iter().any(|line| blocked_by(rule, line))
            && let Some(line) = lines.iter().find(|line| sets(rule.by, line))
            && !list.contains(line)
        {
            *added_allow = line == allow_line;
            list.push(line.clone());
            added = true;
        }
    }
    if !added {
        return list;
    }
    // Outer rules first: an inner line at its allow value stays only if an outer line stays.
    for ((rule, allow_line), _) in allow.iter().zip(added_allow).rev().filter(|(_, a)| *a) {
        if !detoured(rule, allow, &list)
            && let Some(i) = list.iter().position(|line| line == allow_line)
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

/// Send `lines` in the order of [`send_order`]. Waits [`SLOW_WAIT`] after a line of
/// [`changes_sound`] when more lines follow, and 1 s after a Dirac line when a line follows that
/// the Dirac filter blocks, directly or through nested rules (see [`blocks`]).
async fn send(avr: &Avr, allow: &AllowLines, lines: &[String]) -> Result<(), Fail> {
    let order = send_order(lines, allow);
    for (i, line) in order.iter().enumerate() {
        avr.telnet_send(Zone::Main, Command::Raw(line)).await?;
        let rest = &order[i + 1..];
        if changes_sound(line) && !rest.is_empty() {
            tokio::time::sleep(SLOW_WAIT).await;
        }
        // The receiver may ignore the blocked settings while it changes the Dirac filter.
        if sets(Query::DiracFilter, line)
            && rest.iter().any(|line| {
                query_for_command(line).is_some_and(|query| blocks(Query::DiracFilter, query))
            })
        {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    Ok(())
}

/// The lines in the order to send them. The receiver ignores the settings that a rule of
/// [`detour_rules`] blocks while its setting `by` does not have the value that allows them. For
/// each rule of `allow` (see [`allow_lines`]), inner rules first: when a line that the rule blocks
/// (see [`blocked_by`]) comes after the line of `by`, and that line is not the allow line of the
/// rule, the line of `by` is replaced by the allow line, and is sent after the last line that the
/// rule blocks. So an inner setting goes back to its value before an outer one, while the outer
/// allow value is still in place.
fn send_order<'a>(lines: &'a [String], allow: &'a AllowLines) -> Vec<&'a str> {
    let mut order: Vec<&str> = lines.iter().map(String::as_str).collect();
    for (rule, allow) in allow {
        if let Some(last) = order.iter().rposition(|line| blocked_by(rule, line))
            && let Some(i) = order.iter().position(|line| sets(rule.by, line))
            && i < last
            && order[i] != allow
        {
            let saved = std::mem::replace(&mut order[i], allow);
            order.insert(last + 1, saved);
        }
    }
    order
}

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
     the mute failed, or the guard holds its mute), so no source was selected";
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
    /// keep [`FILE`]. Lines that were not sent are kept.
    fn take_sound_mode(&mut self) -> Vec<String> {
        match self {
            Self::Lines { lines, .. } => lines
                .extract_if(.., |line| line.starts_with(SOUND_MODE))
                .collect(),
            Self::NotSent(..) | Self::GuardStop { .. } => Vec::new(),
        }
    }

    /// The sound mode lines taken out (see [`Missed::take_sound_mode`]) and the note of
    /// [`Missed::late_note`]. The note is made first, so a late `MS?` is named also when the only
    /// missed line is a sound mode line.
    pub fn take_notes(&mut self) -> (Vec<String>, String) {
        let late = self.late_note();
        (self.take_sound_mode(), late)
    }

    /// A note that names the late queries of [`Missed::Lines`], to add after the missed lines.
    /// Empty if there are no late queries or no missed lines.
    pub fn late_note(&self) -> String {
        match self {
            Self::Lines { lines, late } if !lines.is_empty() && !late.is_empty() => {
                format!(". The receiver gave {}", no_answer(late))
            }
            _ => String::new(),
        }
    }

    /// All lines, sent or not.
    pub fn into_lines(self) -> Vec<String> {
        match self {
            Self::Lines { lines, .. } | Self::NotSent(lines, _) | Self::GuardStop { lines, .. } => {
                lines
            }
        }
    }
}

/// Text after a sound mode that the receiver did not take.
pub const SOUND_NOTE: &str = " (the input signal can limit the sound modes)";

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
/// the write, and after the write a volume above it or above the limit is lowered (see
/// [`lower_to`]). If that read fails, or it is above -40 dB, and the saved source differs from the
/// source now, nothing is sent, nothing is lowered and the file stays (see [`file_source`]). If it
/// fails and the source is the same, only a volume above the limit is lowered and the result says
/// so. The write itself is not watched: a rise is lowered only after it. The queries come from the
/// lines of the file and the receiver info, see [`Queries::for_lines`]. Returns what was done, with
/// the lines of the file that [`load`] leaves out: the lines of [`not_offered`] apart from the
/// lines that are never sent. `None` if there is nothing to set back. Without a connection the
/// lines that are left out are not known.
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
    let queries = Queries::for_lines(oracle.avr().info(), text.lines().map(str::trim_end));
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
            Err(why) => {
                oracle.close().await;
                return Ok(Err(why));
            }
        };
        let missed = write(oracle.avr(), &saved, source).await;
        let limit = start
            .as_ref()
            .map_or(checks::MAX_VOLUME, |s| s.min(checks::MAX_VOLUME));
        let mut volume = lower_to(&oracle, limit).await;
        if let Err(e) = start {
            volume += &format!(". The volume before the set back is not known: {e}");
        }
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
            let (sound, late) = missed.take_notes();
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
                let set = saved.sent_count().saturating_sub(sound.len());
                let mut note = if sound.is_empty() {
                    format!("{set} settings of the last run set back{volume}")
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
/// set back, on the scale of the Remote (dB plus 80), for the mute guard: without it, or above
/// [`checks::MAX_VOLUME`], no source is selected.
async fn file_source(
    oracle: &Oracle,
    opt: &Options,
    lines: &[String],
    start: Option<f64>,
) -> Result<SourceSend, String> {
    if let Some(why) = source_lines_refused(lines) {
        return Err(why.to_owned());
    }
    let state = oracle.state();
    let zone = state.zone(Zone::Main);
    if zone.power != Some(Power::On) {
        return Err("the main zone is not on".to_owned());
    }
    if lines.iter().any(|l| l.starts_with(MARKED_SOURCE)) {
        return match single_code(lines, MARKED_SOURCE) {
            Some(code) if Source::from_name(code).is_some_and(|s| state.main_source_is(&s)) => {
                Ok(SourceSend::Never)
            }
            Some(code) => Err(format!(
                "the start source {code} is not selected, and this file does not set it back"
            )),
            None => Err("no single saved source".to_owned()),
        };
    }
    match saved_source(lines).and_then(Source::from_name) {
        Some(saved) if state.main_source_is(&saved) => Ok(SourceSend::Never),
        None => Err("no single saved source".to_owned()),
        Some(saved) => match (checks::source_set_back(oracle, opt, &saved).await, start) {
            (Some(why), _) => Err(why),
            (None, Some(start)) if start <= checks::MAX_VOLUME => {
                Ok(SourceSend::Allowed { start })
            }
            (None, Some(_)) => Err(
                "the volume before the set back is above -40 dB, so the saved source is not selected"
                    .to_owned(),
            ),
            (None, None) => Err(
                "the volume before the set back is not known, so the saved source is not selected"
                    .to_owned(),
            ),
        },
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
    Info {
        host: "receiver".into(),
        receiver_type: denon_marantz::ReceiverType::AvrX2016,
        port: 8080,
        type_proof: denon_marantz::TypeProof::Read,
        update_method: denon_marantz::UpdateMethod::AppCommand,
        brand,
        manufacturer: None,
        model_name: None,
        serial_number: None,
        friendly_name: String::new(),
        comm_api_version: Some(version.into()),
        mac_address: None,
        dirac_live: true,
        tuner: denon_marantz::TunerInfo::Unknown,
        quick_select_count: None,
        queries: None,
        zones: vec![Zone::Main, Zone::Zone2, Zone::Zone3],
        zone_count: Some(3),
        features,
        ranges: denon_marantz::DeviceRanges::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        };
        assert!(nothing_missed.late_note().is_empty());
    }

    #[test]
    fn a_late_sound_mode_query_is_named() {
        let mut missed = Missed::Lines {
            lines: vec!["MSSTEREO".to_owned()],
            late: vec!["MS?"],
        };
        let (sound, late) = missed.take_notes();
        assert_eq!(sound, ["MSSTEREO"]);
        assert_eq!(
            late,
            ". The receiver gave no answer within 15 s to [\"MS?\"]"
        );
        assert!(missed.into_lines().is_empty());
    }

    #[test]
    fn a_source_line_in_the_last_read_stops_the_write() {
        let lines = vec!["SITV".to_owned(), "PSRSTR OFF".to_owned()];
        let missed = vec!["PSRSTR OFF".to_owned()];
        assert_eq!(
            source_lost(&lines, missed.clone(), vec!["PSRSTR ?"]),
            Missed::Lines {
                lines: missed,
                late: vec!["PSRSTR ?"]
            }
        );
        assert_eq!(
            source_lost(&lines, Vec::new(), Vec::new()),
            Missed::Lines {
                lines: Vec::new(),
                late: Vec::new()
            }
        );
        assert_eq!(
            source_lost(&lines, vec!["SITV".to_owned()], vec!["SI?"]),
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
        // The tactile channel is also in the `CV?` list, and goes back before the transducer.
        assert_eq!(Some("CVTTR ?"), query("CVTTR 50"));
        assert!(position("CVTTR ON").unwrap() < position("SSTTR OFF").unwrap());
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
        // The dialog level is a query of the Denon receivers of 2015.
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
        // The dialog level is a query of the Denon receivers of 2015.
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
        // The dialog level is a query only of the Denon receivers of 2015.
        let text = "SITV\nPSDIL ON\n#PSDIL 00\nMV80\nMUOFF\nMSQUICK1\nPSSWL 49\nPSSWL 50\nCVEND\n\
                    Z2PSBAS 50\n";
        let q = Queries::for_lines(&current(), text.lines());
        let (_, left_out) = super::load(&q, text);
        assert!(left_out.iter().any(|l| l == "Z2PSBAS 50"));
        assert_eq!(
            not_offered(&q, &left_out),
            ["PSDIL ON"],
            "not a marked line, the volume, the mute, a quick select, a second answer, an end line \
             or a line of another zone"
        );
        let saved = owned(&["SITV", "PSSWL 49"]);
        assert_eq!(
            lines_to_keep(&saved, &["PSDIL ON"]),
            Some(owned(&["#SITV", "PSDIL ON"])),
            "only the lost lines, on the start source"
        );
        assert_eq!(
            lines_to_keep(&owned(&["#SICD", "PSSWL 49"]), &["PSDIL ON"]),
            Some(owned(&["#SICD", "PSDIL ON"]))
        );
        assert_eq!(
            lines_to_keep(&saved, &[]),
            None,
            "nothing lost: the file is removed"
        );
        // A file written by `lines_to_keep`, read by a later run.
        let kept = "#SITV\nPSDIL ON\n";
        let offered = Queries::for_lines(&test_info(Brand::Denon, "0300", None), kept.lines());
        let (saved, left_out) = super::load(&offered, kept);
        assert_eq!(saved.lines(), ["#SITV", "PSDIL ON"]);
        assert_eq!(saved.sent_count(), 1);
        assert!(left_out.is_empty());
        let not_now = Queries::for_lines(&current(), kept.lines());
        let (saved, left_out) = super::load(&not_now, kept);
        assert_eq!(saved.lines(), ["#SITV"]);
        assert_eq!(not_offered(&not_now, &left_out), ["PSDIL ON"]);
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
        // A Marantz receiver has no surround back query, and a quick select is never asked.
        let q = Queries::for_lines(&test_info(Brand::Marantz, "0210", None), lines);
        assert_eq!(q.all()[HEAD.len()..], ["PSSWL ?", "PSNEURAL ?"]);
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
        for query in ["BTTX ?", "CVTTR ?", "PSDIL ?", "PSSWL ?"] {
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
                    for brand in [Brand::Denon, Brand::Marantz] {
                        assert_eq!(found.text(brand), Some(*query), "{query} {brand:?}");
                    }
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
        format!("{} {value}", text.trim_end_matches('?').trim_end())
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
                let lines = [blocker.clone(), blocked.clone(), "CVFL 50".to_owned()];
                assert_eq!(
                    vec![allow.as_str(), &blocked, &blocker, "CVFL 50"],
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
                "PSDIRAC 2",
                "CVFL 50"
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
            ["PSDYNEQ ON", "PSTONE CTRL ON", "PSDIRAC OFF"]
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
        // Without a blocked line the order stays.
        let lines = ["PSDIRAC 2", "PSMULTEQ:OFF", "CVFL 50"].map(String::from);
        assert_eq!(
            vec!["PSDIRAC 2", "PSMULTEQ:OFF", "CVFL 50"],
            send_order(&lines, &allow)
        );
        // Tone control alone is blocked by the Dirac filter.
        let lines = ["PSDIRAC 2", "PSTONE CTRL OFF", "CVFL 50"].map(String::from);
        assert_eq!(
            vec!["PSDIRAC OFF", "PSTONE CTRL OFF", "PSDIRAC 2", "CVFL 50"],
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
