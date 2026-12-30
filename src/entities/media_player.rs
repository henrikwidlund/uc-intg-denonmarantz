// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Media player entity.

use crate::config_store::{DeviceConfig, Feature};
use crate::device::state::Dirty;
use crate::entities::remote::{PressAndHold, RemoteRun, hold_pace};
use crate::entities::sensor::{self, absolute_volume};
use crate::entities::{
    Attributes, EntityKind, SelectKind, View, drop_same, entity_name, is_off, select,
    simple_commands, store, take_unknown,
};
use crate::errors::{BlockReason, ServiceError};
use crate::logging::RemoteText;
use denon_marantz::heos::{MediaType, NowPlaying, PlayState, PlayerState, RepeatMode};
use denon_marantz::proto::PlayingKind;
use denon_marantz::proto::Power;
use denon_marantz::{State, ValueRange, Volume, Zone};
use serde_json::Map;
use std::borrow::Cow;
use std::str::FromStr;
use uc_api::{MediaContentType, MediaPlayerCommand as Cmd};
use ucr_integration::entity as lib;

/// Highest volume that the Remote can set: the volume in dB plus 80.
const MAX_VOLUME: f32 = Volume::MAX.db_above_min();
/// Longest text that is sent to the receiver as it is. The same limit as in the Python integration.
pub(crate) const MAX_RAW_LEN: usize = 28;

/// A position pair: the position in whole seconds, and the time at which the receiver was at
/// that position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub seconds: u32,
    /// `None` without a time: the position pre-filter of the link then uses the time of now.
    pub at: Option<jiff::Timestamp>,
}

/// Changed attributes of the media player. The position pre-filter of the link adds the state,
/// the length and the position to [`Self::update`], see `driver::position`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerChange {
    /// The other attributes. `None` if none of them changed. It must not hold the state, the
    /// length or the position: the pre-filter would not see them.
    pub update: Option<lib::MediaPlayerUpdate>,
    pub state: Option<lib::MediaPlayerState>,
    /// Length in whole seconds. 0 for no length.
    pub duration: Option<u32>,
    pub position: Option<Position>,
}

/// Entity state of the media player.
pub fn state(v: &View<'_>) -> lib::MediaPlayerState {
    use lib::MediaPlayerState as S;
    if !v.connected {
        return S::Unavailable;
    }
    match v.state.zone(Zone::Main).power {
        Some(Power::On) => {
            if let Some(play_state) = heos_player(v).and_then(|p| p.play_state) {
                return match play_state {
                    PlayState::Play => S::Playing,
                    PlayState::Pause => S::Paused,
                    PlayState::Stop => S::On,
                };
            }
            if v.paused {
                S::Paused
            } else if v.state.device().now_playing.is_playing() == Some(true) {
                S::Playing
            } else {
                S::On
            }
        }
        Some(_) => S::Off,
        None => S::Unknown,
    }
}

/// The attributes of the media player. `None`: not in the send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerAttrs {
    pub state: Option<lib::MediaPlayerState>,
    /// From 0 to 100, see [`level`].
    pub volume: Option<u8>,
    pub muted: Option<bool>,
    pub source: Option<String>,
    pub source_list: Option<Vec<String>>,
    pub sound_mode: Option<String>,
    pub sound_mode_list: Option<Vec<String>>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub image_url: Option<String>,
    pub media_type: Option<&'static str>,
    pub repeat: Option<lib::RepeatMode>,
    pub shuffle: Option<bool>,
    /// Length in whole seconds. 0 for no length.
    pub duration: Option<u32>,
    /// Never stored and never dropped as the same: each pair goes to the position pre-filter of
    /// the link.
    pub position: Option<Position>,
}

impl Attributes for PlayerAttrs {
    type Update = PlayerChange;

    /// An empty sound mode and an empty sound mode list are taken out. An empty title, artist,
    /// album or picture is taken out only when the source is the one of `known`: the texts of
    /// another source are not kept. A title equal to the source counts as empty: it is the name
    /// of the source, shown while no media title is known. When the title is taken out, the
    /// position and the length go too: the position of a title that is not known yet would show 0
    /// for a short time.
    fn keep_known(&mut self, known: &Self) {
        if self.state == Some(lib::MediaPlayerState::Unavailable) {
            return;
        }
        take_unknown(
            &mut self.sound_mode,
            known.sound_mode.as_ref(),
            String::is_empty,
        );
        take_unknown(
            &mut self.sound_mode_list,
            known.sound_mode_list.as_ref(),
            Vec::is_empty,
        );
        if self.source != known.source {
            return;
        }
        let source = self.source.as_deref();
        let no_title = |t: &String| t.is_empty() || Some(t.as_str()) == source;
        if take_unknown(&mut self.title, known.title.as_ref(), no_title) {
            self.position = None;
            self.duration = None;
        }
        take_unknown(&mut self.artist, known.artist.as_ref(), String::is_empty);
        take_unknown(&mut self.album, known.album.as_ref(), String::is_empty);
        take_unknown(
            &mut self.image_url,
            known.image_url.as_ref(),
            String::is_empty,
        );
    }

    fn drop_same(&mut self, known: &Self) {
        let Self {
            state,
            volume,
            muted,
            source,
            source_list,
            sound_mode,
            sound_mode_list,
            title,
            artist,
            album,
            image_url,
            media_type,
            repeat,
            shuffle,
            duration,
            position: _,
        } = self;
        drop_same(state, known.state.as_ref());
        drop_same(volume, known.volume.as_ref());
        drop_same(muted, known.muted.as_ref());
        drop_same(source, known.source.as_ref());
        drop_same(source_list, known.source_list.as_ref());
        drop_same(sound_mode, known.sound_mode.as_ref());
        drop_same(sound_mode_list, known.sound_mode_list.as_ref());
        drop_same(title, known.title.as_ref());
        drop_same(artist, known.artist.as_ref());
        drop_same(album, known.album.as_ref());
        drop_same(image_url, known.image_url.as_ref());
        drop_same(media_type, known.media_type.as_ref());
        drop_same(repeat, known.repeat.as_ref());
        drop_same(shuffle, known.shuffle.as_ref());
        drop_same(duration, known.duration.as_ref());
    }

    /// The change for the position pre-filter of the link: the state, the length and the position
    /// stay out of [`PlayerChange::update`].
    fn update(&self) -> PlayerChange {
        let Self {
            state,
            volume,
            muted,
            source,
            source_list,
            sound_mode,
            sound_mode_list,
            title,
            artist,
            album,
            image_url,
            media_type,
            repeat,
            shuffle,
            duration,
            position,
        } = self;
        let mut u = lib::MediaPlayerUpdate::new();
        if let Some(volume) = *volume {
            u = u.volume(volume);
        }
        if let Some(muted) = *muted {
            u = u.muted(muted);
        }
        if let Some(source) = source {
            u = u.source(source.as_str());
        }
        if let Some(list) = source_list {
            u = u.source_list(list.iter().map(String::as_str));
        }
        if let Some(mode) = sound_mode {
            u = u.sound_mode(mode.as_str());
        }
        if let Some(list) = sound_mode_list {
            u = u.sound_mode_list(list.iter().map(String::as_str));
        }
        if let Some(title) = title {
            u = u.title(title.as_str());
        }
        if let Some(artist) = artist {
            u = u.artist(artist.as_str());
        }
        if let Some(album) = album {
            u = u.album(album.as_str());
        }
        if let Some(url) = image_url {
            u = u.image_url(url.as_str());
        }
        if let Some(media_type) = *media_type {
            u = u.media_type(media_type);
        }
        if let Some(mode) = *repeat {
            u = u.repeat(mode);
        }
        if let Some(shuffle) = *shuffle {
            u = u.shuffle(shuffle);
        }
        PlayerChange {
            update: (u != lib::MediaPlayerUpdate::new()).then_some(u),
            state: *state,
            duration: *duration,
            position: *position,
        }
    }

    fn store(self, known: &mut Self) {
        let Self {
            state,
            volume,
            muted,
            source,
            source_list,
            sound_mode,
            sound_mode_list,
            title,
            artist,
            album,
            image_url,
            media_type,
            repeat,
            shuffle,
            duration,
            position: _,
        } = self;
        store(state, &mut known.state);
        store(volume, &mut known.volume);
        store(muted, &mut known.muted);
        store(source, &mut known.source);
        store(source_list, &mut known.source_list);
        store(sound_mode, &mut known.sound_mode);
        store(sound_mode_list, &mut known.sound_mode_list);
        store(title, &mut known.title);
        store(artist, &mut known.artist);
        store(album, &mut known.album);
        store(image_url, &mut known.image_url);
        store(media_type, &mut known.media_type);
        store(repeat, &mut known.repeat);
        store(shuffle, &mut known.shuffle);
        store(duration, &mut known.duration);
    }
}

/// The volume of the Remote from 0 to 100, rounded down to a whole number: the Remote never
/// shows a higher volume than the receiver has.
const fn level(volume: f64) -> u8 {
    volume.floor().clamp(0.0, 100.0) as u8
}

/// The volume and the mute only. They need no list and no text. A value that is not known is left
/// out: the Remote keeps its last value.
fn level_attributes(v: &View<'_>) -> PlayerAttrs {
    let zone = v.state.zone(Zone::Main);
    PlayerAttrs {
        volume: zone.volume.map(|volume| level(absolute_volume(volume))),
        muted: zone.muted,
        ..PlayerAttrs::default()
    }
}

/// The groups of the source list.
const SOURCE_LIST_GROUPS: Dirty = Dirty::SOURCES.or(Dirty::POWER);
/// The groups of the sound mode list.
const SOUND_MODE_LIST_GROUPS: Dirty = Dirty::SOUND_MODES.or(Dirty::POWER);
/// The groups of the attributes other than the volume, the mute and the two lists. The name of
/// the source is the title of a source without a title, and the tuner gives the title of the
/// tuner.
const MEDIA_GROUPS: Dirty = Dirty::PLAYER
    .or(Dirty::SOURCE)
    .or(Dirty::SOURCES)
    .or(Dirty::SOUND_MODE)
    .or(Dirty::SOUND_MODES)
    .or(Dirty::TUNER)
    .or(Dirty::POWER);

/// The groups that the media player reads.
pub const GROUPS: Dirty = MEDIA_GROUPS.or(Dirty::VOLUME).or(Dirty::MUTE);

/// [`change`] builds more than the volume and the mute for these dirty groups. It then reads
/// the HEOS player and the picture.
pub const fn reads_media(dirty: Dirty) -> bool {
    dirty.any(MEDIA_GROUPS)
}

/// The attributes that depend on the dirty groups. `None` if none of them changed. A volume or
/// mute change alone gives only these two. The two lists are built only if their groups are
/// dirty.
pub fn change(v: &View<'_>, dirty: Dirty) -> Option<PlayerAttrs> {
    if reads_media(dirty) {
        Some(build(v, dirty))
    } else if dirty.any(GROUPS) {
        Some(level_attributes(v))
    } else {
        None
    }
}

/// All attributes.
#[cfg(test)]
pub fn attributes(v: &View<'_>) -> PlayerAttrs {
    build(v, Dirty::ALL)
}

/// All attributes, but the two lists only if their groups are dirty.
fn build(v: &View<'_>, dirty: Dirty) -> PlayerAttrs {
    let device = v.state.device();
    let off = is_off(v);
    let mut out = level_attributes(v);
    // See `View::play_state_pending`. A HEOS player that is not in use still gives its play state.
    if !v.play_state_pending || v.heos.is_some_and(|player| player.play_state.is_some()) {
        out.state = Some(state(v));
    }

    let source = if dirty.any(SOURCE_LIST_GROUPS) {
        let choices = select::choices(v, SelectKind::InputSource);
        out.source_list = Some(choices.options);
        choices.current
    } else {
        select::current(v, SelectKind::InputSource)
    };
    // The source and the media are empty while the receiver is off.
    let source = if off {
        String::new()
    } else {
        source.unwrap_or_default()
    };
    if v.cfg.support_sound_mode {
        let mode = if dirty.any(SOUND_MODE_LIST_GROUPS) {
            let choices = select::choices(v, SelectKind::SoundMode);
            out.sound_mode_list = Some(choices.options);
            choices.current
        } else {
            select::current(v, SelectKind::SoundMode)
        };
        out.sound_mode = Some(mode.unwrap_or_default());
    }

    let text = |value: Option<String>| -> Option<String> {
        Some(if off {
            String::new()
        } else {
            value.unwrap_or_default()
        })
    };
    let heos = if off { None } else { heos_media(v) };
    if v.cfg.has_heos() {
        heos_play_attributes(v, off, heos, &mut out);
    }
    if let Some(media) = heos {
        let station = media.station.as_deref().filter(|t| !is_blank(t));
        let (title, album) = if is_blank(&media.song) {
            (station, non_blank(&media.album))
        } else {
            (Some(&*media.song), non_blank(&media.album).or(station))
        };
        // Without a song and a station, the title is the name of the source.
        out.title = Some(title.map_or_else(|| source.clone(), str::to_owned));
        out.artist = Some(media.artist.to_string());
        out.album = Some(album.unwrap_or_default().to_owned());
        out.image_url = Some(media.image_url.to_string());
        out.media_type = Some(content_type(media.media_type));
        out.source = Some(source);
        return out;
    }

    // As in the Python integration: a source that does not play media shows its name as the title.
    // A source that plays media shows its name while it has no title. The tuner shows the
    // frequency and the band when there is no other text. The tuner values stay after a source
    // change: other sources do not use them. HD radio has its own values.
    let now = &device.now_playing;
    let kind = v.state.main_playing_kind();
    let tuner = kind == Some(PlayingKind::Tuner);
    let title = match kind {
        Some(PlayingKind::Tuner) => now.title.clone().or_else(|| sensor::tuner_text(device)),
        Some(_) => now.title.clone(),
        None => None,
    }
    .unwrap_or_else(|| source.clone());
    let artist = now.artist.clone().or_else(|| {
        device
            .tuner
            .band
            .filter(|_| tuner)
            .map(|b| b.label().to_owned())
    });
    let album = now.album.clone().or_else(|| now.station.clone());
    out.source = Some(source);
    out.title = text(Some(title));
    out.artist = text(artist);
    out.album = text(album);
    let artwork = if off { None } else { v.artwork_url };
    out.image_url = Some(artwork.unwrap_or("").to_owned());
    out.media_type = Some(if off { "" } else { media_type(v) });
    out
}

/// The position, the duration, repeat and shuffle of a receiver with HEOS.
fn heos_play_attributes(
    v: &View<'_>,
    off: bool,
    heos: Option<&NowPlaying<'_>>,
    out: &mut PlayerAttrs,
) {
    // See `View::keep_position`. A new item without a position gets 0. While HEOS is in use with an
    // item without text, only a known position goes out. Without HEOS, the position is 0.
    let position = match heos {
        Some(media) if media.has_text() => v
            .position
            .or_else(|| (!v.keep_position).then(ShownPosition::default)),
        _ if !off && heos_player(v).is_some() => v.position,
        _ => Some(ShownPosition::default()),
    };
    if let Some(position) = position {
        out.position = Some(Position {
            seconds: whole_seconds(position.position),
            at: position.updated_at,
        });
        out.duration = Some(whole_seconds(position.duration));
    }
    let mode = if off {
        None
    } else {
        heos_player(v).and_then(PlayerState::play_mode)
    };
    out.repeat = Some(mode.map_or(lib::RepeatMode::Off, |m| remote_repeat(m.repeat)));
    out.shuffle = Some(mode.is_some_and(|m| m.shuffle));
}

/// Whole seconds for the Remote. A value above `u32::MAX` is `u32::MAX`.
fn whole_seconds(seconds: u64) -> u32 {
    u32::try_from(seconds).unwrap_or(u32::MAX)
}

/// The media type of a HEOS item as the Remote shows it.
fn content_type(media_type: MediaType) -> &'static str {
    if is_radio(media_type) {
        MediaContentType::Radio.as_str()
    } else {
        MediaContentType::Music.as_str()
    }
}

/// The Remote shows a HEOS item of this type as radio, see [`content_type`].
const fn is_radio(media_type: MediaType) -> bool {
    matches!(media_type, MediaType::Station)
}

/// The two HEOS items look the same on the Remote: the song, the station, the album and the
/// artist are the same, and both are radio or both are music (see [`content_type`]). White space
/// at the start and the end of a text is ignored, and a blank station is the same as no station,
/// as in [`NowPlaying::has_text`]. The picture and the ids are not compared.
pub fn same_shown_item(a: &NowPlaying<'_>, b: &NowPlaying<'_>) -> bool {
    fn station<'a>(item: &'a NowPlaying<'_>) -> &'a str {
        item.station.as_deref().map_or("", str::trim)
    }
    is_radio(a.media_type) == is_radio(b.media_type)
        && a.song.trim() == b.song.trim()
        && station(a) == station(b)
        && a.album.trim() == b.album.trim()
        && a.artist.trim() == b.artist.trim()
}

/// The repeat mode of HEOS for the Remote.
const fn remote_repeat(mode: RepeatMode) -> lib::RepeatMode {
    match mode {
        RepeatMode::Off => lib::RepeatMode::Off,
        RepeatMode::OnAll => lib::RepeatMode::All,
        RepeatMode::OnOne => lib::RepeatMode::One,
    }
}

/// Position in what plays on HEOS, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShownPosition {
    pub position: u64,
    /// 0 for a live station.
    pub duration: u64,
    /// The time of `position`. `None`: the position pre-filter of the link uses the time of now.
    pub updated_at: Option<jiff::Timestamp>,
}

/// The HEOS player, while HEOS plays in the main zone ([`denon_marantz::heos_in_use`]). A stopped
/// player leaves the state to the receiver, also when it keeps its last item: for example Bluetooth
/// can play without HEOS.
fn heos_player<'a>(v: &View<'a>) -> Option<&'a PlayerState> {
    v.heos
        .filter(|player| denon_marantz::heos_in_use(v.state, player))
}

/// What plays on HEOS. `None` while the item is empty, with no text and no picture: `AirPlay`
/// sends such an item first.
fn heos_media<'a>(v: &View<'a>) -> Option<&'a NowPlaying<'static>> {
    heos_player(v)?.current_media().filter(|m| !m.is_empty())
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn non_blank(text: &str) -> Option<&str> {
    (!is_blank(text)).then_some(text)
}

fn media_type(v: &View<'_>) -> &'static str {
    if v.state.device().now_playing.title.is_some() {
        MediaContentType::Music.as_str()
    } else {
        ""
    }
}

/// Action to run on the receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    On,
    Off,
    Toggle,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// Volume of the Remote: 0 to 100. See [`receiver_volume`] for a volume above the receiver
    /// range.
    Volume(u8),
    VolumeUp,
    VolumeDown,
    MuteToggle,
    Mute(bool),
    CursorUp,
    CursorDown,
    CursorLeft,
    CursorRight,
    CursorEnter,
    Back,
    Menu,
    ContextMenu,
    Info,
    ChannelUp,
    ChannelDown,
    SelectSource(String),
    SelectSoundMode(String),
    /// Repeat mode of HEOS.
    Repeat(RepeatMode),
    /// Shuffle of HEOS on or off.
    Shuffle(bool),
    /// A command of the table.
    Simple(&'static simple_commands::Entry),
    /// Text for the receiver, as the Python integration sends unknown commands.
    Raw(String),
}

/// Receiver volume for a volume of the Remote. `scale` is the volume range that the receiver
/// lists: its highest value is the top of the scale. The library refuses a volume above it, so such
/// a volume is lowered to the highest 0.5 dB step at or below the top.
pub fn receiver_volume(volume: u8, scale: Option<ValueRange>) -> Volume {
    let volume =
        Volume::from_db_above_min_rounded(f32::from(volume).min(MAX_VOLUME)).unwrap_or(Volume::MIN);
    scale.map_or(volume, |range| volume.clamped_to(range))
}

/// The error for a command name of the Remote that the receiver has no command for. A static
/// name is not copied.
pub fn no_command(name: impl Into<Cow<'static, str>>) -> ServiceError {
    ServiceError::Blocked(BlockReason::NoCommand(name.into()))
}

/// The error for a bad parameter `name` of a command.
pub fn invalid_param(name: &str) -> ServiceError {
    ServiceError::BadRequest(format!("Invalid parameter: {name}"))
}

/// The features of every media player, see [`entity`].
const FEATURES: &[lib::MediaPlayerFeature] = {
    use lib::MediaPlayerFeature as T;
    &[
        T::OnOff,
        T::Toggle,
        T::Volume,
        T::VolumeUpDown,
        T::MuteToggle,
        T::Mute,
        T::Unmute,
        T::PlayPause,
        T::Stop,
        T::Next,
        T::Previous,
        T::MediaTitle,
        T::MediaArtist,
        T::MediaAlbum,
        T::MediaImageUrl,
        T::MediaType,
        T::SelectSource,
        T::DPad,
        T::Menu,
        T::ContextMenu,
        T::Info,
    ]
};

/// The position features of HEOS. A receiver that may have HEOS gets them before HEOS answers.
const HEOS_POSITION_FEATURES: [lib::MediaPlayerFeature; 2] = [
    lib::MediaPlayerFeature::MediaPosition,
    lib::MediaPlayerFeature::MediaDuration,
];

/// The mode features of HEOS. The media player lists them while HEOS is in use, see
/// [`lists_repeat_shuffle`].
const HEOS_MODE_FEATURES: [lib::MediaPlayerFeature; 2] = [
    lib::MediaPlayerFeature::Repeat,
    lib::MediaPlayerFeature::Shuffle,
];

/// Whether the media player lists the `repeat` and `shuffle` features: `Some(true)` while HEOS is
/// in use ([`denon_marantz::heos_in_use`], the test of the HEOS commands), `Some(false)` while it
/// is known that HEOS is not in use, and `None` while that is not known: the features then stay
/// as they are.
///
/// `has_heos`: the connected receiver has HEOS. `heos`: the state of the HEOS player, if the HEOS
/// connection has one. A player without a play mode has not given all its values yet.
pub fn lists_repeat_shuffle(
    state: &State,
    has_heos: bool,
    heos: Option<&PlayerState>,
) -> Option<bool> {
    if !has_heos {
        return Some(false);
    }
    let main = state.zone(Zone::Main);
    if main.power? != Power::On {
        return Some(false);
    }
    // Not `main_playing_kind`: it is `None` also for a known source without a playing kind.
    main.source.as_ref()?;
    if state.main_playing_kind() != Some(PlayingKind::NetAudio) {
        return Some(false);
    }
    let player = heos?;
    player.play_mode()?;
    Some(denon_marantz::heos_in_use(state, player))
}

/// The media player entity of a receiver. With `press_and_hold`, it has the press-and-hold
/// feature of the library: a held button comes as one hold and one release, see [`parse_held`].
/// With `repeat_shuffle`, it lists the `repeat` and `shuffle` features: the caller passes `true`
/// only for a receiver with HEOS, see [`lists_repeat_shuffle`].
pub fn entity(
    cfg: &DeviceConfig,
    press_and_hold: bool,
    repeat_shuffle: bool,
) -> lib::Entity<lib::MediaPlayer> {
    use lib::MediaPlayerFeature as T;
    let kind = EntityKind::MediaPlayer;
    let features = FEATURES
        .iter()
        .copied()
        .chain(cfg.support_sound_mode.then_some(T::SelectSoundMode))
        // Channel up and down select the tuner presets.
        .chain(cfg.offers(Feature::Tuner).then_some(T::ChannelSwitcher))
        .chain(
            cfg.may_have_heos()
                .then_some(HEOS_POSITION_FEATURES)
                .into_iter()
                .flatten(),
        )
        .chain(
            repeat_shuffle
                .then_some(HEOS_MODE_FEATURES)
                .into_iter()
                .flatten(),
        );
    let entity = lib::MediaPlayer::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
        .with_device_class(lib::MediaPlayerDeviceClass::Receiver)
        .with_features(features)
        .with_simple_commands(simple_commands::supported(cfg));
    // After `with_features`, which replaces the features.
    if press_and_hold {
        entity.with_press_and_hold()
    } else {
        entity
    }
}

/// The command ids of the Integration API that need a parameter and that the receiver has no
/// command for. The library refuses them as names, because a name has no parameter.
const NO_COMMAND_WITH_PARAMETER: [&str; 5] =
    ["join", "set_group", "group_volume", "seek", "play_media"];

/// Map the name of a media player command without parameters to an action, as the remote entity
/// sends its commands: a command id of the Integration API, a command of the table or text for
/// the receiver. The library reads the name, then [`parse`] maps it, and other text goes through
/// [`simple_text`] as a simple command of the media player does, so both entities share one
/// mapping. The names `send_cmd`, `send_cmd_sequence` and `stop_send` are `Blocked`, and so are
/// the names of `NO_COMMAND_WITH_PARAMETER`. Another command that needs a parameter (`volume`,
/// `repeat`, `shuffle`, `select_source`, `select_sound_mode`) is a bad request with the text of
/// the library.
pub fn named(name: &str) -> Result<Action, ServiceError> {
    // Not a command id of the API, or `stop_send`, which is also a command name of the remote
    // entity: the text is read here, so it is copied only for the receiver.
    if matches!(Cmd::from_str(name), Err(_) | Ok(Cmd::StopSend)) {
        return match simple_text(name) {
            SimpleText::Entry(entry) => Ok(Action::Simple(entry)),
            SimpleText::Raw => Ok(Action::Raw(name.to_owned())),
            SimpleText::RemoteCommand(name) => Err(no_command(name)),
            SimpleText::Bad => Err(unknown_command(name)),
        };
    }
    // The library refuses these names for their missing parameter.
    if let Some(&id) = NO_COMMAND_WITH_PARAMETER.iter().find(|&&id| id == name) {
        return Err(no_command(id));
    }
    // A command without its parameter. The library gives no other error here.
    lib::MediaPlayerCommand::from_name(name, Map::new())
        .map_err(ServiceError::from)
        .and_then(|cmd| parse(cmd).1)
}

/// Map a press-and-hold command of the library to its name for the log and its
/// [`PressAndHold`]. Another command is given back in `Err`: [`parse`] maps it.
///
/// The command of a hold is mapped by [`parse`], with the same name and the same error. Its run
/// has the pace of [`hold_pace`] if the action repeats. The release does not use its command: the
/// device actor knows what runs.
pub fn parse_held(
    cmd: lib::MediaPlayerCommand,
) -> Result<(Cow<'static, str>, Result<PressAndHold, ServiceError>), lib::MediaPlayerCommand> {
    use lib::MediaPlayerCommand as C;
    match cmd {
        C::Hold { command, .. } => {
            let (name, action) = parse(*command);
            let held = action.map(|action| {
                PressAndHold::Hold(RemoteRun {
                    hold_pace: hold_pace(&action),
                    ..RemoteRun::once(action)
                })
            });
            Ok((name, held))
        }
        cmd @ C::Release { .. } => Ok((cmd.name(), Ok(PressAndHold::Release))),
        cmd => Err(cmd),
    }
}

/// Map a media player command of the library to its name for the log and its action. The
/// library has checked the parameters.
///
/// The name is the command id of the library, see [`lib::MediaPlayerCommand::name`], also for a
/// command that this driver does not support. For a simple command it is the name of the command
/// of the table, or `"raw"` or `"simple"` for other text; the caller logs the text in their place.
/// A command of the Integration API without a receiver command is `Blocked`: nothing is sent, and
/// the answer is OK. This is also the answer to a digit above 9, a repeat mode that this driver
/// does not know, a command that this driver does not know and a simple command with a command
/// name of the remote entity. A simple command that is not valid text is not supported (501), as
/// the library answers an unknown command id. A hold and a release are not supported here (501):
/// [`parse_held`] maps them for an entity with press-and-hold.
pub fn parse(cmd: lib::MediaPlayerCommand) -> (Cow<'static, str>, Result<Action, ServiceError>) {
    use lib::MediaPlayerCommand as C;
    let cmd = match cmd {
        C::Simple(text) => return simple(text),
        cmd => cmd,
    };
    // Not a simple command: the name is static, except for a hold of a simple command.
    let name = cmd.name();
    let action = match cmd {
        // The library sends a hold and a release only to a media player with press-and-hold, and
        // the handler of this driver maps them with `parse_held`.
        C::Hold { .. } | C::Release { .. } => return crate::entities::not_supported(name),
        C::On => Some(Action::On),
        C::Off => Some(Action::Off),
        C::Toggle => Some(Action::Toggle),
        C::PlayPause => Some(Action::PlayPause),
        C::Stop => Some(Action::Stop),
        C::Previous => Some(Action::Previous),
        C::Next => Some(Action::Next),
        C::Volume(volume) => Some(Action::Volume(volume)),
        C::VolumeUp => Some(Action::VolumeUp),
        C::VolumeDown => Some(Action::VolumeDown),
        C::MuteToggle => Some(Action::MuteToggle),
        C::Mute => Some(Action::Mute(true)),
        C::Unmute => Some(Action::Mute(false)),
        C::Repeat(mode) => match mode {
            lib::RepeatMode::Off => Some(Action::Repeat(RepeatMode::Off)),
            lib::RepeatMode::All => Some(Action::Repeat(RepeatMode::OnAll)),
            lib::RepeatMode::One => Some(Action::Repeat(RepeatMode::OnOne)),
            // A repeat mode that this driver does not know.
            _ => None,
        },
        C::Shuffle(on) => Some(Action::Shuffle(on)),
        C::ChannelUp => Some(Action::ChannelUp),
        C::ChannelDown => Some(Action::ChannelDown),
        C::CursorUp => Some(Action::CursorUp),
        C::CursorDown => Some(Action::CursorDown),
        C::CursorLeft => Some(Action::CursorLeft),
        C::CursorRight => Some(Action::CursorRight),
        C::CursorEnter => Some(Action::CursorEnter),
        C::Menu => Some(Action::Menu),
        C::ContextMenu => Some(Action::ContextMenu),
        C::Info => Some(Action::Info),
        C::Back => Some(Action::Back),
        C::SelectSource(source) => Some(Action::SelectSource(source)),
        C::SelectSoundMode(mode) => Some(Action::SelectSoundMode(mode)),
        // A command of the Integration API that the receiver has no command for, for example
        // `fast_forward`, `seek` and the digits, also a digit above 9, and a command that this
        // driver does not know.
        _ => None,
    };
    // A command of the Remote that the receiver does not have: nothing is sent, and the answer is
    // OK, see `ServiceError::answers_ok`.
    let action = action.ok_or_else(|| no_command(name.clone()));
    (name, action)
}

/// What the text of a simple command is.
enum SimpleText {
    /// A command of the table.
    Entry(&'static simple_commands::Entry),
    /// Text for the receiver: up to [`MAX_RAW_LEN`] characters of printable ASCII text.
    Raw,
    /// A command name of the remote entity (`send_cmd`, `send_cmd_sequence`, `stop_send`): the
    /// receiver has no command for it. Nothing is sent, and the answer is OK, see
    /// `ServiceError::answers_ok`. It has the name, in its static form if the Integration API
    /// lists the name in this form.
    RemoteCommand(Cow<'static, str>),
    /// Other text, also empty text: not supported (501).
    Bad,
}

fn simple_text(name: &str) -> SimpleText {
    use strum::VariantNames;
    use uc_api::intg::IntgRemoteCommand as W;
    simple_commands::get(name).map_or_else(
        || {
            if let Ok(W::SendCmd | W::SendCmdSequence | W::StopSend) = W::from_str(name) {
                // The static form of the name: the error needs no copy.
                let name = W::VARIANTS
                    .iter()
                    .find(|v| **v == name)
                    .map_or_else(|| Cow::Owned(name.to_owned()), |name| Cow::Borrowed(*name));
                SimpleText::RemoteCommand(name)
            } else if name.is_empty()
                || name.len() > MAX_RAW_LEN
                || !name.bytes().all(|b| (0x20..=0x7e).contains(&b))
            {
                SimpleText::Bad
            } else {
                SimpleText::Raw
            }
        },
        SimpleText::Entry,
    )
}

/// The error for text that is not a simple command, see [`SimpleText::Bad`].
fn unknown_command(name: &str) -> ServiceError {
    ServiceError::NotSupported(format!("Unknown command: {}", RemoteText(name)))
}

/// A simple command, see [`SimpleText`]. The names `"raw"` and `"simple"` reach no log: the
/// caller logs the text.
fn simple(name: String) -> (Cow<'static, str>, Result<Action, ServiceError>) {
    match simple_text(&name) {
        SimpleText::Entry(entry) => (Cow::Borrowed(entry.name), Ok(Action::Simple(entry))),
        SimpleText::Raw => (Cow::Borrowed("raw"), Ok(Action::Raw(name))),
        SimpleText::RemoteCommand(name) => (Cow::Borrowed("simple"), Err(no_command(name))),
        SimpleText::Bad => (Cow::Borrowed("simple"), Err(unknown_command(&name))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_maps_to_db() {
        assert!((receiver_volume(0, None).db() - -80.0).abs() < f32::EPSILON);
        assert!((receiver_volume(40, None).db() - -40.0).abs() < f32::EPSILON);
        assert!((receiver_volume(98, None).db() - 18.0).abs() < f32::EPSILON);
        assert!((receiver_volume(100, None).db() - 18.0).abs() < f32::EPSILON);
    }

    #[test]
    fn volume_stays_at_or_below_the_listed_scale() {
        let scale = |max_tenths| {
            Some(ValueRange {
                min_tenths: 0,
                max_tenths,
                step_tenths: Some(5),
            })
        };
        assert!((receiver_volume(100, scale(980)).db() - 18.0).abs() < f32::EPSILON);
        assert!((receiver_volume(70, scale(600)).db() - -20.0).abs() < f32::EPSILON);
        assert!((receiver_volume(50, scale(600)).db() - -30.0).abs() < f32::EPSILON);
        assert!((receiver_volume(100, scale(-10)).db() - -80.0).abs() < f32::EPSILON);
        // A partial step rounds down to the step below the highest value.
        assert!((receiver_volume(81, scale(803)).db() - 0.0).abs() < f32::EPSILON);
    }

    /// The Remote never shows a higher volume than the receiver: a half step is rounded down.
    #[test]
    fn the_volume_is_rounded_down() {
        for (volume, expected) in [(39.5, 39), (40.0, 40), (0.5, 0), (98.0, 98), (-1.0, 0)] {
            assert_eq!(expected, level(volume), "{volume}");
        }
        assert_eq!(100, level(120.0));
    }

    /// The entity has the press-and-hold feature only when it is asked for, as its last feature.
    /// The rest of the definition is the same.
    #[test]
    fn press_and_hold_feature_follows_the_switch() {
        let telnet = crate::entities::tests::cfg(true, true);
        let no_sound_mode = DeviceConfig {
            support_sound_mode: false,
            ..crate::entities::tests::cfg(false, false)
        };
        for cfg in [telnet, no_sound_mode] {
            let mut off = entity(&cfg, false, false).definition();
            let mut on = entity(&cfg, true, false).definition();
            let without = off["features"].take();
            let with = on["features"].take();
            let (without, with) = (
                without.as_array().expect("features"),
                with.as_array().expect("features"),
            );
            assert!(
                !without.iter().any(|f| f == "press_and_hold"),
                "{without:?}"
            );
            let (last, rest) = with.split_last().expect("features");
            assert_eq!("press_and_hold", *last);
            assert_eq!(without.as_slice(), rest);
            assert_eq!(off, on);
        }
    }

    /// Empty text is not sent: the receiver would get an empty line.
    #[test]
    fn empty_text_is_not_supported() {
        assert!(matches!(simple_text(""), SimpleText::Bad));
        let cmd = crate::entities::command::EntityCommand::from_api(
            EntityKind::MediaPlayer,
            "",
            Map::new(),
        )
        .unwrap();
        assert!(matches!(cmd.parse().1, Err(ServiceError::NotSupported(_))));
    }
}
