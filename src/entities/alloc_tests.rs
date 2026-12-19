// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Allocations of the entity update path. Every burst of events of the receiver builds the
//! attributes of all entities. The counter counts only the allocations of the current thread, so
//! these tests run with the other tests. The measured code runs on the test thread.
//! The link part of a send (`apply`) is measured in `src/driver/link.rs`.
//! Run `cargo test --locked alloc_ -- --nocapture` to see the measured values.
//! The limits are a little above the measured counts, and about 5 % above the measured bytes. The
//! margin covers changes in std or in the libraries, other targets and Rust versions.

use super::{Change, EntityKind, SensorKind, View, attributes, media_player};
use crate::config_store::DeviceConfig;
use crate::test_support::alloc_count;
use denon_marantz::State;
use denon_marantz::proto::telnet::Message;

fn cfg() -> DeviceConfig {
    DeviceConfig {
        id: "SERIAL0000001".into(),
        id_kind: crate::config_store::IdKind::Serial,
        serial: None,
        mac: None,
        name: "AVR".into(),
        address: "192.0.2.1".into(),
        host: None,
        support_sound_mode: true,
        show_all_inputs: false,
        use_telnet: true,
        is_denon: true,
        is_dirac_supported: Some(true),
        signal_poll_secs: Some(0),
        volume_step: crate::config_store::VolumeStep::Half,
        receiver_type: None,
        update_method: None,
        comm_api_version: None,
        has_tuner: None,
        tuner_presets_lettered: None,
        tuner: None,
        tuner_preset_names: Vec::new(),
        network_favorite_names: Vec::new(),
        values: crate::config_store::ReceiverValues::default(),
        missing: denon_marantz::MissingSources::default(),
        unknown: crate::config_store::UnknownFields::default(),
    }
}

fn state() -> State {
    let mut state = State::new(true);
    for line in [
        "PWON",
        "MV45",
        "MUOFF",
        "SINET",
        "MSSTEREO",
        "NSE0Now Playing",
        "NSE1A Title",
        "NSE2An Artist",
        "SSFUNGAME Console",
        "DIM DAR",
        "ECOAUTO",
        "PSDYNEQ ON",
        "OPDLSSL1NAME Cinema",
        "OPDLSSL1TYP BC",
    ] {
        let message = Message::parse(line).expect("message");
        state.apply_message(&message);
    }
    state
}

/// The attributes of all entities. Returns the number of entities.
fn build(state: &State, cfg: &DeviceConfig) -> usize {
    build_some(state, cfg, |_| true, false)
}

/// The attributes of the entities that `keep` takes, as `emit` builds them. With `levels`, the
/// media player gives only its volume and mute, as in a volume step. Returns the number of
/// entities.
fn build_some(
    state: &State,
    cfg: &DeviceConfig,
    keep: impl Fn(EntityKind) -> bool,
    levels: bool,
) -> usize {
    let view = View {
        state,
        cfg,
        connected: true,
        artwork_url: None,
        paused: false,
        sound_mode: super::select::active_sound_mode(state, true).option(),
        sound_groups: true,
        heos: None,
        position: None,
        play_state_pending: false,
        keep_position: false,
    };
    let changes: Vec<_> = EntityKind::all(cfg)
        .filter(|k| keep(*k))
        .map(|kind| {
            if levels && kind == EntityKind::MediaPlayer {
                Change::MediaPlayer(Box::new(media_player::level_attributes(&view)))
            } else {
                attributes(&view, kind)
            }
        })
        .collect();
    std::hint::black_box(&changes);
    changes.len()
}

#[test]
fn alloc_update_path() {
    let (state, cfg) = (state(), cfg());
    // The warm-up builds the tables that are built once.
    let (blocks, bytes) = alloc_count(
        || {
            build(&state, &cfg);
        },
        || {
            std::hint::black_box(build(&state, &cfg));
        },
    );
    println!(
        "entities {}, per update: {blocks} allocations, {bytes} bytes",
        EntityKind::all(&cfg).count(),
    );
    assert!(
        blocks <= 360 && bytes <= 31_400,
        "{blocks} allocations, {bytes} bytes"
    );
}

#[test]
fn alloc_state_copy() {
    let state = state();
    let (blocks, bytes) = alloc_count(
        || {},
        || {
            std::hint::black_box(state.clone());
        },
    );
    println!("a copy of the state: {blocks} allocations, {bytes} bytes");
    assert!(
        blocks <= 10 && bytes <= 260,
        "{blocks} allocations, {bytes} bytes"
    );
}

#[test]
fn alloc_volume_update() {
    let (state, cfg) = (state(), cfg());
    let keep = |kind| {
        matches!(
            kind,
            EntityKind::MediaPlayer
                | EntityKind::Sensor(SensorKind::VolumeDb | SensorKind::VolumeAbsolute)
        )
    };
    let (blocks, bytes) = alloc_count(
        || {
            build_some(&state, &cfg, keep, true);
        },
        || {
            std::hint::black_box(build_some(&state, &cfg, keep, true));
        },
    );
    println!("per volume update: {blocks} allocations, {bytes} bytes");
    assert!(
        blocks <= 3 && bytes <= 540,
        "{blocks} allocations, {bytes} bytes"
    );
}
