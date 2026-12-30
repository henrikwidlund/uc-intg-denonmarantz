// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Allocations of the entity update path. Every burst of events of the receiver builds the
//! attributes of the entities that show a changed group. The counter counts only the allocations of
//! the current thread, so these tests run with the other tests. The measured code runs on the test
//! thread. The link part of a send (`apply`) is measured in `src/driver/link.rs`.
//! Run `cargo test --locked alloc_ -- --nocapture` to see the measured values.
//! The limits are a little above the measured counts, and about 5 % above the measured bytes. The
//! margin covers changes in std or in the libraries, other targets and Rust versions.
//! Three tests have the exact count 0. Two cover a refused command: the parse and the Dirac Live
//! check. One covers the rule of the `repeat` and `shuffle` features.

use super::command::EntityCommand;
use super::speakers::{self, Rule};
use super::{EntityKind, View, change, media_player, shows};
use crate::config_store::DeviceConfig;
use crate::device::state::Dirty;
use crate::device::{Command, send_capacity};
use crate::errors::{BlockReason, ServiceError};
use crate::test_support::alloc_count::{Allocs, RUNS, measure};
use denon_marantz::proto::telnet::Message;
use denon_marantz::{Setting, State, Zone};
use serde_json::Map;

fn cfg() -> DeviceConfig {
    // With the numbers of the answered late values.
    super::tests::all_answered(DeviceConfig {
        signal_poll_secs: Some(0),
        ..super::tests::base_cfg()
    })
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

/// The attributes of the entities that show a group of `dirty`, as the actor builds them. Returns
/// the number of entities.
fn build(state: &State, cfg: &DeviceConfig, dirty: Dirty) -> usize {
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
    // The start size of the actor, see `DenonActor::send_groups`. The actor builds nothing when
    // no group is dirty.
    let capacity = if dirty.is_empty() {
        0
    } else {
        send_capacity(cfg, dirty)
    };
    let mut changes = Vec::with_capacity(capacity);
    changes.extend(
        EntityKind::every()
            .filter(|&kind| shows(kind, dirty) && kind.has(cfg))
            .filter_map(|kind| change(&view, kind, dirty)),
    );
    std::hint::black_box(&changes);
    changes.len()
}

#[test]
fn alloc_update_path() {
    let (state, cfg) = (state(), cfg());
    // The warm-up builds the tables that are built once.
    let ((), Allocs { blocks, bytes }) = measure(|| {
        std::hint::black_box(build(&state, &cfg, Dirty::ALL));
    });
    println!(
        "entities {}, per update: {blocks} allocations, {bytes} bytes",
        EntityKind::all(&cfg).count(),
    );
    assert!(
        blocks <= 325 && bytes <= 20_340,
        "{blocks} allocations, {bytes} bytes"
    );
}

#[test]
fn alloc_state_copy() {
    let state = state();
    let ((), Allocs { blocks, bytes }) = measure(|| {
        std::hint::black_box(state.clone());
    });
    println!("a copy of the state: {blocks} allocations, {bytes} bytes");
    assert!(
        blocks <= 10 && bytes <= 260,
        "{blocks} allocations, {bytes} bytes"
    );
}

/// The entities and the measured allocations of a send of the groups `dirty`.
fn measure_groups(dirty: Dirty) -> (usize, Allocs) {
    let (state, cfg) = (state(), cfg());
    let entities = build(&state, &cfg, dirty);
    let ((), allocs) = measure(|| {
        std::hint::black_box(build(&state, &cfg, dirty));
    });
    (entities, allocs)
}

#[test]
fn alloc_volume_update() {
    let (entities, Allocs { blocks, bytes }) = measure_groups(Dirty::VOLUME);
    println!("per volume update: {entities} entities, {blocks} allocations, {bytes} bytes");
    assert_eq!(3, entities);
    assert!(
        blocks <= 3 && bytes <= 540,
        "{blocks} allocations, {bytes} bytes"
    );
}

#[test]
fn alloc_title_update() {
    let (entities, Allocs { blocks, bytes }) = measure_groups(Dirty::PLAYER);
    println!("per title update: {entities} entities, {blocks} allocations, {bytes} bytes");
    assert_eq!(1, entities);
    assert!(
        blocks <= 6 && bytes <= 565,
        "{blocks} allocations, {bytes} bytes"
    );
}

#[test]
fn alloc_setting_update() {
    let (entities, Allocs { blocks, bytes }) = measure_groups(Dirty::DIMMER);
    println!("per dimmer update: {entities} entities, {blocks} allocations, {bytes} bytes");
    assert_eq!(2, entities);
    assert!(
        blocks <= 3 && bytes <= 280,
        "{blocks} allocations, {bytes} bytes"
    );
}

/// The group with the most allocations.
#[test]
fn alloc_signal_update() {
    let (entities, Allocs { blocks, bytes }) = measure_groups(Dirty::SIGNAL);
    println!("per signal update: {entities} entities, {blocks} allocations, {bytes} bytes");
    assert_eq!(16, entities);
    assert!(
        blocks <= 18 && bytes <= 1_120,
        "{blocks} allocations, {bytes} bytes"
    );
}

/// The group with the most entities: sensors, switches and numbers of the sound settings. A
/// switch and a number allocate nothing.
#[test]
fn alloc_sound_settings_update() {
    let (entities, Allocs { blocks, bytes }) = measure_groups(Dirty::SOUND_SETTINGS);
    println!("per sound settings update: {entities} entities, {blocks} allocations, {bytes} bytes");
    assert_eq!(33, entities);
    assert!(
        blocks <= 14 && bytes <= 2_250,
        "{blocks} allocations, {bytes} bytes"
    );
}

/// A setting that no entity shows builds nothing.
#[test]
fn alloc_hidden_setting_update() {
    let dirty = Dirty::of(Setting::ChannelVolumes, Some(Zone::Main));
    let (entities, Allocs { blocks, .. }) = measure_groups(dirty);
    assert_eq!((0, 0), (entities, blocks));
}

/// The parse of a media player command that the receiver has no command for, as the command
/// handler runs it for a button press. The reason of the error has the static name, so nothing
/// is allocated.
#[test]
fn alloc_parse_of_a_command_without_a_receiver_command() {
    // One command for the warm-up and for each run: the parse takes the command.
    let mut commands: Vec<EntityCommand> = (0..=RUNS)
        .map(|_| {
            EntityCommand::from_api(EntityKind::MediaPlayer, "fast_forward", Map::new())
                .expect("a command")
        })
        .collect();
    let (result, allocs) = measure(|| Command::from_entity(commands.pop().expect("a command")));
    assert!(commands.is_empty());
    assert!(
        matches!(
            &result,
            Err((name, ServiceError::Blocked(BlockReason::NoCommand(reason))))
                if name == "fast_forward" && reason == "fast_forward"
        ),
        "{result:?}"
    );
    assert_eq!(0, allocs.blocks);
}

/// The check of a command that changes a speaker setting while a Dirac Live filter is active:
/// the reason of the error is built without a text, so nothing is allocated.
#[test]
fn alloc_dirac_check_under_an_active_filter() {
    let mut state = state();
    state.apply_message(&Message::parse("PSDIRAC 2").expect("message"));
    let (result, allocs) = measure(|| speakers::check(Rule::Filter, &state));
    assert_eq!(
        Err(ServiceError::Blocked(BlockReason::FilterActive)),
        result
    );
    assert_eq!(0, allocs.blocks);
}

/// The rule of the `repeat` and `shuffle` features, as the actor runs it for a send that reads the
/// media groups, while HEOS plays on network audio: it reads borrowed state, so nothing is
/// allocated.
#[tokio::test]
async fn alloc_repeat_shuffle_rule() {
    // The player state is made before the count.
    let player = super::output_tests::heos_player(crate::test_support::HeosItem::song()).await;
    let state = state();
    let (result, allocs) =
        measure(|| media_player::lists_repeat_shuffle(&state, true, Some(&player)));
    assert_eq!(Some(true), result);
    assert_eq!(0, allocs.blocks);
}
