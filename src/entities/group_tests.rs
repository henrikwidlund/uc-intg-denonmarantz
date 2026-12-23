// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the group tables: `Dirty::of` and the groups of each entity. A change of the receiver
//! must build every entity, and every part of an entity, that it changes. A missed one would
//! show an old value.

use super::media_player::PlayerAttrs;
use super::select::ActiveSoundMode;
use super::{
    Attributes, Change, EntityKind, SelectKind, View, attributes, change, media_player, number,
    select, sensor, switch,
};
use crate::config_store::DeviceConfig;
use crate::device::state::Dirty;
use denon_marantz::proto::telnet::Message;
use denon_marantz::{Setting, State};
use proptest::prelude::*;

/// The state before the lines of [`LINES`].
const BASE: &[&str] = &[
    "PWON",
    "MV45",
    "MUOFF",
    "SINET",
    "MSSTEREO",
    "NSE0Now Playing",
    "NSE1A Title",
    "SSFUNGAME Console",
];

/// Events of a receiver, for values that the entities show and for values that they do not.
const LINES: &[&str] = &[
    "PWSTANDBY",
    "PWON",
    "MV46",
    "MV50",
    "MUON",
    "MUOFF",
    "SIGAME",
    "SINET",
    "SITUNER",
    "SISAT/CBL",
    "SSFUNGAME TV",
    "SSFUNSAT/CBL TV",
    "SSSODGAME DEL",
    "SSSODGAME USE",
    "MSDOLBY ATMOS",
    "MSSTEREO",
    "MSMULTI CH IN",
    "MSQUICK1",
    "SSSMG MUS",
    "OPSMLALL MOV001Stereo",
    "OPSMLALL MOV002Multi Ch In",
    "OPSMLALL END",
    "NSE1Another Title",
    "NSE2An Artist",
    "SYSMI Dolby Atmos",
    "SYSDA PCM",
    "SSINFAISFSV 48K",
    "SSINFSIGRES I1080p25",
    "SSINFSIGCOS 22",
    "SSINFSIGPIX 03",
    "SSINFSIGRES O1080p60",
    "SSINFSIGHDR IHDR10",
    "SSINFSIGHDR OHDR10",
    "SSINFSIGFRL I 24G",
    "SSINFSIGFRL O 24G",
    "OPINFINS 22111111111111000000",
    "OPINFASP 22121111011000000000000001100000",
    "SYHDMIDIAGMAXRES NO",
    "TFAN105000",
    "TMANAM",
    "TPAN05",
    "OPTPN05         010110",
    "DIM DAR",
    "ECOON",
    "ECOAUTO",
    "SLP010",
    "SLPOFF",
    "PSDELAY 100",
    "PSDIL 50",
    "PSDIL ON",
    "PSDCO LOW",
    "PSSTW 50",
    "PSSTH 53",
    "PSDRC HI",
    "PSMODE:MUSIC",
    "PSSB:ON",
    "PSFH:ON",
    "PSAFD ON",
    "PSDSX ONH",
    "PSPHG LOW",
    "PSMULTEQ:AUDYSSEY",
    "PSMULTEQ:BYP.LR",
    "PSDYNEQ ON",
    "PSREFLEV 10",
    "PSDYNVOL HEV",
    "PSDIRAC 2",
    "OPDLSSL1NAME Cinema",
    "OPDLSSL1TYP BC",
    "OPDLSSL2NAME Cinema",
    "PSTONE CTRL OFF",
    "PSBAS 52",
    "PSTRE 48",
    "TR1 ON",
    "TR2 ON",
    "TR3 ON",
    "BTTX ON",
    "BTTX OFF",
    "BTTX SP",
    "BTLEV 30",
    "DCAUTO",
    "PVCSTM",
    "VSMONI1",
    "SSQSNZMAQS1 Movie",
    "SPPR 2",
    "MNZST ON",
    "MNPRV ON",
    "PSSWR ON",
    "CVSW OFF",
    "PSSWL ON",
    "PSSWL 505",
    "PSSWL2 495",
    "PSSWL3 50",
    "PSSWL4 485",
    "PSCINEMA EQ.ON",
    "PSLOM ON",
    "PSSPV ON",
    "PSNEURAL ON",
    "PSCES ON",
    "PSLFC ON",
    "PSGEQ ON",
    "PSHEQ ON",
    "SSTTR ON",
    "PSIMAXSWM ON",
    "PSCLV 505",
    "PSDIC 02",
    "PSLFE 03",
    "PSBSC 10",
    // No entity shows these.
    "CVFL 50",
    "MNMEN ON",
    "Z2ON",
    "Z240",
    "Z2MUON",
];

fn cfg() -> DeviceConfig {
    // With the level numbers of all subwoofers and the numbers of the answered late values.
    super::tests::all_answered(super::tests::four_subwoofers(DeviceConfig {
        signal_poll_secs: Some(0),
        ..super::tests::base_cfg()
    }))
}

fn message(line: &str) -> Message<'_> {
    Message::parse(line).unwrap_or_else(|| panic!("not a message: {line}"))
}

fn base() -> State {
    let mut state = State::new(true);
    for line in BASE {
        state.apply_message(&message(line));
    }
    state
}

fn view<'a>(state: &'a State, cfg: &'a DeviceConfig, sound_mode: Option<&'a str>) -> View<'a> {
    View {
        state,
        cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode,
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    }
}

/// Keep the option of the active sound mode, as the actor does.
fn keep_sound_mode(kept: &mut Option<String>, state: &State) {
    match select::active_sound_mode(state, true) {
        ActiveSoundMode::Option(mode) => *kept = Some(mode.to_owned()),
        ActiveSoundMode::NoOption => *kept = None,
        ActiveSoundMode::Unknown => {}
    }
}

/// Put the values of `part` in `known`, as the link does. The position and the unit of a sensor
/// are taken as they are: the link has its own rules for them.
fn merge(known: &mut Change, part: Change) {
    match (known, part) {
        (Change::MediaPlayer(known), Change::MediaPlayer(part)) => {
            let position = part.position.or(known.position);
            PlayerAttrs::store(*part, known);
            known.position = position;
        }
        (Change::Remote(known), Change::Remote(part)) => part.store(known),
        (Change::Select(_, known), Change::Select(_, part)) => part.store(known),
        (Change::Sensor(_, known), Change::Sensor(_, part)) => {
            // A send without a unit is a value without a unit.
            let unit = part.unit;
            part.store(known);
            known.unit = unit;
        }
        (Change::Switch(_, known), Change::Switch(_, part)) => part.store(known),
        (Change::Number(_, known), Change::Number(_, part)) => part.store(known),
        (known, part) => panic!("{part:?} is not a change of {known:?}"),
    }
}

/// The receiver state and what the link knows of each entity, built only from group sends.
struct Run {
    cfg: DeviceConfig,
    state: State,
    /// The kept sound mode of the actor: it is read again only for its groups.
    sound_mode: Option<String>,
    /// The sound mode that a build of all entities reads after each line.
    full_sound_mode: Option<String>,
    known: Vec<Change>,
    marked: Dirty,
    /// A line changed a value that marks no group.
    unmarked: bool,
    /// For each entity, in the order of [`EntityKind::every`]: a line changed its attributes.
    changed: Vec<bool>,
}

impl Run {
    fn new() -> Self {
        let (cfg, state) = (cfg(), base());
        // Every entity kind is checked.
        assert_eq!(EntityKind::every().count(), EntityKind::all(&cfg).count());
        let mut sound_mode = None;
        keep_sound_mode(&mut sound_mode, &state);
        let known = Self::full(&state, &cfg, sound_mode.as_deref());
        Self {
            cfg,
            state,
            full_sound_mode: sound_mode.clone(),
            sound_mode,
            known,
            marked: Dirty::NONE,
            unmarked: false,
            changed: vec![false; EntityKind::every().count()],
        }
    }

    fn full(state: &State, cfg: &DeviceConfig, sound_mode: Option<&str>) -> Vec<Change> {
        let view = view(state, cfg, sound_mode);
        EntityKind::all(cfg)
            .map(|kind| attributes(&view, kind))
            .collect()
    }

    /// Apply `line`, build the entities of its groups, and compare with a build of all entities.
    fn apply(&mut self, line: &str) {
        let dirty = match self.state.apply_message(&message(line)) {
            Some(change) => {
                // As `DenonActor::changed`.
                if change.setting == Setting::SoundModes {
                    self.sound_mode = None;
                    self.full_sound_mode = None;
                }
                let dirty = Dirty::of(change.setting, change.zone);
                self.unmarked |= dirty.is_empty();
                dirty
            }
            None => Dirty::NONE,
        };
        self.marked |= dirty;
        keep_sound_mode(&mut self.full_sound_mode, &self.state);
        if dirty.any(Dirty::SOUND_MODE | Dirty::SOUND_MODES) {
            keep_sound_mode(&mut self.sound_mode, &self.state);
        }
        let view = view(&self.state, &self.cfg, self.sound_mode.as_deref());
        let full = Self::full(&self.state, &self.cfg, self.full_sound_mode.as_deref());
        for ((known, full), changed) in self.known.iter().zip(&full).zip(&mut self.changed) {
            *changed |= known != full;
        }
        for (kind, known) in EntityKind::all(&self.cfg).zip(&mut self.known) {
            if let Some(part) = change(&view, kind, dirty) {
                merge(known, part);
            }
        }
        for (known, full) in self.known.iter().zip(&full) {
            assert_eq!(full, known, "after {line}, marked {dirty:?}");
        }
    }
}

/// The entities that no line changes: the remote shows only the power, and the favorites have
/// no current option and take their options from the configuration.
const NO_LINE: &[EntityKind] = &[
    EntityKind::Remote,
    EntityKind::Select(SelectKind::NetworkFavorite),
];

/// The groups that a setting can mark alone.
const GROUPS: &[(&str, Dirty)] = &[
    ("VOLUME", Dirty::VOLUME),
    ("MUTE", Dirty::MUTE),
    ("SOURCE", Dirty::SOURCE),
    ("SOURCES", Dirty::SOURCES),
    ("SOUND_MODE", Dirty::SOUND_MODE),
    ("SOUND_MODES", Dirty::SOUND_MODES),
    ("PLAYER", Dirty::PLAYER),
    ("SIGNAL", Dirty::SIGNAL),
    ("TUNER", Dirty::TUNER),
    ("DIMMER", Dirty::DIMMER),
    ("ECO", Dirty::ECO),
    ("SLEEP", Dirty::SLEEP),
    ("SOUND_SETTINGS", Dirty::SOUND_SETTINGS),
    ("MULTI_EQ", Dirty::MULTI_EQ),
    ("DYNAMIC_EQ", Dirty::DYNAMIC_EQ),
    ("REFERENCE_LEVEL", Dirty::REFERENCE_LEVEL),
    ("DYNAMIC_VOLUME", Dirty::DYNAMIC_VOLUME),
    ("DIRAC", Dirty::DIRAC),
    ("TONE", Dirty::TONE),
    ("TRIGGERS", Dirty::TRIGGERS),
    ("BLUETOOTH", Dirty::BLUETOOTH),
    ("DIGITAL_CODEC", Dirty::DIGITAL_CODEC),
    ("PICTURE", Dirty::PICTURE),
    ("VIDEO", Dirty::VIDEO),
    ("QUICK_SELECT", Dirty::QUICK_SELECT),
    ("SPEAKER_PRESET", Dirty::SPEAKER_PRESET),
    ("ALL_ZONE_STEREO", Dirty::ALL_ZONE_STEREO),
    ("INSTA_PREVUE", Dirty::INSTA_PREVUE),
    ("LFC", Dirty::LFC),
];

/// Each line in the order of the list. The list must have a line for every group, and a line
/// that marks no group.
#[test]
fn the_lines_mark_every_group() {
    let mut run = Run::new();
    // The first two lines switch the main zone off and on: they mark all groups.
    for line in &LINES[2..] {
        run.apply(line);
    }
    for (name, group) in GROUPS {
        assert!(run.marked.any(*group), "no line marks {name}");
    }
    assert!(run.unmarked, "no line marks nothing");
    // Every entity has a line that changes it: the line checks the groups of the entity.
    let same: Vec<EntityKind> = EntityKind::every()
        .zip(&run.changed)
        .filter(|&(kind, &changed)| !changed && !NO_LINE.contains(&kind))
        .map(|(kind, _)| kind)
        .collect();
    assert!(same.is_empty(), "no line changes {same:?}");
    // Every group that an entity reads has a line.
    for kind in EntityKind::every() {
        let groups = match kind {
            EntityKind::Remote => continue,
            EntityKind::MediaPlayer => media_player::GROUPS,
            EntityKind::Select(k) => select::all_groups(k),
            EntityKind::Sensor(k) => sensor::groups(k),
            EntityKind::Switch(k) => switch::groups(k),
            EntityKind::Number(k) => number::groups(k),
        };
        // Power is marked only with all groups, by the first two lines.
        let marked = run.marked.or(Dirty::POWER);
        assert_eq!(marked, marked.or(groups), "no line for a group of {kind:?}");
    }
}

/// Every select, sensor, switch and number reads a group: without one, only a send of all
/// entities would build it.
#[test]
fn every_entity_has_a_group() {
    for kind in EntityKind::every() {
        let groups = match kind {
            EntityKind::MediaPlayer | EntityKind::Remote => continue,
            EntityKind::Select(k) => select::groups(k),
            EntityKind::Sensor(k) => sensor::groups(k),
            EntityKind::Switch(k) => switch::groups(k),
            EntityKind::Number(k) => number::groups(k),
        };
        assert!(!groups.is_empty(), "{kind:?}");
    }
}

fn player(dirty: Dirty) -> Option<PlayerAttrs> {
    let (cfg, state) = (cfg(), base());
    match change(
        &view(&state, &cfg, Some("Stereo")),
        EntityKind::MediaPlayer,
        dirty,
    ) {
        Some(Change::MediaPlayer(attrs)) => Some(*attrs),
        None => None,
        Some(other) => panic!("{other:?} is not a media player"),
    }
}

#[test]
fn a_volume_change_has_only_the_levels() {
    let attrs = player(Dirty::VOLUME).expect("a change");
    let levels = PlayerAttrs {
        volume: attrs.volume,
        muted: attrs.muted,
        ..PlayerAttrs::default()
    };
    assert!(attrs.volume.is_some() && attrs.muted.is_some());
    assert_eq!(levels, attrs);
    assert_eq!(None, player(Dirty::DIMMER));
}

#[test]
fn a_title_change_has_no_lists() {
    let attrs = player(Dirty::PLAYER).expect("a change");
    assert_eq!(Some("A Title"), attrs.title.as_deref());
    assert!(attrs.state.is_some() && attrs.source.is_some() && attrs.sound_mode.is_some());
    assert_eq!((None, None), (attrs.source_list, attrs.sound_mode_list));
}

#[test]
fn a_list_change_has_its_list() {
    let attrs = player(Dirty::SOURCES).expect("a change");
    assert!(attrs.source_list.is_some() && attrs.sound_mode_list.is_none());
    let attrs = player(Dirty::SOUND_MODES).expect("a change");
    assert!(attrs.source_list.is_none() && attrs.sound_mode_list.is_some());
    let attrs = player(Dirty::ALL).expect("a change");
    assert!(attrs.source_list.is_some() && attrs.sound_mode_list.is_some());
}

#[test]
fn the_options_of_a_select_go_out_only_with_their_list_group() {
    let (cfg, state) = (cfg(), base());
    let view = view(&state, &cfg, Some("Stereo"));
    let options = |kind, dirty| {
        select::change(&view, kind, dirty).map(|attrs| {
            assert!(attrs.state.is_some() && attrs.current_option.is_some());
            attrs.options.is_some()
        })
    };
    for (kind, dirty, expected) in [
        (SelectKind::InputSource, Dirty::SOURCE, Some(false)),
        (SelectKind::InputSource, Dirty::SOURCES, Some(true)),
        (SelectKind::InputSource, Dirty::VOLUME, None),
        (SelectKind::SoundMode, Dirty::SOUND_MODE, Some(false)),
        (SelectKind::SoundMode, Dirty::SOUND_MODES, Some(true)),
        // Fixed options go out only with all entities.
        (SelectKind::Dimmer, Dirty::DIMMER, Some(false)),
        (SelectKind::Dimmer, Dirty::ALL, Some(true)),
        (SelectKind::TunerPreset, Dirty::TUNER, Some(false)),
        (SelectKind::NetworkFavorite, Dirty::TUNER, None),
        (SelectKind::NetworkFavorite, Dirty::ALL, Some(true)),
    ] {
        assert_eq!(expected, options(kind, dirty), "{kind:?} {dirty:?}");
    }
}

proptest! {
    /// After each line, in any order: what the link knows from the group sends is the same as a
    /// build of all entities.
    #[test]
    fn group_sends_give_the_same_values_as_sends_of_all_entities(
        lines in prop::collection::vec(prop::sample::select(LINES), 1..60),
    ) {
        let mut run = Run::new();
        for line in lines {
            run.apply(line);
        }
    }
}
