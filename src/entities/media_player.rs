// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Media player entity.

use crate::config_store::{DeviceConfig, Feature};
use crate::entities::sensor::{self, absolute_volume};
use crate::entities::{View, is_off, select, simple_commands};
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

/// Highest volume that the Remote can set: the volume in dB plus 80.
const MAX_VOLUME: f32 = Volume::MAX.db_above_min();
/// Longest text that is sent to the receiver as it is. The same limit as in the Python integration.
const MAX_RAW_LEN: usize = 28;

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

/// Map a media player command to an action. A name that is not a command of the Remote is a
/// command of the table or text for the receiver, see [`other_command`].
pub fn command(cmd_id: &str, params: Option<&Map<String, Value>>) -> Result<Action, ServiceError> {
    let Ok(cmd) = Cmd::from_str(cmd_id) else {
        return other_command(cmd_id);
    };
    let action = match cmd {
        Cmd::On => Action::On,
        Cmd::Off => Action::Off,
        Cmd::Toggle => Action::Toggle,
        Cmd::PlayPause => Action::PlayPause,
        Cmd::Stop => Action::Stop,
        Cmd::Previous => Action::Previous,
        Cmd::Next => Action::Next,
        Cmd::Volume => {
            let v = param_f64(params, "volume")?;
            if !(0.0..=100.0).contains(&v) {
                return Err(invalid_param("volume"));
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Action::Volume(v.round() as u8)
        }
        Cmd::VolumeUp => Action::VolumeUp,
        Cmd::VolumeDown => Action::VolumeDown,
        Cmd::MuteToggle => Action::MuteToggle,
        Cmd::Mute => Action::Mute(true),
        Cmd::Unmute => Action::Mute(false),
        Cmd::CursorUp => Action::CursorUp,
        Cmd::CursorDown => Action::CursorDown,
        Cmd::CursorLeft => Action::CursorLeft,
        Cmd::CursorRight => Action::CursorRight,
        Cmd::CursorEnter => Action::CursorEnter,
        Cmd::Back => Action::Back,
        Cmd::Menu => Action::Menu,
        Cmd::ContextMenu => Action::ContextMenu,
        Cmd::Info => Action::Info,
        Cmd::ChannelUp => Action::ChannelUp,
        Cmd::ChannelDown => Action::ChannelDown,
        Cmd::SelectSource => Action::SelectSource(param_str(params, "source")?.into()),
        Cmd::SelectSoundMode => Action::SelectSoundMode(param_str(params, "mode")?.into()),
        Cmd::Repeat => {
            let mode = MediaPlayerRepeatMode::from_str(param_str(params, "repeat")?)
                .map_err(|_| invalid_param("repeat"))?;
            Action::Repeat(match mode {
                MediaPlayerRepeatMode::Off => RepeatMode::Off,
                MediaPlayerRepeatMode::All => RepeatMode::OnAll,
                MediaPlayerRepeatMode::One => RepeatMode::OnOne,
            })
        }
        Cmd::Shuffle => Action::Shuffle(
            param(params, "shuffle")?
                .as_bool()
                .ok_or_else(|| invalid_param("shuffle"))?,
        ),
        // A command of the Remote that the receiver does not have, for example `fast_forward`:
        // nothing is sent, and the answer is OK, see `ServiceError::answers_ok`.
        _ => return Err(no_command(cmd_id)),
    };
    Ok(action)
}

/// The error for a command name of the Remote that the receiver has no command for.
pub fn no_command(name: &str) -> ServiceError {
    ServiceError::Blocked(format!("the receiver has no command for {name}"))
}

/// A command of the table, or text for the receiver: up to [`MAX_RAW_LEN`] characters of printable
/// ASCII text.
fn other_command(cmd_id: &str) -> Result<Action, ServiceError> {
    if let Some(entry) = simple_commands::get(cmd_id) {
        return Ok(Action::Simple(entry));
    }
    if cmd_id.len() > MAX_RAW_LEN || !cmd_id.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(ServiceError::BadRequest(format!(
            "Unknown command: {}",
            RemoteText(cmd_id)
        )));
    }
    Ok(Action::Raw(cmd_id.to_owned()))
}

/// Value of a required parameter. The rule for all required command parameters: a parameter that
/// is absent gives "Missing parameter: {name}". A parameter that is present with a wrong type or
/// a bad value gives [`invalid_param`]. JSON `null` is present.
pub fn param<'a>(
    params: Option<&'a Map<String, Value>>,
    name: &str,
) -> Result<&'a Value, ServiceError> {
    params
        .and_then(|p| p.get(name))
        .ok_or_else(|| ServiceError::BadRequest(format!("Missing parameter: {name}")))
}

/// Error "Invalid parameter: {name}", see [`param`].
pub fn invalid_param(name: &str) -> ServiceError {
    ServiceError::BadRequest(format!("Invalid parameter: {name}"))
}

/// Text parameter, see [`param`].
pub fn param_str<'a>(
    params: Option<&'a Map<String, Value>>,
    name: &str,
) -> Result<&'a str, ServiceError> {
    param(params, name)?
        .as_str()
        .ok_or_else(|| invalid_param(name))
}

/// Number parameter, see [`param`]. A number as text is accepted. `NaN` and infinite values are
/// rejected.
pub fn param_f64(params: Option<&Map<String, Value>>, name: &str) -> Result<f64, ServiceError> {
    let value = param(params, name)?;
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
        .filter(|v: &f64| v.is_finite())
        .ok_or_else(|| invalid_param(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::tests::json_params;
    use proptest::prelude::*;

    #[test]
    fn a_required_parameter_is_missing_or_invalid() {
        let bad = |text: &str| Some(ServiceError::BadRequest(text.into()));
        let params = |value: Value| value.as_object().cloned();
        let shuffle = |value| command("shuffle", params(value).as_ref()).err();
        assert_eq!(
            bad("Missing parameter: shuffle"),
            command("shuffle", None).err()
        );
        assert_eq!(bad("Missing parameter: shuffle"), shuffle(json!({})));
        assert_eq!(
            bad("Invalid parameter: shuffle"),
            shuffle(json!({ "shuffle": "on" }))
        );
        assert_eq!(
            bad("Invalid parameter: shuffle"),
            shuffle(json!({ "shuffle": null }))
        );
        assert_eq!(None, shuffle(json!({ "shuffle": true })));

        let text = |value| param_str(params(value).as_ref(), "source").map(str::to_owned);
        assert_eq!(
            bad("Missing parameter: source"),
            param_str(None, "source").err()
        );
        assert_eq!(bad("Missing parameter: source"), text(json!({})).err());
        assert_eq!(
            bad("Invalid parameter: source"),
            text(json!({ "source": 1 })).err()
        );
        assert_eq!(Ok("CD".to_owned()), text(json!({ "source": "CD" })));
    }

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

    #[test]
    fn commands_map_to_actions() {
        assert!(matches!(command("on", None), Ok(Action::On)));
        let params = json!({ "volume": 40 });
        assert!(matches!(
            command("volume", params.as_object()),
            Ok(Action::Volume(40))
        ));
        assert!(command("volume", None).is_err());
        assert!(matches!(command("OUTPUT_1", None), Ok(Action::Simple(_))));
        // Unknown text goes to the receiver, if it can take it.
        assert!(matches!(command("PWON", None), Ok(Action::Raw(_))));
        // A command of the Remote without a receiver command is not sent as text.
        for name in [
            "fast_forward",
            "rewind",
            "seek",
            "digit_0",
            "function_red",
            "home",
        ] {
            assert!(
                matches!(command(name, None), Err(ServiceError::Blocked(_))),
                "{name}"
            );
        }
        assert!(command(&"X".repeat(29), None).is_err());
        assert!(command("caf\u{e9}", None).is_err());
        assert!(command("PW\u{7f}", None).is_err());
        assert_eq!(
            Some(ServiceError::BadRequest(
                r#"Unknown command: "PW\rZMOFF""#.into()
            )),
            command("PW\rZMOFF", None).err()
        );
    }

    /// A command name of the Remote is never sent to the receiver as text.
    #[test]
    fn a_command_of_the_remote_is_an_action_or_blocked() {
        use strum::VariantNames;
        const WITH_ACTION: &[&str] = &[
            "on",
            "off",
            "toggle",
            "play_pause",
            "stop",
            "previous",
            "next",
            "volume",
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
            "channel_up",
            "channel_down",
            "select_source",
            "select_sound_mode",
            "repeat",
            "shuffle",
        ];
        for name in WITH_ACTION {
            assert!(Cmd::VARIANTS.contains(name), "{name}");
        }
        let params = json!({
            "volume": 40, "source": "CD", "mode": "STEREO", "repeat": "ALL", "shuffle": true
        });
        for name in Cmd::VARIANTS {
            let result = command(name, params.as_object());
            if WITH_ACTION.contains(name) {
                assert!(
                    matches!(result, Ok(ref a) if !matches!(a, Action::Raw(_) | Action::Simple(_))),
                    "{name}: {result:?}"
                );
            } else {
                assert!(
                    matches!(result, Err(ServiceError::Blocked(_))),
                    "{name}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn repeat_and_shuffle_take_their_parameter() {
        let repeat = |mode: &str| command("repeat", json!({ "repeat": mode }).as_object());
        assert!(matches!(
            repeat("ALL"),
            Ok(Action::Repeat(RepeatMode::OnAll))
        ));
        assert!(matches!(
            repeat("ONE"),
            Ok(Action::Repeat(RepeatMode::OnOne))
        ));
        assert!(matches!(repeat("OFF"), Ok(Action::Repeat(RepeatMode::Off))));
        assert!(repeat("all").is_err());
        assert!(command("repeat", None).is_err());
        let shuffle = json!({ "shuffle": true });
        assert!(matches!(
            command("shuffle", shuffle.as_object()),
            Ok(Action::Shuffle(true))
        ));
        let text = json!({ "shuffle": "true" });
        assert!(command("shuffle", text.as_object()).is_err());
    }

    /// A media player command name, printable ASCII, any ASCII, or any text.
    fn cmd_id() -> impl Strategy<Value = String> {
        use strum::VariantNames;
        prop_oneof![
            proptest::sample::select(Cmd::VARIANTS).prop_map(str::to_owned),
            "[ -~]{0,40}",
            "[\\x00-\\x7f]{0,40}",
            "\\PC{0,40}",
        ]
    }

    proptest! {
        #[test]
        fn command_never_panics(
            cmd_id in cmd_id(),
            params in json_params(&["volume", "source", "mode", "repeat", "shuffle"]),
        ) {
            match command(&cmd_id, params.as_ref()) {
                Ok(Action::Raw(text)) => {
                    prop_assert_eq!(&cmd_id, &text);
                    prop_assert!(text.len() <= MAX_RAW_LEN);
                    prop_assert!(text.bytes().all(|b| (0x20..=0x7e).contains(&b)));
                }
                Ok(Action::Volume(v)) => prop_assert!(v <= 100),
                _ => {}
            }
        }

        #[test]
        fn volume_accepts_0_to_100(v in any::<f64>(), as_text in any::<bool>()) {
            let value = if as_text { Value::from(v.to_string()) } else { Value::from(v) };
            let p = json!({ "volume": value });
            let valid = v.is_finite() && (0.0..=100.0).contains(&v);
            match command("volume", p.as_object()) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                Ok(Action::Volume(n)) => prop_assert!(valid && n == v.round() as u8),
                Ok(other) => prop_assert!(false, "{other:?}"),
                Err(_) => prop_assert!(!valid),
            }
        }

        #[test]
        fn volume_in_range_maps_to_the_rounded_value(v in 0.0..=100.0f64) {
            let p = json!({ "volume": v });
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let expected = v.round() as u8;
            prop_assert!(matches!(
                command("volume", p.as_object()),
                Ok(Action::Volume(n)) if n == expected
            ));
        }
    }
}
