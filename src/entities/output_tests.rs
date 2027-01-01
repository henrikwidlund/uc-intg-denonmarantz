// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the attributes that the entities show. The expected values are the ones of the Python
//! integration.

use super::tests::definition;
use super::{
    EntityKind, NumberKind, SelectKind, SensorKind, SwitchKind, View, attributes, media_player,
    select, sensor,
};
use crate::config_store::{
    CommApiVersion, DeviceConfig, ReceiverGeneration, read_with_quick_selects,
};
use denon_marantz::proto::appcommand::Field;
use denon_marantz::proto::telnet::Message;
use denon_marantz::{State, Zone};
use serde_json::json;
use serde_json::{Map, Value};

/// The features of the definition `def`.
fn feature_names(def: &Value) -> Vec<String> {
    def["features"]
        .as_array()
        .expect("features")
        .iter()
        .map(|f| f.as_str().expect("a feature").to_owned())
        .collect()
}

fn cfg() -> DeviceConfig {
    DeviceConfig {
        signal_poll_secs: Some(0),
        ..super::tests::base_cfg()
    }
}

/// A receiver in standby.
fn state_off() -> State {
    state(&["PWSTANDBY"])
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

fn view<'a>(state: &'a State, cfg: &'a DeviceConfig) -> View<'a> {
    View {
        state,
        cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode: select::active_sound_mode(state, true).option(),
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    }
}

/// The attributes of the entity `kind` with the names of the API, as the library sends them.
fn attrs(v: &View<'_>, kind: EntityKind) -> Map<String, Value> {
    super::tests::json(&attributes(v, kind))
}

fn sensor(v: &View<'_>, kind: SensorKind) -> Map<String, Value> {
    attrs(v, EntityKind::Sensor(kind))
}

fn select(v: &View<'_>, kind: SelectKind) -> Map<String, Value> {
    attrs(v, EntityKind::Select(kind))
}

/// A receiver that is on, with a volume of -35 dB and a muted output.
const ON: &[&str] = &["PWON", "MV45", "MUON"];

#[test]
fn volume_sensors_show_db_and_the_remote_scale() {
    let (cfg, state) = (cfg(), state(ON));
    let v = view(&state, &cfg);
    let db = sensor(&v, SensorKind::VolumeDb);
    assert_eq!(json!(-35.0), db["value"]);
    assert_eq!(json!("dB"), db["unit"]);
    assert_eq!(json!("ON"), db["state"]);
    assert_eq!(json!(45.0), sensor(&v, SensorKind::VolumeAbsolute)["value"]);
    let player = attrs(&v, EntityKind::MediaPlayer);
    assert_eq!(json!(45), player["volume"]);
    assert_eq!(json!(true), player["muted"]);
    assert_eq!(json!("on"), sensor(&v, SensorKind::Mute)["value"]);
}

/// A volume and a mute that the receiver did not report are left out: the Remote keeps its last
/// value.
#[test]
fn an_unknown_volume_or_mute_is_left_out() {
    let (cfg, state) = (cfg(), state(&["PWON"]));
    let player = attrs(&view(&state, &cfg), EntityKind::MediaPlayer);
    assert_eq!(None, player.get("volume"));
    assert_eq!(None, player.get("muted"));
    assert_eq!(Some(&json!("ON")), player.get("state"));
}

#[test]
fn values_are_empty_while_the_receiver_is_off() {
    let lines = ["PWSTANDBY", "MV45", "MUON", "SIGAME", "SSFUNGAME Console"];
    let (cfg, state) = (cfg(), state(&lines));
    let v = view(&state, &cfg);
    // The mute sensor is binary: it shows `off`. Most sensors show `--`.
    assert_eq!(json!("off"), sensor(&v, SensorKind::Mute)["value"]);
    assert_eq!(json!("--"), sensor(&v, SensorKind::VolumeDb)["value"]);
    assert_eq!(json!("--"), sensor(&v, SensorKind::AudioSignal)["value"]);
    // The sleep timer clears its unit.
    let sleep = sensor(&v, SensorKind::SleepTimer);
    assert_eq!(json!("--"), sleep["value"]);
    assert_eq!(json!(""), sleep["unit"]);
    // The input source keeps its value.
    assert_ne!(json!("--"), sensor(&v, SensorKind::InputSource)["value"]);
    // Selects have one empty option, but the input source keeps its list.
    let eco = select(&v, SelectKind::EcoMode);
    assert_eq!(json!(["--"]), eco["options"]);
    assert_eq!(json!("--"), eco["current_option"]);
    let preset = select(&v, SelectKind::SpeakerPreset);
    assert_eq!(json!(["--"]), preset["options"]);
    let source = select(&v, SelectKind::InputSource);
    let options = source["options"].as_array().expect("list");
    assert!(options.contains(&json!("Console")), "{options:?}");
    assert!(!options.contains(&json!("--")), "{options:?}");
    assert_eq!(json!("--"), source["current_option"]);
    let player = attrs(&v, EntityKind::MediaPlayer);
    assert_eq!(json!("OFF"), player["state"]);
    assert_eq!(json!(""), player["source"]);
    assert_eq!(json!("OFF"), attrs(&v, EntityKind::Remote)["state"]);
}

#[test]
fn entities_are_unavailable_without_a_connection() {
    let (cfg, state) = (cfg(), state(ON));
    let mut v = view(&state, &cfg);
    v.connected = false;
    assert_eq!(json!("UNAVAILABLE"), sensor(&v, SensorKind::Mute)["state"]);
    assert_eq!(
        json!("UNAVAILABLE"),
        select(&v, SelectKind::Dimmer)["state"]
    );
    assert_eq!(
        json!("UNAVAILABLE"),
        attrs(&v, EntityKind::MediaPlayer)["state"]
    );
    assert_eq!(json!("UNAVAILABLE"), attrs(&v, EntityKind::Remote)["state"]);
}

#[test]
fn the_remote_is_unknown_while_the_power_is_not_known() {
    let (cfg, state) = (cfg(), state(&["MV45"]));
    let mut v = view(&state, &cfg);
    assert_eq!(json!("UNKNOWN"), attrs(&v, EntityKind::Remote)["state"]);
    assert_eq!(
        json!("UNKNOWN"),
        attrs(&v, EntityKind::MediaPlayer)["state"]
    );
    v.connected = false;
    assert_eq!(json!("UNAVAILABLE"), attrs(&v, EntityKind::Remote)["state"]);
    let on = self::state(ON);
    assert_eq!(
        json!("ON"),
        attrs(&view(&on, &cfg), EntityKind::Remote)["state"]
    );
}

#[test]
fn select_options_have_the_order_of_the_python_integration() {
    let (cfg, state) = (cfg(), state(&["PWON", "ECOAUTO", "DIM DAR", "SPPR 2"]));
    let v = view(&state, &cfg);
    let eco = select(&v, SelectKind::EcoMode);
    assert_eq!(json!(["On", "Auto", "Off"]), eco["options"]);
    assert_eq!(json!("Auto"), eco["current_option"]);
    let dimmer = select(&v, SelectKind::Dimmer);
    assert_eq!(json!(["Off", "Dark", "Dim", "Bright"]), dimmer["options"]);
    assert_eq!(json!("Dark"), dimmer["current_option"]);
    let dirac = select(&v, SelectKind::DiracFilter);
    assert_eq!(
        json!(["Slot 1", "Slot 2", "Slot 3", "Off"]),
        dirac["options"]
    );
    // The speaker preset has numbers as text.
    let preset = select(&v, SelectKind::SpeakerPreset);
    assert_eq!(json!(["1", "2"]), preset["options"]);
    assert_eq!(json!("2"), preset["current_option"]);
}

#[test]
fn an_unknown_select_value_is_empty() {
    let (cfg, state) = (cfg(), state(&["PWON"]));
    let v = view(&state, &cfg);
    let eco = select(&v, SelectKind::EcoMode);
    assert_eq!(json!("--"), eco["current_option"]);
    assert_eq!(json!(["On", "Auto", "Off"]), eco["options"]);
}

#[test]
fn sleep_timer_shows_minutes_with_a_unit() {
    let cfg = cfg();
    let on = state(&["PWON", "SLP010"]);
    let sleep = sensor(&view(&on, &cfg), SensorKind::SleepTimer);
    assert_eq!(json!(10.0), sleep["value"]);
    assert_eq!(json!("min"), sleep["unit"]);
    let off = state(&["PWON", "SLPOFF"]);
    let sleep = sensor(&view(&off, &cfg), SensorKind::SleepTimer);
    assert_eq!(json!("Off"), sleep["value"]);
    assert_eq!(json!(""), sleep["unit"]);
}

#[test]
fn all_zone_stereo_follows_the_receiver() {
    let cfg = cfg();
    let on = state(&["PWON", "MNZST ON"]);
    assert_eq!(
        json!("ON"),
        sensor(&view(&on, &cfg), SensorKind::AllZoneStereo)["value"]
    );
    let off = state(&["PWON", "MNZST OFF"]);
    assert_eq!(
        json!("OFF"),
        sensor(&view(&off, &cfg), SensorKind::AllZoneStereo)["value"]
    );
}

#[test]
fn bluetooth_level_is_shown_in_db() {
    let cfg = cfg();
    let level = |lines: &[&str]| sensor(&view(&state(lines), &cfg), SensorKind::BluetoothLevel);
    let zero = level(&["PWON", "BTLEV 80"]);
    assert_eq!(json!(0.0), zero["value"]);
    assert_eq!(json!("dB"), zero["unit"]);
    assert_eq!(json!(-50.0), level(&["PWON", "BTLEV 30"])["value"]);
    assert_eq!(json!(10.0), level(&["PWON", "BTLEV 90"])["value"]);
    assert_eq!(json!(sensor::EMPTY), level(&["PWON"])["value"]);
}

#[test]
fn sound_mode_category_is_shown_with_its_name() {
    let cfg = cfg();
    let category =
        |lines: &[&str]| sensor(&view(&state(lines), &cfg), SensorKind::SoundModeCategory);
    assert_eq!(json!("Music"), category(&["PWON", "SSSMG MUS"])["value"]);
    assert_eq!(
        json!("Game"),
        category(&["PWON", "SSSMG MUS", "SSSMG GAM"])["value"]
    );
    assert_eq!(json!(sensor::EMPTY), category(&["PWON"])["value"]);
}

#[test]
fn media_is_cleared_when_the_source_changes() {
    let cfg = cfg();
    let playing = state(&["PWON", "SINET", "NSE0Now Playing", "NSE1A Title"]);
    let player = attrs(&view(&playing, &cfg), EntityKind::MediaPlayer);
    assert_eq!(json!("A Title"), player["media_title"]);
    assert_eq!(json!("PLAYING"), player["state"]);
    let changed = state(&["PWON", "SINET", "NSE0Now Playing", "NSE1A Title", "SICD"]);
    let player = attrs(&view(&changed, &cfg), EntityKind::MediaPlayer);
    // The old title is gone. A source that plays no media shows its name, as in the Python
    // integration.
    assert_eq!(json!("CD"), player["media_title"]);
    assert_eq!(json!("ON"), player["state"]);
}

#[test]
fn the_tuner_shows_the_frequency_and_the_band() {
    let cfg = cfg();
    let fm = state(&["PWON", "SITUNER", "TFAN008750"]);
    let player = attrs(&view(&fm, &cfg), EntityKind::MediaPlayer);
    assert_eq!(json!("87.50 MHz"), player["media_title"]);
    assert_eq!(json!("FM"), player["media_artist"]);
    // The station of HD radio is the album, when there is no album.
    assert_eq!(json!(""), player["media_album"]);

    let am = state(&["PWON", "SITUNER", "TFAN105000"]);
    let player = attrs(&view(&am, &cfg), EntityKind::MediaPlayer);
    assert_eq!(json!("1050 kHz"), player["media_title"]);

    let odd = state(&["PWON", "SITUNER", "TFAN105050"]);
    let player = attrs(&view(&odd, &cfg), EntityKind::MediaPlayer);
    assert_eq!(json!("1050.50 kHz"), player["media_title"]);

    // 000000 means the tuner is not tuned: the frequency is cleared, and the title is the
    // source.
    let not_tuned = state(&["PWON", "SITUNER", "TFAN008750", "TFAN000000"]);
    let player = attrs(&view(&not_tuned, &cfg), EntityKind::MediaPlayer);
    assert_eq!(json!("TUNER"), player["media_title"]);
    assert_eq!(player["source"], player["media_title"]);
}

#[test]
fn network_audio_and_hd_radio_without_a_title_do_not_show_the_tuner() {
    let cfg = cfg();
    let usb = state(&["PWON", "TFAN008750", "SIUSB"]);
    let player = attrs(&view(&usb, &cfg), EntityKind::MediaPlayer);
    assert_ne!(json!(""), player["media_title"]);
    assert_eq!(player["source"], player["media_title"]);
    assert_eq!(json!(""), player["media_artist"]);
    // HD radio has its own frequency and band: it does not show the values of the tuner.
    let hd = state(&["PWON", "TFAN008750", "SIHDRADIO"]);
    let player = attrs(&view(&hd, &cfg), EntityKind::MediaPlayer);
    assert_ne!(json!(""), player["media_title"]);
    assert_eq!(player["source"], player["media_title"]);
    assert_eq!(json!(""), player["media_artist"]);
}

#[test]
fn a_renamed_tuner_shows_the_frequency() {
    let cfg = cfg();
    let mut state = state(&["PWON", "TFAN008750"]);
    state.apply_renamed_source("TUNER", Some("Radio"));
    state.apply_field(Zone::Main, Field::InputFunc, Some("Radio"));
    let player = attrs(&view(&state, &cfg), EntityKind::MediaPlayer);
    assert_eq!(json!("87.50 MHz"), player["media_title"]);
}

#[test]
fn a_telnet_source_is_not_found_by_the_name_of_another_source() {
    let cfg = cfg();
    let mut state = state(&["PWON", "TFAN008750"]);
    state.apply_renamed_source("TUNER", Some("CD"));
    state.apply_message(&Message::parse("SICD").unwrap());
    let player = attrs(&view(&state, &cfg), EntityKind::MediaPlayer);
    assert_eq!(json!("CD"), player["media_title"]);
}

#[test]
fn a_paused_player_shows_paused() {
    let cfg = cfg();
    let state = state(&["PWON", "SINET", "NSE0Now Playing", "NSE1A Title"]);
    let mut v = view(&state, &cfg);
    assert_eq!(
        json!("PLAYING"),
        attrs(&v, EntityKind::MediaPlayer)["state"]
    );
    v.paused = true;
    assert_eq!(json!("PAUSED"), attrs(&v, EntityKind::MediaPlayer)["state"]);
    // The remote and the sensors show it as on.
    assert_eq!(json!("ON"), attrs(&v, EntityKind::Remote)["state"]);
    // A receiver that is off is off.
    let off = state_off();
    let mut v = view(&off, &cfg);
    v.paused = true;
    assert_eq!(json!("OFF"), attrs(&v, EntityKind::MediaPlayer)["state"]);
}

/// A source that plays media shows its name as the title while it has no title. Off, the title
/// is empty.
#[test]
fn network_audio_without_text_shows_the_source_name() {
    let cfg = cfg();
    let shown = |lines: &[&str]| attrs(&view(&state(lines), &cfg), EntityKind::MediaPlayer);
    let player = shown(&["PWON", "SINET"]);
    assert_eq!(json!("NET"), player["media_title"]);
    assert_eq!(player["source"], player["media_title"]);
    let song = shown(&["PWON", "SINET", "NSE0Now Playing", "NSE1A Title"]);
    assert_eq!(json!("A Title"), song["media_title"]);
    let off = shown(&["PWSTANDBY", "SINET"]);
    assert_eq!(json!(""), off["media_title"]);
}

/// The state of the fake HEOS player.
pub(super) async fn heos_player(
    item: crate::test_support::HeosItem,
) -> denon_marantz::heos::PlayerState {
    use crate::test_support::FakeHeos;
    let fake = FakeHeos::start("127.0.0.1", item).await;
    let heos = denon_marantz::heos::Heos::connect_with("127.0.0.1", fake.config())
        .await
        .expect("connect");
    heos.players().into_iter().next().expect("state")
}

#[tokio::test]
async fn heos_shows_a_station_as_radio_with_the_station_as_album() {
    let cfg = DeviceConfig {
        comm_api_version: CommApiVersion::parse("0301"),
        ..cfg()
    };
    let player = heos_player(crate::test_support::HeosItem::station()).await;
    let state = state(&["PWON", "SINET"]);
    let time: jiff::Timestamp = "2026-12-10T13:46:50.25Z".parse().expect("time");
    let position = media_player::ShownPosition {
        position: 65,
        duration: 0,
        updated_at: Some(time),
    };
    let shown = |state: &State| {
        let v = View {
            heos: Some(&player),
            position: Some(position),
            ..view(state, &cfg)
        };
        attrs(&v, EntityKind::MediaPlayer)
    };
    let player_attrs = shown(&state);
    assert_eq!(json!("A Stream"), player_attrs["media_title"]);
    assert_eq!(json!("A Station"), player_attrs["media_album"]);
    assert_eq!(json!("radio"), player_attrs["media_type"]);
    assert_eq!(json!("PLAYING"), player_attrs["state"]);
    assert_eq!(json!(65), player_attrs["media_position"]);
    assert_eq!(json!(0), player_attrs["media_duration"]);
    assert_eq!(
        json!("2026-12-10T13:46:50.250Z"),
        player_attrs["media_position_updated_at"]
    );
    assert_eq!(json!("OFF"), player_attrs["repeat"]);
    assert_eq!(json!(false), player_attrs["shuffle"]);

    // The item of the last send: the position is left out until HEOS reports it.
    let no_position = View {
        heos: Some(&player),
        play_state_pending: false,
        keep_position: true,
        ..view(&state, &cfg)
    };
    let unknown = attrs(&no_position, EntityKind::MediaPlayer);
    assert_eq!(json!("A Stream"), unknown["media_title"]);
    for name in [
        "media_position",
        "media_duration",
        "media_position_updated_at",
    ] {
        assert!(unknown.get(name).is_none(), "{name}");
    }
    // A new item: the position is 0 until HEOS reports it.
    let new_item = View {
        heos: Some(&player),
        ..view(&state, &cfg)
    };
    let new_item = attrs(&new_item, EntityKind::MediaPlayer);
    assert_eq!(json!(0), new_item["media_position"]);
    assert_eq!(json!(0), new_item["media_duration"]);
    // Without a time: the position pre-filter of the link uses the time of now.
    assert_eq!(None, new_item.get("media_position_updated_at"));

    // A renamed network source still shows HEOS.
    let mut renamed = self::state(&["PWON"]);
    renamed.apply_renamed_source("NET", Some("Music"));
    renamed.apply_field(Zone::Main, Field::InputFunc, Some("Music"));
    assert_eq!(json!("A Stream"), shown(&renamed)["media_title"]);

    // Another source: no HEOS, no position.
    let other = shown(&self::state(&["PWON", "SIDVD"]));
    assert_eq!(json!("DVD"), other["media_title"]);
    assert_eq!(json!(0), other["media_position"]);
    assert_eq!(json!("ON"), other["state"]);
}

#[tokio::test]
async fn heos_items_with_the_same_text_are_the_same_item_on_the_remote() {
    use denon_marantz::heos::{MediaType, QueueId};
    use media_player::same_shown_item;
    let player = heos_player(crate::test_support::HeosItem::song()).await;
    let song = player.now_playing.as_deref().expect("item").clone();
    // Another picture and other ids: the Remote shows the same text.
    let mut other_ids = song.clone();
    other_ids.image_url = "http://127.0.0.1/other.jpg".into();
    other_ids.mid = Some("other".into());
    other_ids.qid = Some(QueueId(99));
    other_ids.album_id = Some("other".into());
    assert!(same_shown_item(&song, &other_ids));
    // A type that the Remote also shows as music.
    let mut other_kind = song.clone();
    other_kind.media_type = MediaType::Other;
    assert!(same_shown_item(&song, &other_kind));
    // A blank text is the same as no text, and white space at the ends is ignored.
    let mut no_station = song.clone();
    no_station.station = None;
    let same: [fn(&mut denon_marantz::heos::NowPlaying<'static>); 4] = [
        |item| item.station = Some("".into()),
        |item| item.station = Some("  ".into()),
        |item| item.song = format!("{} ", item.song).into(),
        |item| item.artist = format!(" {}", item.artist).into(),
    ];
    for (index, change) in same.into_iter().enumerate() {
        let mut other = no_station.clone();
        change(&mut other);
        assert!(same_shown_item(&no_station, &other), "{index}");
        assert!(same_shown_item(&other, &no_station), "{index}");
    }
    let changed: [fn(&mut denon_marantz::heos::NowPlaying<'static>); 5] = [
        |item| item.song = "Other".into(),
        |item| item.station = Some("Other".into()),
        |item| item.album = "Other".into(),
        |item| item.artist = "Other".into(),
        |item| item.media_type = MediaType::Station,
    ];
    for (index, change) in changed.into_iter().enumerate() {
        let mut other = song.clone();
        change(&mut other);
        assert!(!same_shown_item(&song, &other), "{index}");
    }
}

#[tokio::test]
async fn heos_that_plays_an_item_without_text_gives_only_a_known_position() {
    let cfg = DeviceConfig {
        comm_api_version: CommApiVersion::parse("0301"),
        ..cfg()
    };
    let state = state(&["PWON", "SINET"]);
    let mut player = heos_player(crate::test_support::HeosItem::song()).await;
    let position = media_player::ShownPosition {
        position: 65,
        duration: 200,
        updated_at: None,
    };
    let mut picture_only = player.now_playing.as_deref().expect("item").clone();
    picture_only.song = "".into();
    picture_only.album = " ".into();
    picture_only.artist = "".into();
    picture_only.station = Some("".into());
    // HEOS reports an item without text and without a picture as no item.
    let items = [None, Some(std::sync::Arc::new(picture_only))];
    for (item, play_state, keep) in [
        (0, denon_marantz::heos::PlayState::Play, false),
        (0, denon_marantz::heos::PlayState::Pause, true),
        (1, denon_marantz::heos::PlayState::Play, false),
        (1, denon_marantz::heos::PlayState::Pause, true),
    ] {
        player.now_playing.clone_from(&items[item]);
        player.play_state = Some(play_state);
        let shown = |position| {
            let v = View {
                heos: Some(&player),
                position,
                keep_position: keep,
                ..view(&state, &cfg)
            };
            attrs(&v, EntityKind::MediaPlayer)
        };
        let unknown = shown(None);
        for name in [
            "media_position",
            "media_duration",
            "media_position_updated_at",
        ] {
            assert!(unknown.get(name).is_none(), "{item} {play_state:?} {name}");
        }
        // Without a song and a station, the title is the source.
        assert_eq!(
            json!("NET"),
            unknown["media_title"],
            "{item} {play_state:?}"
        );
        let known = shown(Some(position));
        assert_eq!(json!(65), known["media_position"], "{item} {play_state:?}");
        assert_eq!(json!(200), known["media_duration"], "{item} {play_state:?}");
    }
    // A stopped player hides its item: the position is 0.
    let mut stopped = heos_player(crate::test_support::HeosItem {
        state: "stop",
        ..crate::test_support::HeosItem::song()
    })
    .await;
    let v = View {
        heos: Some(&stopped),
        ..view(&state, &cfg)
    };
    let shown = attrs(&v, EntityKind::MediaPlayer);
    assert_eq!(json!(0), shown["media_position"]);
    assert_eq!(json!(0), shown["media_duration"]);
    stopped.now_playing = None;
    let v = View {
        heos: Some(&stopped),
        ..view(&state, &cfg)
    };
    assert_eq!(
        json!(0),
        attrs(&v, EntityKind::MediaPlayer)["media_position"]
    );
}

#[test]
fn the_media_player_has_the_python_features() {
    let mut c = DeviceConfig {
        comm_api_version: CommApiVersion::parse("0300"),
        ..cfg()
    };
    let features = |c: &DeviceConfig| feature_names(&definition(c, EntityKind::MediaPlayer));
    let has = |f: &[String], name: &str| f.iter().any(|x| x == name);
    let denon = features(&c);
    assert!(has(&denon, "select_sound_mode") && has(&denon, "stop"));
    assert_eq!(23, denon.len());
    c.support_sound_mode = false;
    c.is_denon = false;
    let marantz = features(&c);
    assert!(!has(&marantz, "select_sound_mode") && has(&marantz, "stop"));
    assert_eq!(22, marantz.len());
    // HEOS gives the position and the length at the start.
    c.comm_api_version = CommApiVersion::parse("0301");
    let heos = features(&c);
    assert!(has(&heos, "stop") && has(&heos, "media_position") && has(&heos, "media_duration"));
    assert!(!has(&heos, "repeat") && !has(&heos, "shuffle"));
    assert_eq!(24, heos.len());
    // Repeat and shuffle come on request.
    let listed = feature_names(&media_player::entity(&c, false, true).definition());
    assert!(has(&listed, "repeat") && has(&listed, "shuffle"));
    assert_eq!(26, listed.len());
    // Not known yet: the position is there, so that the Remote has it once HEOS answers.
    c.comm_api_version = None;
    let unknown = features(&c);
    assert!(has(&unknown, "stop") && has(&unknown, "media_position"));
    assert!(has(&unknown, "media_duration"));
    c.receiver_type = Some(ReceiverGeneration::Avr);
    assert_eq!(marantz, features(&c));
}

/// The media player lists `repeat` and `shuffle` only when the caller asks for them. They come
/// right after `media_duration`, and the rest of the definition is the same.
#[test]
fn the_definition_lists_repeat_and_shuffle_only_on_request() {
    let heos = DeviceConfig {
        comm_api_version: CommApiVersion::parse("0301"),
        ..cfg()
    };
    let mut without = media_player::entity(&heos, false, false).definition();
    let mut with = media_player::entity(&heos, false, true).definition();
    let start = feature_names(&without);
    let has = |f: &[String], name: &str| f.iter().any(|x| x == name);
    assert!(
        matches!(&start[..], [.., position, duration]
            if position == "media_position" && duration == "media_duration"),
        "{start:?}"
    );
    assert!(!has(&start, "repeat") && !has(&start, "shuffle"));
    let mut expected = start;
    expected.extend(["repeat".to_owned(), "shuffle".to_owned()]);
    assert_eq!(expected, feature_names(&with));
    // Only the features differ.
    without["features"].take();
    with["features"].take();
    assert_eq!(without, with);

    // Press-and-hold stays the last feature.
    expected.push("press_and_hold".to_owned());
    let held = media_player::entity(&heos, true, true).definition();
    assert_eq!(expected, feature_names(&held));

    // A receiver without HEOS has none of the four.
    let no_heos = DeviceConfig {
        comm_api_version: CommApiVersion::parse("0300"),
        ..cfg()
    };
    let features = feature_names(&definition(&no_heos, EntityKind::MediaPlayer));
    for name in ["media_position", "media_duration", "repeat", "shuffle"] {
        assert!(!has(&features, name), "{name}");
    }
}

/// A receiver with HEOS whose main zone is on and plays network audio.
const NET: &[&str] = &["PWON", "SINET"];

/// States of a receiver whose main zone does not play network audio, with what each one is.
/// HEOS is not in use in any of them.
fn states_without_network_audio() -> [(&'static str, State); 3] {
    use denon_marantz::proto::PlayingKind;
    let no_kind = state(&["PWON", "SIBD"]);
    assert_eq!(None, no_kind.main_playing_kind());
    assert!(no_kind.zone(Zone::Main).source.is_some());
    let tuner = state(&["PWON", "SITUNER"]);
    assert_eq!(Some(PlayingKind::Tuner), tuner.main_playing_kind());
    // Network audio is still the source of a main zone that is off.
    let off = state(&["PWSTANDBY", "SINET"]);
    assert_eq!(Some(PlayingKind::NetAudio), off.main_playing_kind());
    [
        ("a source without a playing kind", no_kind),
        ("the tuner", tuner),
        ("the main zone off", off),
    ]
}

/// The fake HEOS player in the play state `state` (`play`, `pause` or `stop`), with a song.
async fn heos_player_in(state: &'static str) -> denon_marantz::heos::PlayerState {
    heos_player(crate::test_support::HeosItem {
        state,
        ..crate::test_support::HeosItem::song()
    })
    .await
}

/// The `repeat` and `shuffle` features are listed while HEOS plays or is paused in the main
/// zone. A stopped player, another source, a main zone that is off and a receiver without HEOS
/// are known states without them.
#[tokio::test]
async fn repeat_and_shuffle_follow_heos_in_use() {
    use media_player::lists_repeat_shuffle;
    let net = state(NET);
    let playing = heos_player_in("play").await;
    let paused = heos_player_in("pause").await;
    // A stopped player keeps its last item.
    let stopped = heos_player_in("stop").await;
    assert!(stopped.now_playing.is_some());
    assert_eq!(Some(true), lists_repeat_shuffle(&net, true, Some(&playing)));
    assert_eq!(Some(true), lists_repeat_shuffle(&net, true, Some(&paused)));
    assert_eq!(
        Some(false),
        lists_repeat_shuffle(&net, true, Some(&stopped))
    );
    // Not network audio: the player does not count, also while it plays or is not known.
    for (name, state) in states_without_network_audio() {
        for player in [Some(&playing), None] {
            assert_eq!(
                Some(false),
                lists_repeat_shuffle(&state, true, player),
                "{name}, player {}",
                player.is_some()
            );
        }
    }
    // A receiver without HEOS: the driver has no player for it.
    assert_eq!(Some(false), lists_repeat_shuffle(&net, false, None));
}

/// While the power, the source or the HEOS player is not known, the rule gives no answer, so
/// the features stay as they are.
#[tokio::test]
async fn an_unknown_heos_state_keeps_repeat_and_shuffle() {
    use media_player::lists_repeat_shuffle;
    let playing = heos_player_in("play").await;
    let no_power = state(&["SINET"]);
    assert_eq!(None, no_power.zone(Zone::Main).power);
    assert_eq!(None, lists_repeat_shuffle(&no_power, true, Some(&playing)));
    let no_source = state(&["PWON"]);
    assert!(no_source.zone(Zone::Main).source.is_none());
    assert_eq!(None, lists_repeat_shuffle(&no_source, true, Some(&playing)));
    // Network audio without a player state: the HEOS link is not ready.
    let net = state(NET);
    assert_eq!(None, lists_repeat_shuffle(&net, true, None));
    // A player without a play mode has not given all its values yet. Each part alone is no
    // play mode.
    let missing: [fn(&mut denon_marantz::heos::PlayerState); 3] = [
        |player| player.repeat = None,
        |player| player.shuffle = None,
        |player| (player.repeat, player.shuffle) = (None, None),
    ];
    for (index, clear) in missing.into_iter().enumerate() {
        let mut player = playing.clone();
        clear(&mut player);
        assert_eq!(None, player.play_mode(), "{index}");
        assert_eq!(
            None,
            lists_repeat_shuffle(&net, true, Some(&player)),
            "{index}"
        );
    }
}

/// Each known answer of the rule for a receiver with HEOS and a player state is the answer of
/// `denon_marantz::heos_in_use`, the test of the HEOS commands.
#[tokio::test]
async fn the_rule_agrees_with_heos_in_use() {
    use media_player::lists_repeat_shuffle;
    let mut states = vec![("network audio", state(NET))];
    states.extend(states_without_network_audio());
    let mut known = 0;
    for play_state in ["play", "pause", "stop"] {
        let player = heos_player_in(play_state).await;
        for (name, state) in &states {
            let Some(listed) = lists_repeat_shuffle(state, true, Some(&player)) else {
                continue;
            };
            known += 1;
            assert_eq!(
                denon_marantz::heos_in_use(state, &player),
                listed,
                "{name}, {play_state}"
            );
        }
    }
    // Each case has a known answer.
    assert_eq!(12, known);
}

/// The entities of `cfg` whose definition differs from the one in `golden`, and the entity ids
/// that only one of them has. `golden` has the definitions the Remote gets, by entity id.
fn golden_differences(cfg: &DeviceConfig, golden: &str) -> Vec<String> {
    let mut golden: Map<String, Value> = serde_json::from_str(golden).expect("golden JSON");
    let mut differ = Vec::new();
    for kind in EntityKind::all(cfg) {
        let def = definition(cfg, kind);
        let id = def["entity_id"].as_str().expect("an entity id");
        match golden.remove(id) {
            Some(expected) if expected == def => {}
            Some(expected) => {
                differ.push(format!("{id}:\n  expected {expected}\n  got      {def}"));
            }
            None => differ.push(format!("{id}: not in the golden definitions")),
        }
    }
    differ.extend(golden.keys().map(|id| format!("{id}: missing")));
    differ
}

/// Each entity has the definition the Remote gets: the ids, names, device classes, features
/// and options, the order of the simple commands, and the buttons and pages of the remote. The
/// library adds the feature `value` of each number entity. Together, the three configurations
/// have each entity kind. With `UPDATE_GOLDEN=1`, the test writes the definitions to the golden
/// files and then fails, so that an update run is never green.
#[test]
fn definitions_match_the_golden_definitions() {
    use crate::config_store::read_with_version;
    use crate::entities::tests::{all_answered, cfg as entity_cfg};
    let marantz = all_answered(DeviceConfig {
        is_denon: false,
        ..entity_cfg(true, false)
    });
    let cases = [
        (
            "telnet_denon",
            all_answered(crate::entities::tests::four_subwoofers(entity_cfg(
                true, true,
            ))),
            include_str!("golden/telnet_denon.json"),
        ),
        (
            "http_heos",
            read_with_version(entity_cfg(false, false), "0301"),
            include_str!("golden/http_heos.json"),
        ),
        (
            "telnet_marantz",
            marantz,
            include_str!("golden/telnet_marantz.json"),
        ),
    ];
    let covered: std::collections::HashSet<EntityKind> = cases
        .iter()
        .flat_map(|(_, cfg, _)| EntityKind::all(cfg).collect::<Vec<_>>())
        .collect();
    for kind in EntityKind::every() {
        assert!(covered.contains(&kind), "no configuration has {kind:?}");
    }
    if std::env::var_os("UPDATE_GOLDEN").is_some_and(|v| v == "1") {
        for (name, cfg, _) in &cases {
            let defs: Map<String, Value> = EntityKind::all(cfg)
                .map(|kind| {
                    let def = definition(cfg, kind);
                    let id = def["entity_id"].as_str().expect("an entity id").to_owned();
                    (id, def)
                })
                .collect();
            let mut text = serde_json::to_string_pretty(&defs).expect("JSON");
            text.push('\n');
            let path = format!(
                "{}/src/entities/golden/{name}.json",
                env!("CARGO_MANIFEST_DIR")
            );
            std::fs::write(&path, text).unwrap_or_else(|e| panic!("{path}: {e}"));
        }
        panic!("golden files written: run again without UPDATE_GOLDEN");
    }
    let differ: Vec<String> = cases
        .iter()
        .flat_map(|(name, cfg, golden)| {
            golden_differences(cfg, golden)
                .into_iter()
                .map(move |d| format!("{name} {d}"))
        })
        .collect();
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}

#[test]
fn sensor_definitions_have_the_python_options() {
    let c = cfg();
    let options = |kind| definition(&c, EntityKind::Sensor(kind))["options"].take();
    assert_eq!(json!("dB"), options(SensorKind::VolumeDb)["custom_unit"]);
    assert_eq!(
        Some(1.0),
        options(SensorKind::VolumeDb)["decimals"].as_f64()
    );
    assert_eq!(json!("ms"), options(SensorKind::AudioDelay)["custom_unit"]);
    assert_eq!(
        json!("kHz"),
        options(SensorKind::AudioSamplingRate)["custom_unit"]
    );
    let class = |kind| definition(&c, EntityKind::Sensor(kind))["device_class"].take();
    assert_eq!(json!("binary"), class(SensorKind::Mute));
    assert_eq!(json!("custom"), class(SensorKind::Dimmer));
}

#[test]
fn entity_names_are_the_ones_of_the_python_integration() {
    let c = cfg();
    let name = |kind| definition(&c, kind)["name"]["en"].take();
    assert_eq!("AVR", name(EntityKind::MediaPlayer));
    assert_eq!("AVR Remote", name(EntityKind::Remote));
    assert_eq!(
        "AVR Volume dB",
        name(EntityKind::Sensor(SensorKind::VolumeDb))
    );
    assert_eq!(
        "AVR Video Out Format",
        name(EntityKind::Sensor(SensorKind::VideoHdmiSignalOut))
    );
    assert_eq!(
        "AVR Reference Level",
        name(EntityKind::Select(SelectKind::ReferenceLevelOffset))
    );
}

#[test]
fn the_sources_use_the_names_of_the_receiver() {
    let cfg = cfg();
    let state = state(&[
        "PWON",
        "SIGAME",
        "SSFUNGAME Console",
        "SSFUNSAT/CBL Apple TV",
    ]);
    let v = view(&state, &cfg);
    let input = select(&v, SelectKind::InputSource);
    let options = input["options"].as_array().expect("options");
    assert!(options.contains(&json!("Console")), "{options:?}");
    assert!(options.contains(&json!("Apple TV")), "{options:?}");
    assert_eq!(json!("Console"), input["current_option"]);
    assert_eq!(
        json!("Console"),
        sensor(&v, SensorKind::InputSource)["value"]
    );
}

#[test]
fn sources_with_the_same_name_get_their_telnet_name() {
    let cfg = cfg();
    let state = state(&[
        "PWON",
        "SISAT/CBL",
        "SSFUNGAME TV",
        "SSFUNSAT/CBL TV",
        "SSFUNMPLAY Apple TV",
    ]);
    let v = view(&state, &cfg);
    let input = select(&v, SelectKind::InputSource);
    let options = input["options"].as_array().expect("options");
    assert!(options.contains(&json!("TV (GAME)")), "{options:?}");
    assert!(options.contains(&json!("TV (SAT/CBL)")), "{options:?}");
    assert!(options.contains(&json!("Apple TV")), "{options:?}");
    assert_eq!(json!("TV (SAT/CBL)"), input["current_option"]);
    assert_eq!(
        json!("TV (SAT/CBL)"),
        sensor(&v, SensorKind::InputSource)["value"]
    );
}

/// A source name that is equal to the name of another source with its telnet name: all options
/// differ, and each option selects its source.
#[test]
fn a_source_name_equal_to_another_name_with_its_telnet_name_stays_selectable() {
    use denon_marantz::Source;
    let cfg = cfg();
    let state = state(&[
        "PWON",
        "SIMPLAY",
        "SSFUNGAME TV (SAT/CBL)",
        "SSFUNSAT/CBL TV",
        "SSFUNMPLAY TV",
    ]);
    let v = view(&state, &cfg);
    let expected = [
        (Source::Game, "TV (SAT/CBL) (GAME)"),
        (Source::SatCbl, "TV (SAT/CBL) (SAT/CBL)"),
        (Source::MediaPlayer, "TV (MPLAY)"),
    ];
    let options: Vec<String> = select::source_options(&v)
        .map(|(_, label)| label.into_owned())
        .collect();
    for (source, label) in &expected {
        assert_eq!(
            1,
            options.iter().filter(|o| o == label).count(),
            "{label}: {options:?}"
        );
        assert_eq!(Ok(source), select::find_source(&v, label), "{label}");
        assert_eq!(*label, select::source_label(&v, source));
    }
    let mut unique = options.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(options.len(), unique.len(), "{options:?}");
    let input = select(&v, SelectKind::InputSource);
    assert_eq!(json!(options), input["options"]);
    assert_eq!(json!("TV (MPLAY)"), input["current_option"]);
    assert_eq!(
        json!("TV (MPLAY)"),
        sensor(&v, SensorKind::InputSource)["value"]
    );
}

#[test]
fn a_hidden_current_source_with_a_shown_name_gets_its_telnet_name() {
    let cfg = cfg();
    let state = state(&[
        "PWON",
        "SISAT/CBL",
        "SSFUNGAME TV",
        "SSFUNSAT/CBL TV",
        "SSSODGAME USE",
        "SSSODSAT/CBL DEL",
    ]);
    let v = view(&state, &cfg);
    let input = select(&v, SelectKind::InputSource);
    let options = input["options"].as_array().expect("options");
    assert!(options.contains(&json!("TV")), "{options:?}");
    assert!(!options.contains(&json!("TV (SAT/CBL)")), "{options:?}");
    assert_eq!(json!("TV (SAT/CBL)"), input["current_option"]);
}

#[test]
fn a_source_without_a_name_shows_its_display_name() {
    let cfg = cfg();
    // Listed, but the receiver gave no name.
    let listed = state(&["PWON", "SSFUNGAME Console", "SSSODIRADIO USE", "SIIRADIO"]);
    let v = view(&listed, &cfg);
    let input = select(&v, SelectKind::InputSource);
    let options = input["options"].as_array().expect("options");
    assert!(options.contains(&json!("Internet Radio")), "{options:?}");
    assert_eq!(json!("Internet Radio"), input["current_option"]);
    assert_eq!(
        json!("Internet Radio"),
        sensor(&v, SensorKind::InputSource)["value"]
    );
    // Not listed.
    let unlisted = state(&["PWON", "SSFUNGAME Console", "SIIRADIO"]);
    let v = view(&unlisted, &cfg);
    assert_eq!(
        json!("Internet Radio"),
        select(&v, SelectKind::InputSource)["current_option"]
    );
    assert_eq!(
        json!("Internet Radio"),
        sensor(&v, SensorKind::InputSource)["value"]
    );
}

#[test]
fn both_telnet_names_of_internet_radio_show_its_name() {
    let cfg = cfg();
    let state = state(&["PWON", "SSFUNIRADIO My Radio", "SIIRP"]);
    let v = view(&state, &cfg);
    let input = select(&v, SelectKind::InputSource);
    let options = input["options"].as_array().expect("options");
    assert!(options.contains(&json!("My Radio")), "{options:?}");
    assert_eq!(json!("My Radio"), input["current_option"]);
    assert_eq!(
        json!("My Radio"),
        sensor(&v, SensorKind::InputSource)["value"]
    );
}

#[test]
fn an_unknown_source_with_a_shared_name_gets_its_text() {
    let cfg = cfg();
    let state = state(&["PWON", "SIKITCHEN", "SSFUNGAME TV", "SSFUNKITCHEN TV"]);
    let v = view(&state, &cfg);
    let input = select(&v, SelectKind::InputSource);
    let options = input["options"].as_array().expect("options");
    assert!(options.contains(&json!("TV (GAME)")), "{options:?}");
    assert!(options.contains(&json!("TV (KITCHEN)")), "{options:?}");
    assert_eq!(json!("TV (KITCHEN)"), input["current_option"]);
    assert_eq!(
        json!("TV (KITCHEN)"),
        sensor(&v, SensorKind::InputSource)["value"]
    );
}

#[test]
fn the_sampling_rate_is_empty_while_it_is_unknown() {
    let cfg = cfg();
    let rate = |lines: &[&str]| {
        let state = state(lines);
        sensor(&view(&state, &cfg), SensorKind::AudioSamplingRate)["value"].clone()
    };
    assert_eq!(json!("--"), rate(&["PWON"]));
    assert_eq!(json!("44.1"), rate(&["PWON", "SSINFAISFSV 441"]));
    assert_eq!(json!("48"), rate(&["PWON", "SSINFAISFSV 48K"]));
    for unknown in ["SSINFAISFSV NON", "SSINFAISFSV 4X", "SSINFAISFSV 0"] {
        assert_eq!(
            json!("--"),
            rate(&["PWON", "SSINFAISFSV 441", unknown]),
            "{unknown}"
        );
    }
}

#[test]
fn the_dirac_filter_shows_the_names_of_the_slots() {
    let cfg = cfg();
    let named = state(&[
        "PWON",
        "OPDLSSL1NAME Cinema",
        "OPDLSSL3NAME Music",
        "PSDIRAC 3",
    ]);
    let dirac = select(&view(&named, &cfg), SelectKind::DiracFilter);
    assert_eq!(
        json!(["Cinema", "Slot 2", "Music", "Off"]),
        dirac["options"]
    );
    assert_eq!(json!("Music"), dirac["current_option"]);
    // Only slots with a filter are options. A slot without a filter reports `IMP OFF`.
    let empty = state(&[
        "PWON",
        "OPDLSSL1IMP ON",
        "OPDLSSL1TYP BC",
        "OPDLSSL2NAME Dirac ART",
        "OPDLSSL2TYP ART",
        "OPDLSSL3IMP OFF",
        "OPDLSSL3TYP NSA",
    ]);
    let dirac = select(&view(&empty, &cfg), SelectKind::DiracFilter);
    assert_eq!(json!(["Slot 1", "Dirac ART", "Off"]), dirac["options"]);
    let none = state(&[
        "PWON",
        "OPDLSSL1IMP OFF",
        "OPDLSSL2IMP OFF",
        "OPDLSSL3IMP OFF",
    ]);
    let dirac = select(&view(&none, &cfg), SelectKind::DiracFilter);
    assert_eq!(json!(["Off"]), dirac["options"]);
    // The type of the slot does not hide it.
    let nsa = state(&[
        "PWON",
        "OPDLSSL1TYP NSA",
        "OPDLSSL2TYP NSA",
        "OPDLSSL3TYP NSA",
    ]);
    let dirac = select(&view(&nsa, &cfg), SelectKind::DiracFilter);
    assert_eq!(
        json!(["Slot 1", "Slot 2", "Slot 3", "Off"]),
        dirac["options"]
    );
    // The same name in two slots gets the slot number.
    let same = state(&["PWON", "OPDLSSL1NAME Cinema", "OPDLSSL2NAME Cinema"]);
    let dirac = select(&view(&same, &cfg), SelectKind::DiracFilter);
    assert_eq!(
        json!(["Cinema (Slot 1)", "Cinema (Slot 2)", "Slot 3", "Off"]),
        dirac["options"]
    );
    // A name that is equal to another name with its slot label: all options differ.
    let nested = state(&[
        "PWON",
        "OPDLSSL1NAME A (Slot 2)",
        "OPDLSSL2NAME A",
        "OPDLSSL3NAME A",
        "PSDIRAC 2",
    ]);
    let dirac = select(&view(&nested, &cfg), SelectKind::DiracFilter);
    assert_eq!(
        json!([
            "A (Slot 2) (Slot 1)",
            "A (Slot 2) (Slot 2)",
            "A (Slot 3)",
            "Off"
        ]),
        dirac["options"]
    );
    assert_eq!(json!("A (Slot 2) (Slot 2)"), dirac["current_option"]);
    // Names that differ only in the case of a letter are two options.
    let case = state(&["PWON", "OPDLSSL1NAME cinema", "OPDLSSL2NAME Cinema"]);
    let dirac = select(&view(&case, &cfg), SelectKind::DiracFilter);
    assert_eq!(
        json!(["cinema", "Cinema", "Slot 3", "Off"]),
        dirac["options"]
    );
    // A blank name shows the slot label, a padded name is trimmed.
    let padded = state(&["PWON", "OPDLSSL1NAME    ", "OPDLSSL2NAME Dirac ART      "]);
    let dirac = select(&view(&padded, &cfg), SelectKind::DiracFilter);
    assert_eq!(
        json!(["Slot 1", "Dirac ART", "Slot 3", "Off"]),
        dirac["options"]
    );
}

#[test]
fn the_sound_mode_list_has_the_groups_without_a_receiver_list() {
    let cfg = cfg();
    let state = state(&["PWON"]);
    let options = select(&view(&state, &cfg), SelectKind::SoundMode)["options"].clone();
    let options = options.as_array().expect("options");
    assert!(options.contains(&json!("MOVIE")), "{options:?}");
    assert!(options.contains(&json!("STEREO")), "{options:?}");
    assert!(!options.contains(&json!("MULTI CH IN")), "{options:?}");
    // It has no `MS` code that selects it.
    assert!(!options.contains(&json!("ALL ZONE STEREO")), "{options:?}");
}

/// The audio output sensor shows the name that the library gives for the `MS` text, with and
/// without a sound mode list, and the text of the receiver for a mode without a name or with
/// other known words in the list. The audio information comes first.
#[test]
fn the_audio_output_sensor_shows_the_list_name_of_the_reported_mode() {
    let cfg = cfg();
    let shown = |list: bool, extra: &[&str]| {
        let mut lines = vec!["PWON"];
        if list {
            lines.extend(SOUND_MODE_LIST);
        }
        lines.extend(extra);
        sensor(&view(&state(&lines), &cfg), SensorKind::SoundMode)["value"].clone()
    };
    for (reported, value) in [
        ("MSPURE DIRECT", "Pure Direct"),
        ("MSMULTI CH IN", "Multi Ch In"),
        // The list name has other words.
        ("MSMCH STEREO", "Multi Ch Stereo"),
        // A mode without a name stays as the receiver sends it.
        ("MSDOLBY AUDIO-DSUR", "DOLBY AUDIO-DSUR"),
    ] {
        assert_eq!(json!(value), shown(true, &[reported]), "{reported}");
    }
    assert_eq!(
        json!("Dolby Surround"),
        shown(true, &["MSPURE DIRECT", "SYSMIDolby Surround"])
    );
    for (reported, value) in [
        ("MSSTEREO", "Stereo"),
        ("MSDOLBY AUDIO-DSUR", "DOLBY AUDIO-DSUR"),
    ] {
        assert_eq!(
            json!(value),
            shown(false, &[reported]),
            "{reported}, without a list"
        );
    }
    // The list has the mode under other known words.
    let other_words = state(&[
        "PWON",
        "OPSMLALL MOV001Multi Channel Stereo",
        "OPSMLALL END",
        "MSMCH STEREO",
    ]);
    assert_eq!(
        json!("MCH STEREO"),
        sensor(&view(&other_words, &cfg), SensorKind::SoundMode)["value"]
    );
}

/// The sound mode list of a receiver with a multichannel input.
const SOUND_MODE_LIST: [&str; 6] = [
    "OPSMLALL MOV001Stereo",
    "OPSMLALL MOV002Multi Ch In",
    "OPSMLALL MOV003Multi Ch Stereo",
    "OPSMLALL MOV004Direct",
    "OPSMLALL MOV005Pure Direct",
    "OPSMLALL END",
];

#[test]
fn the_sound_mode_select_marks_the_list_entry_of_the_reported_mode() {
    let cfg = cfg();
    for (reported, shown) in [
        ("MSSTEREO", "Stereo"),
        ("MSMULTI CH IN", "Multi Ch In"),
        ("MSMCH STEREO", "Multi Ch Stereo"),
        ("MSDIRECT", "Direct"),
        ("MSPURE DIRECT", "Pure Direct"),
    ] {
        let mut lines = vec!["PWON"];
        lines.extend(SOUND_MODE_LIST);
        lines.push(reported);
        let state = state(&lines);
        let v = view(&state, &cfg);
        assert_eq!(
            json!(shown),
            select(&v, SelectKind::SoundMode)["current_option"],
            "{reported}"
        );
        assert_eq!(
            json!(shown),
            attrs(&v, EntityKind::MediaPlayer)["sound_mode"]
        );
    }
    // A mode that is not in the list has no option.
    let mut lines = vec!["PWON"];
    lines.extend(SOUND_MODE_LIST);
    lines.push("MSDOLBY ATMOS");
    assert_eq!(
        select::ActiveSoundMode::Unknown,
        select::active_sound_mode(&state(&lines), true)
    );
}

#[test]
fn before_the_receiver_list_can_come_no_sound_mode_is_shown() {
    let cfg = cfg();
    let state = state(&["PWON", "MSSTEREO"]);
    let v = View {
        sound_mode: select::active_sound_mode(&state, false).option(),
        sound_groups: false,
        ..view(&state, &cfg)
    };
    let player = attrs(&v, EntityKind::MediaPlayer);
    assert_eq!(json!([]), player["sound_mode_list"]);
    assert_eq!(json!(""), player["sound_mode"]);
    assert_eq!(json!([]), select(&v, SelectKind::SoundMode)["options"]);
}

#[test]
fn without_a_receiver_list_the_sound_mode_select_marks_the_group() {
    let cfg = cfg();
    for (reported, shown) in [
        ("MSSTEREO", "STEREO"),
        ("MSDOLBY ATMOS", "DOLBY DIGITAL"),
        ("MSNEURAL", "DTS SURROUND"),
        ("MSMULTI IN + VIRTUAL:X", "DTS SURROUND"),
        // Not in the library table: the group comes from the name.
        ("MSNEW VIRTUAL:X", "DTS SURROUND"),
        // As in the Python integration: Multi Ch In is part of the movie group.
        ("MSMULTI CH IN", "MOVIE"),
    ] {
        let state = state(&["PWON", reported]);
        assert_eq!(
            json!(shown),
            select(&view(&state, &cfg), SelectKind::SoundMode)["current_option"],
            "{reported}"
        );
    }
    // A group that is not an option.
    let state = state(&["PWON", "MSALL ZONE STEREO"]);
    assert_eq!(
        Some("ALL ZONE STEREO"),
        state.zone(Zone::Main).sound_mode.as_deref()
    );
    assert_eq!(
        select::ActiveSoundMode::NoOption,
        select::active_sound_mode(&state, true)
    );
    // A mode without a group.
    let no_group = self::state(&["PWON", "MSFOO"]);
    assert_eq!(
        select::ActiveSoundMode::NoOption,
        select::active_sound_mode(&no_group, true)
    );
}

#[test]
fn the_extra_selects_show_the_receiver_values() {
    let cfg = cfg();
    let state = state(&[
        "PWON",
        "PSMULTEQ:AUDYSSEY",
        "BTTX SP",
        "TFAN008750",
        "MSQUICK3",
    ]);
    let v = view(&state, &cfg);
    let multi = select(&v, SelectKind::MultiEq);
    assert_eq!(
        json!(["Off", "Flat", "L/R Bypass", "Reference"]),
        multi["options"]
    );
    assert_eq!(json!("Reference"), multi["current_option"]);
    let band = select(&v, SelectKind::TunerBand);
    assert_eq!(json!(["AM", "FM"]), band["options"]);
    let output = select(&v, SelectKind::BluetoothOutput);
    assert_eq!(json!("Bluetooth + Speakers"), output["current_option"]);
    let quick = select(&v, SelectKind::QuickSelect);
    assert_eq!(5, quick["options"].as_array().map_or(0, Vec::len));
    assert_eq!(json!("Quick Select 3"), quick["current_option"]);
}

#[test]
fn the_switches_show_on_off_and_unknown() {
    let cfg = cfg();
    let known = state(&["PWON", "PSDYNEQ ON", "PSTONE CTRL OFF"]);
    let v = view(&known, &cfg);
    let switch = |kind| attrs(&v, EntityKind::Switch(kind))["state"].clone();
    assert_eq!(json!("ON"), switch(SwitchKind::DynamicEq));
    assert_eq!(json!("OFF"), switch(SwitchKind::ToneControl));
    assert_eq!(json!("UNKNOWN"), switch(SwitchKind::Trigger1));
    let mut gone = view(&known, &cfg);
    gone.connected = false;
    assert_eq!(
        json!("UNAVAILABLE"),
        attrs(&gone, EntityKind::Switch(SwitchKind::DynamicEq))["state"]
    );
}

#[test]
fn the_tone_numbers_show_db() {
    let cfg = cfg();
    let state = state(&["PWON", "PSBAS 52"]);
    let v = view(&state, &cfg);
    let bass = attrs(&v, EntityKind::Number(NumberKind::Bass));
    assert_eq!(json!(2.0), bass["value"]);
    let treble = attrs(&v, EntityKind::Number(NumberKind::Treble));
    assert_eq!(Some(&Value::Null), treble.get("value"));
}

#[test]
fn the_sound_switches_show_the_value_of_the_receiver() {
    use SwitchKind as K;
    let cfg = cfg();
    let cases = [
        (K::Subwoofer, "PSSWR ON", "PSSWR OFF"),
        (K::Subwoofer, "CVSW ON", "CVSW OFF"),
        (K::SubwooferLevelAdjust, "PSSWL ON", "PSSWL OFF"),
        (K::CinemaEq, "PSCINEMA EQ.ON", "PSCINEMA EQ.OFF"),
        (K::LoudnessManagement, "PSLOM ON", "PSLOM OFF"),
        (K::SpeakerVirtualizer, "PSSPV ON", "PSSPV OFF"),
        (K::NeuralX, "PSNEURAL ON", "PSNEURAL OFF"),
        (K::CenterSpread, "PSCES ON", "PSCES OFF"),
        (K::AudysseyLfc, "PSLFC ON", "PSLFC OFF"),
        (K::GraphicEq, "PSGEQ ON", "PSGEQ OFF"),
        (K::HeadphoneEq, "PSHEQ ON", "PSHEQ OFF"),
        (K::DialogLevelAdjust, "PSDIL ON", "PSDIL OFF"),
        (K::FrontHeight, "PSFH:ON", "PSFH:OFF"),
        (K::AutoFlagDetect, "PSAFD ON", "PSAFD OFF"),
        (K::TactileTransducer, "SSTTR ON", "SSTTR OFF"),
        (K::ImaxSubwooferMode, "PSIMAXSWM ON", "PSIMAXSWM OFF"),
    ];
    let shown = |lines: &[&str], kind| {
        attrs(&view(&state(lines), &cfg), EntityKind::Switch(kind))["state"].clone()
    };
    for (kind, on, off) in cases {
        assert_eq!(json!("UNKNOWN"), shown(&["PWON"], kind), "{kind:?}");
        assert_eq!(json!("ON"), shown(&["PWON", on], kind), "{on}");
        assert_eq!(json!("OFF"), shown(&["PWON", off], kind), "{off}");
    }
    // The channel of the tactile transducer is another setting.
    assert_eq!(
        json!("UNKNOWN"),
        shown(&["PWON", "CVTTR ON"], K::TactileTransducer)
    );
    // A level does not change the level adjust.
    for (kind, level) in [
        (K::SubwooferLevelAdjust, "PSSWL 50"),
        (K::DialogLevelAdjust, "PSDIL 50"),
    ] {
        assert_eq!(json!("UNKNOWN"), shown(&["PWON", level], kind), "{level}");
    }
}

#[test]
fn the_sound_numbers_show_the_value_of_the_receiver() {
    use NumberKind as N;
    let cfg = crate::entities::tests::all_answered(cfg());
    let state = state(&[
        "PWON",
        "PSSWL 485",
        "PSSWL2 50",
        "PSDIL 47",
        "PSCLV 515",
        "PSDIC 02",
        "PSLFE 10",
        "PSBSC 16",
        "PSDELAY 080",
    ]);
    let v = view(&state, &cfg);
    let number = |kind| attrs(&v, EntityKind::Number(kind));
    assert_eq!(json!(-1.5), number(N::Subwoofer1Level)["value"]);
    assert_eq!(json!(0.0), number(N::Subwoofer2Level)["value"]);
    assert_eq!(Some(&Value::Null), number(N::Subwoofer3Level).get("value"));
    assert_eq!(json!(-3.0), number(N::DialogLevel)["value"]);
    assert_eq!(json!(1.5), number(N::CenterLevel)["value"]);
    assert_eq!(json!(2.0), number(N::DialogControl)["value"]);
    assert_eq!(json!(-10.0), number(N::LfeLevel)["value"]);
    assert_eq!(json!(16.0), number(N::BassSync)["value"]);
    assert_eq!(json!(80.0), number(N::AudioDelay)["value"]);
    assert_eq!(json!("ON"), number(N::AudioDelay)["state"]);
    let mut gone = view(&state, &cfg);
    gone.connected = false;
    assert_eq!(
        json!("UNAVAILABLE"),
        attrs(&gone, EntityKind::Number(N::LfeLevel))["state"]
    );
}

#[test]
fn the_dirac_sensor_shows_the_active_filter() {
    let cfg = cfg();
    let state = state(&[
        "PWON",
        "OPDLSSL2NAME Dirac ART",
        "OPDLSSL2TYP ART",
        "PSDIRAC 2",
    ]);
    let v = view(&state, &cfg);
    assert_eq!(
        json!("Dirac ART"),
        sensor(&v, SensorKind::DiracFilter)["value"]
    );
}

#[test]
fn volume_and_delay_are_empty_while_they_are_unknown() {
    let cfg = cfg();
    let state = state(&["PWON"]);
    let v = view(&state, &cfg);
    assert_eq!(json!("--"), sensor(&v, SensorKind::VolumeDb)["value"]);
    assert_eq!(json!("--"), sensor(&v, SensorKind::VolumeAbsolute)["value"]);
    assert_eq!(json!("--"), sensor(&v, SensorKind::AudioDelay)["value"]);
}

#[test]
fn the_color_space_sensors_add_bt2020() {
    let cfg = cfg();
    // `9` is 4:2:2 with BT.2020.
    let state = state(&["PWON", "SSINFSIGCOS 99"]);
    let v = view(&state, &cfg);
    assert_eq!(
        json!("4:2:2/BT.2020"),
        sensor(&v, SensorKind::ColorspaceInput)["value"]
    );
    // The receiver reports BT.2020 for each side.
    let state = self::state(&["PWON", "SSINFSIGCOS 22", "SSINFSIGECI 05"]);
    let v = view(&state, &cfg);
    assert_eq!(
        json!("4:4:4"),
        sensor(&v, SensorKind::ColorspaceInput)["value"]
    );
    assert_eq!(
        json!("4:4:4/BT.2020"),
        sensor(&v, SensorKind::ColorspaceOutput)["value"]
    );
}

#[test]
fn an_unknown_input_pixel_depth_shows_the_output_depth() {
    let cfg = cfg();
    // The input depth digit is 0 while a signal comes in.
    let state = state(&["PWON", "SSINFSIGRES I1080p25", "SSINFSIGPIX 03"]);
    let v = view(&state, &cfg);
    let output = sensor(&v, SensorKind::PixelDepthOutput)["value"].clone();
    assert_ne!(json!("--"), output);
    assert_eq!(output, sensor(&v, SensorKind::PixelDepthInput)["value"]);
    // A side without a video signal has no depth.
    let state = self::state(&["PWON", "SSINFSIGRES I---", "SSINFSIGPIX 00"]);
    let v = view(&state, &cfg);
    assert_eq!(
        json!("--"),
        sensor(&v, SensorKind::PixelDepthInput)["value"]
    );
    assert_eq!(
        json!("--"),
        sensor(&v, SensorKind::PixelDepthOutput)["value"]
    );
}

#[test]
fn the_max_resolution_shows_the_label() {
    let cfg = cfg();
    let state = state(&["PWON", "SYHDMIDIAGMAXRES NO"]);
    let v = view(&state, &cfg);
    assert_eq!(
        json!("No Limit"),
        sensor(&v, SensorKind::MaxResolution)["value"]
    );
}

#[test]
fn the_quick_select_offers_the_slots_of_the_receiver() {
    // A listed count below 5 counts as 5.
    let cfg = read_with_quick_selects(cfg(), Some(3));
    let state = state(&["PWON"]);
    let v = view(&state, &cfg);
    let options = |n: usize| -> Value { (1..=n).map(|i| format!("Quick Select {i}")).collect() };
    assert_eq!(options(5), select(&v, SelectKind::QuickSelect)["options"]);
    // A quick select that the probe found counts too.
    let probed = cfg.with_probe(Some(crate::config_store::ProbeResult {
        quick_selects: Some(6),
        ..Default::default()
    }));
    let v = view(&state, &probed);
    assert_eq!(options(6), select(&v, SelectKind::QuickSelect)["options"]);
    let none = read_with_quick_selects(self::cfg(), Some(0));
    assert!(!EntityKind::all(&none).any(|k| k == EntityKind::Select(SelectKind::QuickSelect)));
}

#[test]
fn a_receiver_without_a_tuner_has_no_tuner_parts() {
    let with = |has_tuner| DeviceConfig { has_tuner, ..cfg() };
    let tuner_kinds = |c: &DeviceConfig| {
        EntityKind::all(c)
            .filter(|k| {
                matches!(
                    k,
                    EntityKind::Select(SelectKind::TunerBand | SelectKind::TunerPreset)
                        | EntityKind::Sensor(SensorKind::TunerFrequency)
                )
            })
            .count()
    };
    let channels = |c: &DeviceConfig| {
        feature_names(&definition(c, EntityKind::MediaPlayer))
            .iter()
            .any(|f| f == "channel_switcher")
    };
    // The commands and the UI pages of the remote.
    let remote = |c: &DeviceConfig| {
        let text = definition(c, EntityKind::Remote)["options"].to_string();
        (
            text.matches("TUNER_").count(),
            // The analog input named `TUNER` is there without a tuner too.
            text.contains("INPUT_TUNER"),
        )
    };
    for has_tuner in [None, Some(true)] {
        let c = with(has_tuner);
        assert_eq!(3, tuner_kinds(&c), "{has_tuner:?}");
        assert!(channels(&c));
        assert!(remote(&c).1);
    }
    let none = with(Some(false));
    assert_eq!(0, tuner_kinds(&none));
    assert!(!channels(&none));
    assert_eq!((0, true), remote(&none));
}
