// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Media player entity.

use crate::config_store::{DeviceConfig, Feature};
use crate::entities::sensor::{self, absolute_volume};
use crate::entities::{EntityKind, View, entity_name, is_off, select, simple_commands};
use crate::errors::ServiceError;
use crate::logging::RemoteText;
use denon_marantz::heos::{MediaType, NowPlaying, PlayState, PlayerState, RepeatMode};
use denon_marantz::proto::PlayingKind;
use denon_marantz::proto::Power;
use denon_marantz::{ValueRange, Volume, Zone};
use serde_json::{Map, Value, json};
use std::str::FromStr;
use uc_api::intg::AvailableIntgEntity;
use uc_api::{
    MediaContentType, MediaPlayerAttribute as Attr, MediaPlayerCommand as Cmd,
    MediaPlayerDeviceClass, MediaPlayerFeature as F, MediaPlayerRepeatMode,
};
use ucr_integration::entity as lib;

/// Highest volume that the Remote can set: the volume in dB plus 80.
const MAX_VOLUME: f32 = Volume::MAX.db_above_min();
/// Longest text that is sent to the receiver as it is. The same limit as in the Python integration.
pub(crate) const MAX_RAW_LEN: usize = 28;

const FEATURES: &[F] = &[
    F::OnOff,
    F::Toggle,
    F::Volume,
    F::VolumeUpDown,
    F::MuteToggle,
    F::Mute,
    F::Unmute,
    F::PlayPause,
    F::Stop,
    F::Next,
    F::Previous,
    F::MediaTitle,
    F::MediaArtist,
    F::MediaAlbum,
    F::MediaImageUrl,
    F::MediaType,
    F::SelectSource,
    F::DPad,
    F::Menu,
    F::ContextMenu,
    F::Info,
];

/// Simple commands of the remote entity for every receiver, in the names of the Python
/// integration. Commands that need a parameter are left out: a simple command has none.
pub const BASE_COMMANDS: &[&str] = &[
    "play_pause",
    "stop",
    "next",
    "previous",
    "volume_up",
    "volume_down",
    "mute_toggle",
    "mute",
    "unmute",
    "cursor_up",
    "cursor_down",
    "cursor_left",
    "cursor_right",
    "cursor_enter",
    "back",
    "menu",
    "context_menu",
    "info",
];

pub fn definition(mut entity: AvailableIntgEntity, cfg: &DeviceConfig) -> AvailableIntgEntity {
    entity.device_class = Some(MediaPlayerDeviceClass::Receiver.as_ref().into());
    let mut features: Vec<String> = FEATURES.iter().map(|f| f.as_ref().to_string()).collect();
    if cfg.support_sound_mode {
        features.push(F::SelectSoundMode.as_ref().to_string());
    }
    // Channel up and down select the tuner presets.
    if cfg.offers(Feature::Tuner) {
        features.push(F::ChannelSwitcher.as_ref().to_string());
    }
    // The Remote keeps the features of an entity: a receiver that may have HEOS gets them before
    // HEOS answers.
    if cfg.may_have_heos() {
        features.push(F::MediaPosition.as_ref().to_string());
        features.push(F::MediaDuration.as_ref().to_string());
        features.push(F::Repeat.as_ref().to_string());
        features.push(F::Shuffle.as_ref().to_string());
    }
    entity.features = Some(features);
    let mut options = Map::new();
    options.insert(
        "simple_commands".into(),
        json!(simple_commands::supported(cfg)),
    );
    entity.options = Some(options);
    entity
}

/// Entity state of the media player.
pub fn state(v: &View<'_>) -> &'static str {
    if !v.connected {
        return "UNAVAILABLE";
    }
    match v.state.zone(Zone::Main).power {
        Some(Power::On) => {
            if let Some(play_state) = heos_player(v).and_then(|p| p.play_state) {
                return match play_state {
                    PlayState::Play => "PLAYING",
                    PlayState::Pause => "PAUSED",
                    PlayState::Stop => "ON",
                };
            }
            if v.paused {
                "PAUSED"
            } else if v.state.device().now_playing.is_playing() == Some(true) {
                "PLAYING"
            } else {
                "ON"
            }
        }
        Some(_) => "OFF",
        None => "UNKNOWN",
    }
}

/// Insert the volume and mute attributes only. They need no list and no text.
pub fn level_attributes(v: &View<'_>, out: &mut Map<String, Value>) {
    let zone = v.state.zone(Zone::Main);
    // An unknown value is sent as null, so the Remote does not keep an old one.
    set(out, Attr::Volume, zone.volume.map(absolute_volume).into());
    set(out, Attr::Muted, zone.muted.into());
}

/// Insert all attributes.
pub fn attributes(v: &View<'_>, out: &mut Map<String, Value>) {
    let device = v.state.device();
    let off = is_off(v);
    // See `View::play_state_pending`. A HEOS player that is not in use still gives its play state.
    if !v.play_state_pending || v.heos.is_some_and(|player| player.play_state.is_some()) {
        set(out, Attr::State, state(v).into());
    }
    level_attributes(v, out);

    let choices = select::choices(v, crate::entities::SelectKind::InputSource);
    set(out, Attr::SourceList, Value::from(choices.options));
    // The source and the media are empty while the receiver is off.
    let source = if off {
        String::new()
    } else {
        choices.current.unwrap_or_default()
    };
    set(out, Attr::Source, source.clone().into());
    if v.cfg.support_sound_mode {
        let choices = select::choices(v, crate::entities::SelectKind::SoundMode);
        set(out, Attr::SoundModeList, Value::from(choices.options));
        set(
            out,
            Attr::SoundMode,
            choices.current.unwrap_or_default().into(),
        );
    }

    let text = |value: Option<String>| -> Value {
        if off {
            String::new()
        } else {
            value.unwrap_or_default()
        }
        .into()
    };
    let heos = if off { None } else { heos_media(v) };
    if v.cfg.has_heos() {
        // See `View::keep_position`. A new item without a position gets 0. While HEOS is in use
        // with an item without text, only a known position goes out. Without HEOS, the
        // position is 0.
        let position = match heos {
            Some(media) if has_text(media) => v
                .position
                .or_else(|| (!v.keep_position).then(Position::default)),
            _ if !off && heos_player(v).is_some() => v.position,
            _ => Some(Position::default()),
        };
        if let Some(position) = position {
            set(out, Attr::MediaPosition, position.position.into());
            set(out, Attr::MediaDuration, position.duration.into());
        }
        set(out, Attr::MediaPositionUpdatedAt, position_time(position));
        let mode = if off {
            None
        } else {
            heos_player(v).and_then(PlayerState::play_mode)
        };
        let repeat = mode.map_or(MediaPlayerRepeatMode::Off, |m| remote_repeat(m.repeat));
        set(out, Attr::Repeat, repeat.as_ref().into());
        set(out, Attr::Shuffle, mode.is_some_and(|m| m.shuffle).into());
    }
    if let Some(media) = heos {
        let station = media.station.as_deref().filter(|t| !is_blank(t));
        let (title, album) = if is_blank(&media.song) {
            (station, non_blank(&media.album))
        } else {
            (Some(&*media.song), non_blank(&media.album).or(station))
        };
        set(out, Attr::MediaTitle, title.unwrap_or_default().into());
        set(out, Attr::MediaArtist, media.artist.as_ref().into());
        set(out, Attr::MediaAlbum, album.unwrap_or_default().into());
        set(out, Attr::MediaImageUrl, media.image_url.as_ref().into());
        set(
            out,
            Attr::MediaType,
            content_type(media.media_type).as_str().into(),
        );
        return;
    }

    // As in the Python integration: a source that does not play media shows its name as the title.
    // The tuner shows the frequency and the band when there is no other text. The tuner values stay
    // after a source change: other sources do not use them. HD radio has its own values.
    let now = &device.now_playing;
    let kind = v.state.main_playing_kind();
    let tuner = kind == Some(PlayingKind::Tuner);
    let title = match kind {
        Some(PlayingKind::Tuner) => now.title.clone().or_else(|| sensor::tuner_text(device)),
        Some(_) => now.title.clone(),
        None => Some(source),
    };
    let artist = now.artist.clone().or_else(|| {
        device
            .tuner
            .band
            .filter(|_| tuner)
            .map(|b| b.label().to_owned())
    });
    let album = now.album.clone().or_else(|| now.station.clone());
    set(out, Attr::MediaTitle, text(title));
    set(out, Attr::MediaArtist, text(artist));
    set(out, Attr::MediaAlbum, text(album));
    let artwork = if off { None } else { v.artwork_url };
    set(out, Attr::MediaImageUrl, artwork.unwrap_or("").into());
    set(
        out,
        Attr::MediaType,
        if off { "" } else { media_type(v) }.into(),
    );
}

/// The media type of a HEOS item as the Remote shows it.
const fn content_type(media_type: MediaType) -> MediaContentType {
    if is_radio(media_type) {
        MediaContentType::Radio
    } else {
        MediaContentType::Music
    }
}

/// The Remote shows a HEOS item of this type as radio, see [`content_type`].
const fn is_radio(media_type: MediaType) -> bool {
    matches!(media_type, MediaType::Station)
}

/// The two HEOS items look the same on the Remote: the song, the station, the album and the
/// artist are the same, and both are radio or both are music (see [`content_type`]). White space
/// at the start and the end of a text is ignored, and a blank station is the same as no station,
/// as in [`has_text`]. The picture and the ids are not compared.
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

/// The HEOS item has a song, a station, an album or an artist. An item with only a picture has
/// no text.
pub fn has_text(item: &NowPlaying<'_>) -> bool {
    !is_blank(&item.song)
        || item.station.as_deref().is_some_and(|t| !is_blank(t))
        || !is_blank(&item.album)
        || !is_blank(&item.artist)
}

/// The repeat mode of HEOS as the Remote names it.
const fn remote_repeat(mode: RepeatMode) -> MediaPlayerRepeatMode {
    match mode {
        RepeatMode::Off => MediaPlayerRepeatMode::Off,
        RepeatMode::OnAll => MediaPlayerRepeatMode::All,
        RepeatMode::OnOne => MediaPlayerRepeatMode::One,
    }
}

/// Position in what plays on HEOS, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(
    clippy::struct_field_names,
    reason = "`position` is the value of `media_position`"
)]
pub struct Position {
    pub position: u64,
    /// 0 for a live station.
    pub duration: u64,
    /// The time of `position`, for `media_position_updated_at`. `None`: the controller uses the
    /// time of the send.
    pub updated_at: Option<jiff::Timestamp>,
}

/// The `media_position_updated_at` of `position`. Without a time, the controller gives the
/// position the time of the send, see [`position_timestamp`].
fn position_time(position: Option<Position>) -> Value {
    position
        .and_then(|position| position.updated_at)
        .map_or(Value::Null, |time| position_text(time).into())
}

/// Time of now for `media_position_updated_at`, see [`position_text`].
pub fn position_timestamp() -> String {
    position_text(jiff::Timestamp::now())
}

/// Time for `media_position_updated_at`, like `2026-11-04T15:37:27.106292+00:00`.
pub fn position_text(time: jiff::Timestamp) -> String {
    time.strftime("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()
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

fn set(out: &mut Map<String, Value>, a: Attr, v: Value) {
    out.insert(a.as_ref().into(), v);
}

/// Action to run on the receiver.
#[derive(Debug, Clone)]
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

/// The error for a command name of the Remote that the receiver has no command for.
pub fn no_command(name: &str) -> ServiceError {
    ServiceError::Blocked(format!("the receiver has no command for {name}"))
}

/// Error "invalid parameter: {name}", as the library writes it.
pub fn invalid_param(name: &str) -> ServiceError {
    ServiceError::BadRequest(format!("invalid parameter: {name}"))
}

/// The features of every media player, see [`entity`].
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
const TYPED_FEATURES: &[lib::MediaPlayerFeature] = {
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

/// The features of HEOS. The Remote keeps the features of an entity: a receiver that may have
/// HEOS gets them before HEOS answers.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
const HEOS_FEATURES: [lib::MediaPlayerFeature; 4] = [
    lib::MediaPlayerFeature::MediaPosition,
    lib::MediaPlayerFeature::MediaDuration,
    lib::MediaPlayerFeature::Repeat,
    lib::MediaPlayerFeature::Shuffle,
];

/// The media player entity of a receiver.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the typed entities are used once main.rs runs on ucr-integration"
    )
)]
pub fn entity(cfg: &DeviceConfig) -> lib::Entity<lib::MediaPlayer> {
    use lib::MediaPlayerFeature as T;
    let kind = EntityKind::MediaPlayer;
    let features = TYPED_FEATURES
        .iter()
        .copied()
        .chain(cfg.support_sound_mode.then_some(T::SelectSoundMode))
        // Channel up and down select the tuner presets.
        .chain(cfg.offers(Feature::Tuner).then_some(T::ChannelSwitcher))
        .chain(
            cfg.may_have_heos()
                .then_some(HEOS_FEATURES)
                .into_iter()
                .flatten(),
        );
    lib::MediaPlayer::entity(kind.entity_id(cfg.key()), entity_name(&cfg.name, kind))
        .with_device_class(lib::MediaPlayerDeviceClass::Receiver)
        .with_features(features)
        .with_simple_commands(simple_commands::supported(cfg))
}

/// Map the name of a media player command without parameters to an action, as the remote entity
/// sends its commands: a command id of the Integration API, a command of the table or text for
/// the receiver. The library reads the name, then [`parse`] maps it, so both entities share one
/// mapping. The names `send_cmd`, `send_cmd_sequence` and `stop_send` are `Blocked`. A command
/// that needs a parameter is a bad request with the text of the library: also `seek` and
/// `play_media`, which need a parameter.
pub fn named(name: &str) -> Result<Action, ServiceError> {
    use uc_api::intg::IntgRemoteCommand as W;
    if let Ok(W::SendCmd | W::SendCmdSequence | W::StopSend) = W::from_str(name) {
        // Nothing is sent, and the answer is OK, see `ServiceError::answers_ok`.
        return Err(no_command(name));
    }
    // Not a command id of the API: the text is read here, so it is copied only for the receiver.
    if Cmd::from_str(name).is_err() {
        return match simple_text(name) {
            SimpleText::Entry(entry) => Ok(Action::Simple(entry)),
            SimpleText::Raw => Ok(Action::Raw(name.to_owned())),
            SimpleText::Bad => Err(unknown_command(name)),
        };
    }
    // A command without its parameter. The library gives no other error here.
    lib::MediaPlayerCommand::from_name(name, Map::new())
        .map_err(ServiceError::from)
        .and_then(|cmd| parse(cmd).1)
}

/// Map a media player command of the library to its name for the log and its action. The
/// library has checked the parameters.
///
/// The name is the command id, the name of a command of the table, `"digit"` for a digit above
/// 9, `"repeat"` for a repeat mode that this driver does not know, and `"unknown"` for a command
/// that this driver does not know. For other simple commands the name is `"raw"` or `"simple"`,
/// but the caller logs the text of the command in its place. A command of the Integration API
/// without a receiver command is `Blocked`: nothing is sent, and the answer is OK. A simple
/// command that is not valid text and an unknown command are not supported (501), as the library
/// answers an unknown command id.
pub fn parse(cmd: lib::MediaPlayerCommand) -> (&'static str, Result<Action, ServiceError>) {
    use lib::MediaPlayerCommand as C;
    let (wire, action): (&'static Cmd, Option<Action>) = match cmd {
        C::On => (&Cmd::On, Some(Action::On)),
        C::Off => (&Cmd::Off, Some(Action::Off)),
        C::Toggle => (&Cmd::Toggle, Some(Action::Toggle)),
        C::PlayPause => (&Cmd::PlayPause, Some(Action::PlayPause)),
        C::Stop => (&Cmd::Stop, Some(Action::Stop)),
        C::Previous => (&Cmd::Previous, Some(Action::Previous)),
        C::Next => (&Cmd::Next, Some(Action::Next)),
        C::FastForward => (&Cmd::FastForward, None),
        C::Rewind => (&Cmd::Rewind, None),
        C::Seek { .. } => (&Cmd::Seek, None),
        C::Volume(volume) => (&Cmd::Volume, Some(Action::Volume(volume))),
        C::VolumeUp => (&Cmd::VolumeUp, Some(Action::VolumeUp)),
        C::VolumeDown => (&Cmd::VolumeDown, Some(Action::VolumeDown)),
        C::MuteToggle => (&Cmd::MuteToggle, Some(Action::MuteToggle)),
        C::Mute => (&Cmd::Mute, Some(Action::Mute(true))),
        C::Unmute => (&Cmd::Unmute, Some(Action::Mute(false))),
        C::Repeat(mode) => {
            let mode = match mode {
                lib::RepeatMode::Off => RepeatMode::Off,
                lib::RepeatMode::All => RepeatMode::OnAll,
                lib::RepeatMode::One => RepeatMode::OnOne,
                _ => return crate::entities::not_supported("repeat"),
            };
            (&Cmd::Repeat, Some(Action::Repeat(mode)))
        }
        C::Shuffle(on) => (&Cmd::Shuffle, Some(Action::Shuffle(on))),
        C::ChannelUp => (&Cmd::ChannelUp, Some(Action::ChannelUp)),
        C::ChannelDown => (&Cmd::ChannelDown, Some(Action::ChannelDown)),
        C::CursorUp => (&Cmd::CursorUp, Some(Action::CursorUp)),
        C::CursorDown => (&Cmd::CursorDown, Some(Action::CursorDown)),
        C::CursorLeft => (&Cmd::CursorLeft, Some(Action::CursorLeft)),
        C::CursorRight => (&Cmd::CursorRight, Some(Action::CursorRight)),
        C::CursorEnter => (&Cmd::CursorEnter, Some(Action::CursorEnter)),
        C::Digit(0) => (&Cmd::Digit_0, None),
        C::Digit(1) => (&Cmd::Digit_1, None),
        C::Digit(2) => (&Cmd::Digit_2, None),
        C::Digit(3) => (&Cmd::Digit_3, None),
        C::Digit(4) => (&Cmd::Digit_4, None),
        C::Digit(5) => (&Cmd::Digit_5, None),
        C::Digit(6) => (&Cmd::Digit_6, None),
        C::Digit(7) => (&Cmd::Digit_7, None),
        C::Digit(8) => (&Cmd::Digit_8, None),
        C::Digit(9) => (&Cmd::Digit_9, None),
        C::Digit(_) => return crate::entities::not_supported("digit"),
        C::FunctionRed => (&Cmd::FunctionRed, None),
        C::FunctionGreen => (&Cmd::FunctionGreen, None),
        C::FunctionYellow => (&Cmd::FunctionYellow, None),
        C::FunctionBlue => (&Cmd::FunctionBlue, None),
        C::Home => (&Cmd::Home, None),
        C::Menu => (&Cmd::Menu, Some(Action::Menu)),
        C::ContextMenu => (&Cmd::ContextMenu, Some(Action::ContextMenu)),
        C::Guide => (&Cmd::Guide, None),
        C::Info => (&Cmd::Info, Some(Action::Info)),
        C::Back => (&Cmd::Back, Some(Action::Back)),
        C::SelectSource(source) => (&Cmd::SelectSource, Some(Action::SelectSource(source))),
        C::SelectSoundMode(mode) => (&Cmd::SelectSoundMode, Some(Action::SelectSoundMode(mode))),
        C::Record => (&Cmd::Record, None),
        C::MyRecordings => (&Cmd::MyRecordings, None),
        C::Live => (&Cmd::Live, None),
        C::Eject => (&Cmd::Eject, None),
        C::OpenClose => (&Cmd::OpenClose, None),
        C::AudioTrack => (&Cmd::AudioTrack, None),
        C::Subtitle => (&Cmd::Subtitle, None),
        C::Settings => (&Cmd::Settings, None),
        C::PlayMedia { .. } => (&Cmd::PlayMedia, None),
        C::ClearPlaylist => (&Cmd::ClearPlaylist, None),
        C::Simple(name) => return simple(name),
        _ => return crate::entities::not_supported("unknown"),
    };
    let name = wire.as_ref();
    // A command of the Remote that the receiver does not have: nothing is sent, and the answer is
    // OK, see `ServiceError::answers_ok`.
    (name, action.ok_or_else(|| no_command(name)))
}

/// What the text of a simple command is.
enum SimpleText {
    /// A command of the table.
    Entry(&'static simple_commands::Entry),
    /// Text for the receiver: up to [`MAX_RAW_LEN`] characters of printable ASCII text.
    Raw,
    /// Other text, also empty text: not supported (501).
    Bad,
}

fn simple_text(name: &str) -> SimpleText {
    simple_commands::get(name).map_or_else(
        || {
            if name.is_empty()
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
    ServiceError::NotSupported(format!("unknown command: {}", RemoteText(name)))
}

/// A simple command, see [`SimpleText`]. The names `"raw"` and `"simple"` reach no log: the
/// caller logs the text.
fn simple(name: String) -> (&'static str, Result<Action, ServiceError>) {
    match simple_text(&name) {
        SimpleText::Entry(entry) => (entry.name, Ok(Action::Simple(entry))),
        SimpleText::Raw => ("raw", Ok(Action::Raw(name))),
        SimpleText::Bad => ("simple", Err(unknown_command(&name))),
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

    #[test]
    fn position_timestamp_has_microseconds_and_offset() {
        let ts = position_timestamp();
        let ts = ts.as_str();
        // Same shape as `2026-11-04T15:37:27.106292+00:00`.
        assert_eq!(32, ts.len(), "{ts}");
        assert!(ts.ends_with("+00:00"), "{ts}");
        assert_eq!(Some('.'), ts.chars().nth(19), "{ts}");
        assert!(ts.parse::<jiff::Timestamp>().is_ok(), "{ts}");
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
