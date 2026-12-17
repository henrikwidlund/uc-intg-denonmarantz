// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The attributes of the actor as typed updates of the library.
//!
//! The actor sends all attributes of each entity as a JSON map. The link keeps the last value of
//! each attribute in an [`AttrCache`]: [`AttrCache::apply`] builds the update of the library from
//! the values that changed. A value that is not known while the start of a connection runs does
//! not replace a known one (see `entities::keep_known`), and an entity that is added later gets
//! the known values. The position and its time of the media player are not kept: each pair goes
//! to the position pre-filter of the link. [`update`] builds the update of the library from a map.
//!
//! The JSON maps of the actor go away when the actor sends typed updates.

use crate::driver::position::{PlayerChange, Position};
use crate::entities::{self, EntityKind, NumberKind, SelectKind, SensorKind, SwitchKind};
use jiff::Timestamp;
use log::warn;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::str::FromStr;
use uc_api::{
    MediaPlayerAttribute as PlayerAttr, NumberAttribute, RemoteAttribute, SelectAttribute,
    SensorAttribute, SwitchAttribute,
};
use ucr_integration::entity::{
    MediaPlayerState, MediaPlayerUpdate, NumberState, NumberUpdate, RemoteState, RemoteUpdate,
    RepeatMode, SelectState, SelectUpdate, SensorState, SensorUpdate, SwitchState, SwitchUpdate,
};

/// The last value of each attribute that the actor sent, per entity, without the position and
/// its time of the media player. See [`Self::apply`].
#[derive(Debug, Default)]
pub struct AttrCache(HashMap<EntityKind, Map<String, Value>>);

impl AttrCache {
    /// The update of the library for the attributes `attrs` of `kind`, and store them. `None` if
    /// nothing changed. In this order:
    /// 1. With `start_pending`, a value that is not known does not replace a stored one, see
    ///    [`entities::keep_known`].
    /// 2. A value equal to the stored one is left out. The position and its time of the media
    ///    player are never stored, so they always stay: the position pre-filter of the link
    ///    decides on each pair.
    /// 3. A time of the position without a position is left out.
    /// 4. The update is built from what is left, and the cache stores it.
    pub fn apply(
        &mut self,
        kind: EntityKind,
        mut attrs: Map<String, Value>,
        start_pending: bool,
    ) -> Option<KindUpdate> {
        let player = kind == EntityKind::MediaPlayer;
        let slot = self.0.entry(kind);
        if let Entry::Occupied(cached) = &slot {
            let cached = cached.get();
            if start_pending {
                entities::keep_known(kind, cached, &mut attrs);
            }
            attrs.retain(|name, value| cached.get(name) != Some(value));
        }
        if player && !attrs.contains_key(POSITION) {
            attrs.remove(POSITION_TIME);
        }
        if attrs.is_empty() {
            return None;
        }
        let update = update(kind, &attrs);
        if player {
            attrs.remove(POSITION);
            attrs.remove(POSITION_TIME);
        }
        match slot {
            Entry::Occupied(mut cached) => cached.get_mut().extend(attrs),
            Entry::Vacant(slot) => {
                slot.insert(attrs);
            }
        }
        Some(update)
    }

    /// Forget the stored attributes of `kind`.
    pub fn remove(&mut self, kind: EntityKind) {
        self.0.remove(&kind);
    }

    /// The stored attributes of `kind`. `None` if the actor sent none, or after [`Self::remove`].
    pub fn get(&self, kind: EntityKind) -> Option<&Map<String, Value>> {
        self.0.get(&kind)
    }
}

/// The attribute with the position of the media player.
const POSITION: &str = "media_position";

/// The attribute with the time of [`POSITION`].
const POSITION_TIME: &str = "media_position_updated_at";

/// The update of one entity for the library.
#[derive(Debug, Clone, PartialEq)]
pub enum KindUpdate {
    /// Goes through the position pre-filter of the link.
    MediaPlayer(PlayerChange),
    Remote(RemoteUpdate),
    Select(SelectKind, SelectUpdate),
    Sensor(SensorKind, SensorUpdate),
    Switch(SwitchKind, SwitchUpdate),
    Number(NumberKind, NumberUpdate),
}

/// The update of the entity `kind` with the attributes `attrs`. A value that is `null` (not
/// known) is left out where the library has no value for it.
pub fn update(kind: EntityKind, attrs: &Map<String, Value>) -> KindUpdate {
    kind_update(kind, attrs, &mut |name| warn_unmapped(kind, name))
}

fn warn_unmapped(kind: EntityKind, name: &str) {
    warn!("{kind:?}: the attribute {name} or its value has no update of the library");
}

/// [`update`] that calls `unmapped` with the name of each attribute that has no update: an
/// unknown name, or a value of the wrong type.
fn kind_update(
    kind: EntityKind,
    attrs: &Map<String, Value>,
    unmapped: &mut impl FnMut(&str),
) -> KindUpdate {
    match kind {
        EntityKind::MediaPlayer => KindUpdate::MediaPlayer(player(attrs, unmapped)),
        EntityKind::Remote => {
            let mut update = RemoteUpdate::new();
            each(attrs, unmapped, |attr, value| match attr {
                RemoteAttribute::State => power_state(
                    value,
                    [RemoteState::On, RemoteState::Off],
                    [RemoteState::Unavailable, RemoteState::Unknown],
                )
                .is_some_and(|state| set(&mut update, |u| u.state(state))),
            });
            KindUpdate::Remote(update)
        }
        EntityKind::Select(k) => {
            let mut update = SelectUpdate::new();
            each(attrs, unmapped, |attr, value| match attr {
                SelectAttribute::State => basic_state(
                    value,
                    [
                        SelectState::On,
                        SelectState::Unavailable,
                        SelectState::Unknown,
                    ],
                )
                .is_some_and(|state| set(&mut update, |u| u.state(state))),
                SelectAttribute::CurrentOption => option_text(value)
                    .is_some_and(|option| set(&mut update, |u| u.current_option(option))),
                SelectAttribute::Options => value
                    .as_array()
                    .and_then(|list| list.iter().map(option_text).collect::<Option<Vec<_>>>())
                    .is_some_and(|options| set(&mut update, |u| u.options(options))),
            });
            KindUpdate::Select(k, update)
        }
        EntityKind::Sensor(k) => {
            let mut update = SensorUpdate::new();
            each(attrs, unmapped, |attr, value| match attr {
                SensorAttribute::State => basic_state(
                    value,
                    [
                        SensorState::On,
                        SensorState::Unavailable,
                        SensorState::Unknown,
                    ],
                )
                .is_some_and(|state| set(&mut update, |u| u.state(state))),
                SensorAttribute::Value => match value {
                    Value::Null => set(&mut update, |u| u.no_value()),
                    Value::String(text) => set(&mut update, |u| u.value(text.as_str())),
                    _ => value
                        .as_f64()
                        .is_some_and(|number| set(&mut update, |u| u.value(number))),
                },
                // The library cannot send a unit of null.
                SensorAttribute::Unit => {
                    value.is_null()
                        || value
                            .as_str()
                            .is_some_and(|unit| set(&mut update, |u| u.unit(unit)))
                }
            });
            KindUpdate::Sensor(k, update)
        }
        EntityKind::Switch(k) => {
            let mut update = SwitchUpdate::new();
            each(attrs, unmapped, |attr, value| match attr {
                SwitchAttribute::State => power_state(
                    value,
                    [SwitchState::On, SwitchState::Off],
                    [SwitchState::Unavailable, SwitchState::Unknown],
                )
                .is_some_and(|state| set(&mut update, |u| u.state(state))),
            });
            KindUpdate::Switch(k, update)
        }
        EntityKind::Number(k) => {
            let mut update = NumberUpdate::new();
            each(attrs, unmapped, |attr, value| match attr {
                NumberAttribute::State => basic_state(
                    value,
                    [
                        NumberState::On,
                        NumberState::Unavailable,
                        NumberState::Unknown,
                    ],
                )
                .is_some_and(|state| set(&mut update, |u| u.state(state))),
                NumberAttribute::Value => {
                    if value.is_null() {
                        set(&mut update, |u| u.no_value())
                    } else {
                        value
                            .as_f64()
                            .is_some_and(|number| set(&mut update, |u| u.value(number)))
                    }
                }
            });
            KindUpdate::Number(k, update)
        }
    }
}

/// The change of the media player in `attrs`. A volume or a mute that is `null` (not known) is
/// left out. Calls `unmapped` as [`kind_update`] does.
fn player(attrs: &Map<String, Value>, unmapped: &mut impl FnMut(&str)) -> PlayerChange {
    let mut change = PlayerChange::default();
    let mut update = MediaPlayerUpdate::new();
    let mut seconds = None;
    let mut at = None;
    each(attrs, unmapped, |attr, value| {
        let update = &mut update;
        match attr {
            PlayerAttr::State => value
                .as_str()
                .and_then(player_state)
                .map(|state| change.state = Some(state))
                .is_some(),
            // The library cannot send a volume or a mute of null.
            PlayerAttr::Volume => {
                value.is_null()
                    || value
                        .as_f64()
                        .is_some_and(|volume| set(update, |u| u.volume(level(volume))))
            }
            PlayerAttr::Muted => {
                value.is_null()
                    || value
                        .as_bool()
                        .is_some_and(|muted| set(update, |u| u.muted(muted)))
            }
            PlayerAttr::MediaPosition => value
                .as_u64()
                .map(|position| seconds = Some(whole_seconds(position)))
                .is_some(),
            PlayerAttr::MediaPositionUpdatedAt => {
                value.is_null()
                    || value
                        .as_str()
                        .and_then(|time| time.parse::<Timestamp>().ok())
                        .map(|time| at = Some(time))
                        .is_some()
            }
            PlayerAttr::MediaDuration => value
                .as_u64()
                .map(|duration| change.duration = Some(whole_seconds(duration)))
                .is_some(),
            PlayerAttr::MediaTitle => value.as_str().is_some_and(|t| set(update, |u| u.title(t))),
            PlayerAttr::MediaArtist => value.as_str().is_some_and(|t| set(update, |u| u.artist(t))),
            PlayerAttr::MediaAlbum => value.as_str().is_some_and(|t| set(update, |u| u.album(t))),
            PlayerAttr::MediaImageUrl => value
                .as_str()
                .is_some_and(|t| set(update, |u| u.image_url(t))),
            PlayerAttr::MediaType => value
                .as_str()
                .is_some_and(|t| set(update, |u| u.media_type(t))),
            PlayerAttr::Repeat => value
                .as_str()
                .and_then(repeat_mode)
                .is_some_and(|mode| set(update, |u| u.repeat(mode))),
            PlayerAttr::Shuffle => value
                .as_bool()
                .is_some_and(|shuffle| set(update, |u| u.shuffle(shuffle))),
            PlayerAttr::Source => value.as_str().is_some_and(|t| set(update, |u| u.source(t))),
            PlayerAttr::SourceList => {
                texts(value).is_some_and(|list| set(update, |u| u.source_list(list)))
            }
            PlayerAttr::SoundMode => value
                .as_str()
                .is_some_and(|t| set(update, |u| u.sound_mode(t))),
            PlayerAttr::SoundModeList => {
                texts(value).is_some_and(|list| set(update, |u| u.sound_mode_list(list)))
            }
            // The actor does not send these.
            PlayerAttr::MediaId
            | PlayerAttr::MediaImageUrlSmall
            | PlayerAttr::MediaImageUrlMedium
            | PlayerAttr::MediaImageUrlLarge
            | PlayerAttr::MediaPlaylist
            | PlayerAttr::SearchMediaClasses
            | PlayerAttr::PlayMediaAction => false,
        }
    });
    // A time without a position is not sent.
    change.position = seconds.map(|seconds| Position { seconds, at });
    change.update = (update != MediaPlayerUpdate::new()).then_some(update);
    change
}

/// Call `f` with each attribute of `attrs` whose name is an attribute `A` of the API. `f` returns
/// whether the value has an update. `unmapped` gets the names of the other attributes.
fn each<A: FromStr>(
    attrs: &Map<String, Value>,
    unmapped: &mut impl FnMut(&str),
    mut f: impl FnMut(A, &Value) -> bool,
) {
    for (name, value) in attrs {
        if !name.parse::<A>().is_ok_and(|attr| f(attr, value)) {
            unmapped(name);
        }
    }
}

/// Replace `update` with the result of the setter `f`. Returns `true`.
fn set<U: Default>(update: &mut U, f: impl FnOnce(U) -> U) -> bool {
    *update = f(std::mem::take(update));
    true
}

/// The states `ON`, `UNAVAILABLE` and `UNKNOWN`, as `[on, unavailable, unknown]`.
fn basic_state<S: Copy>(value: &Value, [on, unavailable, unknown]: [S; 3]) -> Option<S> {
    match value.as_str()? {
        "ON" => Some(on),
        "UNAVAILABLE" => Some(unavailable),
        "UNKNOWN" => Some(unknown),
        _ => None,
    }
}

/// The states `ON` and `OFF` as `[on, off]`, and `UNAVAILABLE` and `UNKNOWN` as
/// `[unavailable, unknown]`.
fn power_state<S: Copy>(
    value: &Value,
    [on, off]: [S; 2],
    [unavailable, unknown]: [S; 2],
) -> Option<S> {
    match value.as_str()? {
        "OFF" => Some(off),
        _ => basic_state(value, [on, unavailable, unknown]),
    }
}

fn player_state(text: &str) -> Option<MediaPlayerState> {
    Some(match text {
        "ON" => MediaPlayerState::On,
        "OFF" => MediaPlayerState::Off,
        "PLAYING" => MediaPlayerState::Playing,
        "PAUSED" => MediaPlayerState::Paused,
        "STANDBY" => MediaPlayerState::Standby,
        "BUFFERING" => MediaPlayerState::Buffering,
        "UNAVAILABLE" => MediaPlayerState::Unavailable,
        "UNKNOWN" => MediaPlayerState::Unknown,
        _ => return None,
    })
}

fn repeat_mode(text: &str) -> Option<RepeatMode> {
    Some(match text {
        "OFF" => RepeatMode::Off,
        "ALL" => RepeatMode::All,
        "ONE" => RepeatMode::One,
        _ => return None,
    })
}

/// The volume of the Remote from 0 to 100, rounded down to a whole number: the Remote never
/// shows a higher volume than the receiver has.
const fn level(volume: f64) -> u8 {
    volume.floor().clamp(0.0, 100.0) as u8
}

fn whole_seconds(seconds: u64) -> u32 {
    u32::try_from(seconds).unwrap_or(u32::MAX)
}

/// The entries of a list of texts. `None` if an entry is not a text.
fn texts(value: &Value) -> Option<impl Iterator<Item = &str>> {
    let list = value.as_array()?;
    list.iter()
        .all(Value::is_string)
        .then(|| list.iter().filter_map(Value::as_str))
}

/// An option of a select. A numeric select has numbers: the library sends them as text.
fn option_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_store::{CommApiVersion, DeviceConfig};
    use crate::driver::position::PositionFilter;
    use crate::entities::media_player::position_text;
    use crate::entities::{self, View};
    use crate::test_support::{ALLOC_RUNS, alloc_count};
    use denon_marantz::State;
    use denon_marantz::proto::telnet::Message;
    use serde_json::json;
    use uc_api::MediaPlayerAttribute as Attr;
    use ucr_integration::entity::{EntityKind as _, MediaPlayer};

    fn map(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            other => panic!("not a map: {other}"),
        }
    }

    /// A receiver with HEOS that uses telnet.
    fn heos_cfg() -> DeviceConfig {
        DeviceConfig {
            comm_api_version: CommApiVersion::parse("0301"),
            ..entities::tests::cfg(true, true)
        }
    }

    /// A state from telnet lines.
    fn state(lines: &[&str]) -> State {
        let mut state = State::new(true);
        for line in lines {
            let message = Message::parse(line).unwrap_or_else(|| panic!("not a message: {line}"));
            state.apply_message(&message);
        }
        state
    }

    fn view<'a>(state: &'a State, cfg: &'a DeviceConfig, connected: bool) -> View<'a> {
        View {
            state,
            cfg,
            connected,
            artwork_url: None,
            paused: false,
            sound_mode: entities::select::active_sound_mode(state, true).option(),
            sound_groups: true,
            heos: None,
            position: None,
            play_state_pending: false,
            keep_position: false,
        }
    }

    /// The media player attributes as the actor builds them.
    fn player_attrs(lines: &[&str]) -> Map<String, Value> {
        let (cfg, state) = (heos_cfg(), state(lines));
        let mut out = Map::new();
        entities::attributes(&view(&state, &cfg, true), EntityKind::MediaPlayer, &mut out);
        out
    }

    /// The change of the media player in `attrs`.
    fn player_change(attrs: &Map<String, Value>) -> PlayerChange {
        match update(EntityKind::MediaPlayer, attrs) {
            KindUpdate::MediaPlayer(change) => change,
            other => panic!("not the media player: {other:?}"),
        }
    }

    /// The names of the attributes that have no update.
    fn unmapped(kind: EntityKind, attrs: &Map<String, Value>) -> Vec<String> {
        let mut names = Vec::new();
        kind_update(kind, attrs, &mut |name| names.push(name.to_owned()));
        names
    }

    /// The state of a fake HEOS player that plays a song.
    async fn heos_player() -> denon_marantz::heos::PlayerState {
        use crate::test_support::{FakeHeos, HeosItem};
        let fake = FakeHeos::start("127.0.0.1", HeosItem::song()).await;
        let heos = denon_marantz::heos::Heos::connect_with("127.0.0.1", fake.config())
            .await
            .expect("connect");
        heos.players().into_iter().next().expect("state")
    }

    #[tokio::test]
    async fn every_attribute_of_the_actor_has_an_update() {
        let on = [
            "PWON",
            "MV45",
            "MUON",
            "SIGAME",
            "MSSTEREO",
            "PSTONE CTRL ON",
            "PSBAS 50",
        ];
        let configs = [
            heos_cfg(),
            entities::tests::cfg(true, false),
            entities::tests::cfg(false, false),
        ];
        let mut names = 0;
        for cfg in &configs {
            for lines in [&on[..], &["PWON"], &["PWSTANDBY"]] {
                let state = state(lines);
                for connected in [true, false] {
                    let v = view(&state, cfg, connected);
                    let mut levels = Map::new();
                    entities::media_player::level_attributes(&v, &mut levels);
                    assert_eq!(
                        Vec::<String>::new(),
                        unmapped(EntityKind::MediaPlayer, &levels)
                    );
                    for kind in EntityKind::all(cfg) {
                        for build in [entities::attributes, entities::current_attributes] {
                            let mut attrs = Map::new();
                            build(&v, kind, &mut attrs);
                            names += attrs.len();
                            assert_eq!(
                                Vec::<String>::new(),
                                unmapped(kind, &attrs),
                                "{kind:?} {attrs:?}"
                            );
                        }
                    }
                }
            }
        }
        assert!(names > 1000, "{names}");

        // HEOS plays a song, with a position that has a time.
        let player = heos_player().await;
        let (cfg, state) = (heos_cfg(), state(&["PWON", "SINET", "MV45", "MUON"]));
        let time: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let position = entities::media_player::Position {
            position: 65,
            duration: 300,
            updated_at: Some(time),
        };
        let v = View {
            heos: Some(&player),
            position: Some(position),
            ..view(&state, &cfg, true)
        };
        for kind in EntityKind::all(&cfg) {
            let mut attrs = Map::new();
            entities::attributes(&v, kind, &mut attrs);
            assert_eq!(
                Vec::<String>::new(),
                unmapped(kind, &attrs),
                "{kind:?} {attrs:?}"
            );
            if kind == EntityKind::MediaPlayer {
                assert_eq!(Some(&json!(position_text(time))), attrs.get(POSITION_TIME));
                assert_eq!(Some(&json!("A Song")), attrs.get("media_title"));
            }
        }
    }

    #[test]
    fn a_name_or_a_value_without_an_update_is_reported() {
        let attrs = map(json!({
            "media_playlist": "List",
            "no_attribute": 1,
            "volume": "loud",
            "state": "SLEEPING",
            "muted": true,
        }));
        let mut names = unmapped(EntityKind::MediaPlayer, &attrs);
        names.sort_unstable();
        assert_eq!(
            vec!["media_playlist", "no_attribute", "state", "volume"],
            names
        );
        let sensor = EntityKind::Sensor(SensorKind::Mute);
        let attrs = map(json!({ "value": [1], "unit": 2, "options": [] }));
        let mut names = unmapped(sensor, &attrs);
        names.sort_unstable();
        assert_eq!(vec!["options", "unit", "value"], names);
    }

    #[test]
    fn the_media_player_maps_its_attributes() {
        let time: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let attrs = map(json!({
            "state": "PLAYING",
            "volume": 45.5,
            "muted": true,
            "source": "Tuner",
            "source_list": ["Tuner", "DVD"],
            "sound_mode": "STEREO",
            "sound_mode_list": ["STEREO", "MOVIE"],
            "media_title": "Song",
            "media_artist": "Artist",
            "media_album": "Album",
            "media_image_url": "http://192.0.2.1/art.jpg",
            "media_type": "music",
            "repeat": "ALL",
            "shuffle": true,
            "media_position": 65,
            "media_duration": 300,
            "media_position_updated_at": position_text(time),
        }));
        let other = MediaPlayerUpdate::new()
            .volume(45)
            .muted(true)
            .source("Tuner")
            .source_list(["Tuner", "DVD"])
            .sound_mode("STEREO")
            .sound_mode_list(["STEREO", "MOVIE"])
            .title("Song")
            .artist("Artist")
            .album("Album")
            .image_url("http://192.0.2.1/art.jpg")
            .media_type("music")
            .repeat(RepeatMode::All)
            .shuffle(true);
        let expected = PlayerChange {
            update: Some(other),
            clear_media: false,
            state: Some(MediaPlayerState::Playing),
            duration: Some(300),
            position: Some(Position {
                seconds: 65,
                at: Some(time),
            }),
        };
        assert_eq!(expected, player_change(&attrs));
        assert_eq!(
            KindUpdate::MediaPlayer(expected),
            update(EntityKind::MediaPlayer, &attrs)
        );

        for (text, state) in [
            ("ON", MediaPlayerState::On),
            ("OFF", MediaPlayerState::Off),
            ("PAUSED", MediaPlayerState::Paused),
            ("STANDBY", MediaPlayerState::Standby),
            ("BUFFERING", MediaPlayerState::Buffering),
            ("UNAVAILABLE", MediaPlayerState::Unavailable),
            ("UNKNOWN", MediaPlayerState::Unknown),
        ] {
            let change = player_change(&map(json!({ "state": text })));
            assert_eq!(Some(state), change.state, "{text}");
            assert_eq!(None, change.update, "{text}");
        }
        for (text, mode) in [("OFF", RepeatMode::Off), ("ONE", RepeatMode::One)] {
            let change = player_change(&map(json!({ "repeat": text })));
            assert_eq!(Some(MediaPlayerUpdate::new().repeat(mode)), change.update);
        }
    }

    /// The Remote never shows a higher volume than the receiver: a half step is rounded down.
    #[test]
    fn the_volume_is_rounded_down() {
        for (volume, expected) in [(39.5, 39), (40.0, 40), (0.5, 0), (98.0, 98), (-1.0, 0)] {
            assert_eq!(expected, level(volume), "{volume}");
        }
        assert_eq!(100, level(120.0));
    }

    #[test]
    fn an_unknown_volume_or_mute_is_left_out() {
        let nulls = map(json!({ "volume": null, "muted": null }));
        assert_eq!(PlayerChange::default(), player_change(&nulls));
        // As the actor sends them before the receiver reported them.
        let attrs = player_attrs(&["PWON"]);
        assert_eq!(Some(&Value::Null), attrs.get("volume"));
        assert_eq!(Some(&Value::Null), attrs.get("muted"));
        let mut known = attrs.clone();
        known.remove("volume");
        known.remove("muted");
        assert_eq!(player_change(&known), player_change(&attrs));
    }

    #[test]
    fn position_attribute_names_are_the_ones_of_the_api() {
        let time: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let mut attrs = Map::new();
        attrs.insert(Attr::MediaPosition.as_ref().into(), 65.into());
        attrs.insert(Attr::MediaDuration.as_ref().into(), 300.into());
        attrs.insert(
            Attr::MediaPositionUpdatedAt.as_ref().into(),
            position_text(time).into(),
        );
        let change = player_change(&attrs);
        let position = Position {
            seconds: 65,
            at: Some(time),
        };
        assert_eq!(Some(position), change.position);
        assert_eq!(Some(300), change.duration);
        assert_eq!(None, change.update);
        assert_eq!(Attr::MediaPosition.as_ref(), POSITION);
        assert_eq!(Attr::MediaPositionUpdatedAt.as_ref(), POSITION_TIME);
    }

    #[test]
    fn a_null_position_time_is_no_time() {
        // Without a HEOS player, the actor sends the position 0 without a time.
        let attrs = player_attrs(&["PWON", "SIDVD"]);
        assert_eq!(Some(&Value::Null), attrs.get("media_position_updated_at"));
        let change = player_change(&attrs);
        let position = Position {
            seconds: 0,
            at: None,
        };
        assert_eq!(Some(position), change.position);
        assert_eq!(Some(0), change.duration);
        // A time without a position is not sent.
        let time_only = map(json!({ "media_position_updated_at": null }));
        assert_eq!(PlayerChange::default(), player_change(&time_only));
    }

    #[test]
    fn the_remote_maps_its_state() {
        for (text, state) in [
            ("ON", RemoteState::On),
            ("OFF", RemoteState::Off),
            ("UNAVAILABLE", RemoteState::Unavailable),
            ("UNKNOWN", RemoteState::Unknown),
        ] {
            assert_eq!(
                KindUpdate::Remote(state.into()),
                update(EntityKind::Remote, &map(json!({ "state": text })))
            );
        }
    }

    #[test]
    fn a_select_maps_its_attributes() {
        let kind = SelectKind::InputSource;
        let attrs = map(json!({
            "state": "ON",
            "options": ["Tuner", "DVD"],
            "current_option": "DVD",
        }));
        let expected = SelectUpdate::new()
            .state(SelectState::On)
            .options(["Tuner", "DVD"])
            .current_option("DVD");
        assert_eq!(
            KindUpdate::Select(kind, expected),
            update(EntityKind::Select(kind), &attrs)
        );
        // A numeric select sends its options as text.
        let kind = SelectKind::TunerPreset;
        let attrs = map(json!({
            "state": "UNAVAILABLE",
            "options": [1, 2, "--"],
            "current_option": 2,
        }));
        let expected = SelectUpdate::new()
            .state(SelectState::Unavailable)
            .options(["1", "2", "--"])
            .current_option("2");
        assert_eq!(
            KindUpdate::Select(kind, expected),
            update(EntityKind::Select(kind), &attrs)
        );
    }

    #[test]
    fn a_sensor_maps_numbers_texts_and_units() {
        let sensor = |attrs: Value| {
            let kind = SensorKind::VolumeDb;
            match update(EntityKind::Sensor(kind), &map(attrs)) {
                KindUpdate::Sensor(k, update) if k == kind => update,
                other => panic!("not the sensor: {other:?}"),
            }
        };
        let number = json!({ "state": "ON", "value": -35.5, "unit": "dB" });
        let expected = SensorUpdate::new()
            .state(SensorState::On)
            .value(-35.5)
            .unit("dB");
        assert_eq!(expected, sensor(number));
        // A unit of null is left out.
        let text = json!({ "state": "ON", "value": "on", "unit": null });
        let expected = SensorUpdate::new().state(SensorState::On).value("on");
        assert_eq!(expected, sensor(text));
        // The empty value is a text.
        let empty = json!({ "state": "UNAVAILABLE", "value": "--", "unit": "" });
        let expected = SensorUpdate::new()
            .state(SensorState::Unavailable)
            .value("--")
            .unit("");
        assert_eq!(expected, sensor(empty));
        let null = json!({ "state": "UNKNOWN", "value": null });
        let expected = SensorUpdate::new().state(SensorState::Unknown).no_value();
        assert_eq!(expected, sensor(null));
    }

    #[test]
    fn a_switch_maps_its_state() {
        let kind = SwitchKind::ToneControl;
        for (text, state) in [
            ("ON", SwitchState::On),
            ("OFF", SwitchState::Off),
            ("UNAVAILABLE", SwitchState::Unavailable),
            ("UNKNOWN", SwitchState::Unknown),
        ] {
            assert_eq!(
                KindUpdate::Switch(kind, state.into()),
                update(EntityKind::Switch(kind), &map(json!({ "state": text })))
            );
        }
    }

    #[test]
    fn a_number_maps_its_value_and_null_as_no_value() {
        let kind = NumberKind::Bass;
        let number = |attrs: Value| update(EntityKind::Number(kind), &map(attrs));
        let expected = NumberUpdate::new().state(NumberState::On).value(-3.0);
        assert_eq!(
            KindUpdate::Number(kind, expected),
            number(json!({ "state": "ON", "value": -3 }))
        );
        let expected = NumberUpdate::new()
            .state(NumberState::Unavailable)
            .no_value();
        assert_eq!(
            KindUpdate::Number(kind, expected),
            number(json!({ "state": "UNAVAILABLE", "value": null }))
        );
    }

    /// The sensor of the cache tests.
    const SENSOR: EntityKind = EntityKind::Sensor(SensorKind::Mute);

    /// The attributes of the sensor with the known value "55".
    fn known_value() -> Map<String, Value> {
        map(json!({ "state": "ON", "value": "55", "unit": "%" }))
    }

    fn sensor_update(update: SensorUpdate) -> KindUpdate {
        KindUpdate::Sensor(SensorKind::Mute, update)
    }

    #[test]
    fn a_marked_change_without_a_value_keeps_the_value_of_the_cache() {
        let mut cache = AttrCache::default();
        cache.apply(SENSOR, known_value(), false);
        let unknown = json!({ "state": "ON", "value": "--", "unit": null });
        // Only the state is left, and it is the stored one.
        assert_eq!(None, cache.apply(SENSOR, map(unknown.clone()), true));
        assert_eq!(Some(&known_value()), cache.get(SENSOR));
        // The same change without the mark replaces the value.
        let update = cache.apply(SENSOR, map(unknown.clone()), false);
        let expected = SensorUpdate::new().value("--");
        assert_eq!(Some(sensor_update(expected)), update);
        assert_eq!(Some(&map(unknown)), cache.get(SENSOR));
    }

    #[test]
    fn a_marked_change_of_an_entity_without_a_cache_entry_is_stored_as_it_is() {
        let mut cache = AttrCache::default();
        assert_eq!(None, cache.get(SENSOR));
        let unknown = json!({ "state": "ON", "value": "--", "unit": null });
        let update = cache.apply(SENSOR, map(unknown.clone()), true);
        let expected = SensorUpdate::new().state(SensorState::On).value("--");
        assert_eq!(Some(sensor_update(expected)), update);
        assert_eq!(Some(&map(unknown)), cache.get(SENSOR));
    }

    #[test]
    fn a_marked_change_to_unavailable_replaces_the_value() {
        let mut cache = AttrCache::default();
        cache.apply(SENSOR, known_value(), false);
        let unavailable = json!({ "state": "UNAVAILABLE", "value": "--", "unit": null });
        let update = cache.apply(SENSOR, map(unavailable.clone()), true);
        let expected = SensorUpdate::new()
            .state(SensorState::Unavailable)
            .value("--");
        assert_eq!(Some(sensor_update(expected)), update);
        assert_eq!(Some(&map(unavailable)), cache.get(SENSOR));
    }

    #[test]
    fn a_marked_change_to_available_changes_the_state_and_keeps_the_value() {
        let mut cache = AttrCache::default();
        let lost = json!({ "state": "UNAVAILABLE", "value": "55", "unit": "%" });
        cache.apply(SENSOR, map(lost), false);
        let connected = json!({ "state": "ON", "value": "--", "unit": null });
        let update = cache.apply(SENSOR, map(connected), true);
        assert_eq!(Some(sensor_update(SensorState::On.into())), update);
        assert_eq!(Some(&known_value()), cache.get(SENSOR));
    }

    #[test]
    fn a_marked_change_keeps_a_media_text_until_a_change_without_the_mark() {
        let player = EntityKind::MediaPlayer;
        let mut cache = AttrCache::default();
        let known = map(json!({ "state": "ON", "source": "Tuner", "media_title": "Song" }));
        cache.apply(player, known.clone(), false);
        let empty = json!({ "state": "ON", "source": "Tuner", "media_title": "" });
        // The title is kept, and the rest is the stored values.
        assert_eq!(None, cache.apply(player, map(empty.clone()), true));
        assert_eq!(Some(&known), cache.get(player));

        let update = cache.apply(player, map(empty.clone()), false);
        let expected = PlayerChange {
            update: Some(MediaPlayerUpdate::new().title("")),
            ..PlayerChange::default()
        };
        assert_eq!(Some(KindUpdate::MediaPlayer(expected)), update);
        assert_eq!(Some(&map(empty)), cache.get(player));
    }

    #[test]
    fn a_value_equal_to_the_stored_one_is_left_out() {
        let mut cache = AttrCache::default();
        let update = cache.apply(SENSOR, known_value(), false);
        let expected = SensorUpdate::new()
            .state(SensorState::On)
            .value("55")
            .unit("%");
        assert_eq!(Some(sensor_update(expected)), update);
        assert_eq!(None, cache.apply(SENSOR, known_value(), false));
        let changed = map(json!({ "state": "ON", "value": "60", "unit": "%" }));
        let update = cache.apply(SENSOR, changed.clone(), false);
        assert_eq!(Some(sensor_update(SensorUpdate::new().value("60"))), update);
        assert_eq!(Some(&changed), cache.get(SENSOR));
    }

    /// The position change of the media player in `update`.
    fn position_of(update: Option<KindUpdate>) -> Option<Position> {
        match update {
            Some(KindUpdate::MediaPlayer(change)) => change.position,
            other => panic!("not a change of the media player: {other:?}"),
        }
    }

    /// Each position pair goes to the position pre-filter, also one equal to the last one, and
    /// the cache does not store it. A time without a position is left out.
    #[test]
    fn a_position_pair_always_goes_out_and_is_not_stored() {
        let player = EntityKind::MediaPlayer;
        let start: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let pair = |position: u32, time: Option<Timestamp>| {
            map(json!({
                "state": "PLAYING",
                "media_position": position,
                "media_position_updated_at": time.map(position_text),
            }))
        };
        let mut cache = AttrCache::default();
        for (position, at) in [(10, Some(start)), (10, Some(start)), (11, None), (11, None)] {
            let expected = Position {
                seconds: position,
                at,
            };
            let left = cache.apply(player, pair(position, at), false);
            assert_eq!(Some(expected), position_of(left), "{position} {at:?}");
        }
        let stored = cache.get(player).expect("stored");
        assert_eq!(&map(json!({ "state": "PLAYING" })), stored);
        // A time without a position.
        let time_only = map(json!({ "media_position_updated_at": position_text(start) }));
        assert_eq!(None, cache.apply(player, time_only, false));
        assert_eq!(None, cache.get(player).expect("stored").get(POSITION_TIME));
        // `keep_known` takes the position of a title that is not known out: its time goes too.
        let mut cache = AttrCache::default();
        let known = json!({ "source": "Online Music", "media_title": "Song" });
        cache.apply(player, map(known), false);
        let first_send = json!({
            "source": "Online Music",
            "media_title": "",
            "media_position": 0,
            "media_position_updated_at": null,
        });
        assert_eq!(None, cache.apply(player, map(first_send), true));
    }

    /// A pause sends 75 with a time, a send while paused with a new time is filtered, and a wake
    /// forgets the pair. Then the change to `PLAYING` with 75 and the time of the pause gets the
    /// time of now: the Remote did not count on while paused.
    #[test]
    fn a_change_to_playing_with_the_sent_position_gets_a_new_time() {
        let player = EntityKind::MediaPlayer;
        let start: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let later = start + jiff::SignedDuration::from_secs(5);
        let send = |state: &str, time: Timestamp| {
            map(json!({
                "state": state,
                "media_duration": 300,
                "media_position": 75,
                "media_position_updated_at": position_text(time),
            }))
        };
        let mut cache = AttrCache::default();
        let mut filter = PositionFilter::default();
        let change = |update: Option<KindUpdate>| match update {
            Some(KindUpdate::MediaPlayer(change)) => change,
            other => panic!("not a change of the media player: {other:?}"),
        };
        filter.apply(change(cache.apply(player, send("PAUSED", start), false)));
        let paused = filter.apply(change(cache.apply(player, send("PAUSED", later), false)));
        assert_eq!(None, paused);
        filter.forget_pair();
        let playing = change(cache.apply(player, send("PLAYING", later), false));
        let expected = Position {
            seconds: 75,
            at: Some(later),
        };
        assert_eq!((Some(expected), None), (playing.position, playing.duration));
        let left = filter
            .apply(playing)
            .map_or_default(MediaPlayer::attributes);
        assert_eq!(json!(75), left[POSITION]);
        let restamped: Timestamp = left[POSITION_TIME]
            .as_str()
            .and_then(|time| time.parse().ok())
            .expect("a time");
        assert!(restamped > later, "{restamped}");
    }

    #[test]
    fn remove_forgets_the_stored_attributes() {
        let mut cache = AttrCache::default();
        cache.apply(SENSOR, known_value(), false);
        cache.remove(SENSOR);
        assert_eq!(None, cache.get(SENSOR));
        assert!(cache.apply(SENSOR, known_value(), false).is_some());
    }

    /// After a full map of the media player, a map with only a new position of the same start
    /// allocates nothing beyond the map itself. Each second of play sends such a map.
    #[test]
    fn alloc_apply_of_a_position_map() {
        let player = EntityKind::MediaPlayer;
        let start: Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
        let next = start + jiff::SignedDuration::from_secs(1);
        let mut full = player_attrs(&["PWON", "MV45", "SINET"]);
        full.insert(POSITION.into(), json!(10));
        full.insert(POSITION_TIME.into(), json!(position_text(start)));
        let mut moved = full.clone();
        moved.insert(POSITION.into(), json!(11));
        moved.insert(POSITION_TIME.into(), json!(position_text(next)));
        let position_only = map(json!({
            POSITION: 11,
            POSITION_TIME: position_text(next),
        }));
        for second in [moved, position_only] {
            let mut cache = AttrCache::default();
            cache.apply(player, full.clone(), false);
            // The maps are made before the count: only `apply` counts.
            let mut maps: Vec<_> = (0..ALLOC_RUNS).map(|_| second.clone()).collect();
            let mut left = None;
            let (allocs, _) = alloc_count(
                || {},
                || left = cache.apply(player, maps.pop().expect("a map"), false),
            );
            let expected = Position {
                seconds: 11,
                at: Some(next),
            };
            assert_eq!(Some(expected), position_of(left), "{second:?}");
            assert_eq!(0, allocs, "{second:?}");
        }
    }
}
