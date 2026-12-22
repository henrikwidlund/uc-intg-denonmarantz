// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Tests of the saved values of the receiver against a fake receiver.

use super::DenonActor;
use super::config::read_differently;
use super::connect::FailedPages;
use super::ctx::Ctx;
use super::tests::Event;
use super::tests::test_hooks::{Run, RunCtx, TakeReceiverInfo};
use super::tests::{
    CHANNELS_PAGE, FAKE_MAC, FAKE_SERIAL, QUICK, VIDEO_PAGE, WEB_CONFIG, after_the_extra_values,
    answers_all, cfg, channel_actor, configs, connect_http_only, entity_state, fake_info,
    http_actor_with_web, local, media_state, older_receiver, on_port, probed_cfg, rig, rig_on,
    rig_with, status_count, stored, stored_info,
};
use crate::config_store::{self, CommApiVersion, DEFAULT_SIGNAL_SECS, DeviceConfig};
use crate::device::{Command, DeviceAddr, DeviceEvent, DeviceMsg, DeviceStatus};
use crate::entities::sensor::EMPTY;
use crate::entities::{EntityKind, NumberKind, SelectKind, SensorKind};
use crate::test_support::{Fake, FakeWeb, plain_listener, refused_web_http, until};
use denon_marantz::{ReceiverType, UpdateMethod, WebPages};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one scenario with several steps")]
async fn names_are_asked_only_while_they_are_used_and_then_stored() {
    local(async {
        let rig = rig_on(older_receiver().await, |_| cfg(), answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        // Time for queries that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(0, rig.telnet.count("OPTPN ?"));
        assert_eq!(0, rig.telnet.count("NSH"));

        // Not in standby: the receiver may not answer. Asked when it turns on.
        rig.telnet.send("ZMOFF");
        rig.telnet.send("SITUNER");
        until("off", || media_state(&rig.events) == Some("OFF".into())).await;
        // The sensor keeps the source while the receiver is off.
        let input = EntityKind::Sensor(SensorKind::InputSource);
        until("the tuner in the input sensor", || {
            entity_state(&rig.events, input, "value") == Some("TUNER".into())
        })
        .await;
        // Time for a query that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(0, rig.telnet.count("OPTPN ?"));
        rig.telnet.send("ZMON");
        until("the tuner presets", || rig.telnet.count("OPTPN ?") == 1).await;

        // Once per connection, while the tuner or network audio plays.
        rig.telnet.send("SINET");
        until("the favorites", || rig.telnet.count("NSH") == 1).await;
        rig.telnet.send("SITUNER");
        until("the tuner source", || {
            entity_state(&rig.events, EntityKind::MediaPlayer, "source") == Some("TUNER".into())
        })
        .await;
        // Time for a second query that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(1, rig.telnet.count("OPTPN ?"));

        // The names are stored when the answers stop. The select shows the stored names.
        for line in [
            "OPTPN01KEXP     009250",
            "OPTPN02         010110",
            "NSH00Radio 1",
            "NSH01",
        ] {
            rig.telnet.send(line);
        }
        until("the stored names", || {
            stored(&rig.events)
                == (
                    vec!["KEXP".to_owned(), "101.10 MHz".to_owned()],
                    vec!["Radio 1".to_owned(), String::new()],
                )
        })
        .await;
        let favorite = EntityKind::Select(SelectKind::NetworkFavorite);
        until("the stored name in the select", || {
            entity_state(&rig.events, favorite, "options") == Some(serde_json::json!(["1 Radio 1"]))
        })
        .await;

        // Another preset: only the current option, not the 56 options.
        let preset = EntityKind::Select(SelectKind::TunerPreset);
        let before = rig.events.lock().expect("lock").len();
        rig.telnet.send("TPAN02");
        until("the current preset", || {
            entity_state(&rig.events, preset, "current_option") == Some("2 101.10 MHz".into())
        })
        .await;
        let options_of = |from: usize| {
            let events = rig.events.lock().expect("lock");
            events[from..].iter().any(|event| {
                matches!(event, Event::Changes { changes, .. }
                    if changes.iter().any(|(k, attrs)| *k == preset && attrs.contains_key("options")))
            })
        };
        assert!(!options_of(before));
        // Zone 2 power does not build the options again.
        let before = rig.events.lock().expect("lock").len();
        for line in ["Z2ON", "Z2OFF", "SLP020"] {
            rig.telnet.send(line);
        }
        let sleep = EntityKind::Sensor(SensorKind::SleepTimer);
        until("the sleep timer", || {
            entity_state(&rig.events, sleep, "value") == Some(20.0.into())
        })
        .await;
        assert!(!options_of(before));
        // The options are empty while the receiver is off, and come back when it turns on.
        rig.telnet.send("ZMOFF");
        until("no options", || {
            entity_state(&rig.events, preset, "options") == Some(serde_json::json!([EMPTY]))
        })
        .await;
        rig.telnet.send("ZMON");
        until("the options again", || {
            entity_state(&rig.events, preset, "options")
                == Some(serde_json::json!(["1 KEXP", "2 101.10 MHz"]))
        })
        .await;

        // A saved favorite has a new name: the names are read again.
        let names = rig.telnet.count("NSH");
        let save = Command::api(EntityKind::MediaPlayer, "NSC01", None);
        rig.actor.send(save).await.expect("send").expect("save");
        until("the names again", || rig.telnet.count("NSH") > names).await;
        let presets = rig.telnet.count("OPTPN ?");
        let save = Command::api(EntityKind::MediaPlayer, "TPANMEM03", None);
        rig.actor.send(save).await.expect("send").expect("save");
        until("the presets again", || {
            rig.telnet.count("OPTPN ?") > presets
        })
        .await;
        let presets = rig.telnet.count("OPTPN ?");
        let save = Command::api(EntityKind::MediaPlayer, "TPHDMEM04", None);
        rig.actor.send(save).await.expect("send").expect("save");
        until("the presets after an HD Radio save", || {
            rig.telnet.count("OPTPN ?") > presets
        })
        .await;

        // A new name is sent. Other changes do not build the options of the select again.
        rig.telnet.send("NSH01Jazz");
        until("the new name", || {
            entity_state(&rig.events, favorite, "options")
                .is_some_and(|o| o.to_string().contains("2 Jazz"))
        })
        .await;
        let before = rig.events.lock().expect("lock").len();
        rig.telnet.send("SLP010");
        until("the sleep timer", || {
            entity_state(&rig.events, sleep, "value") == Some(10.0.into())
        })
        .await;
        let events = rig.events.lock().expect("lock");
        let built = events[before..].iter().any(|event| {
            matches!(event, Event::Changes { changes, .. }
                if changes.iter().any(|(k, attrs)| *k == favorite && attrs.contains_key("options")))
        });
        assert!(!built);
    })
    .await;
}

/// Wait until the start is done. The receiver must have no sound mode list and its main zone must
/// stay on: the select shows no options while the start runs and the groups when it is done.
async fn until_synced(events: &Mutex<Vec<Event>>) {
    let select = EntityKind::Select(SelectKind::SoundMode);
    until("the end of the start", || {
        let events = events.lock().expect("lock");
        let mut empty = false;
        events
            .iter()
            .filter_map(|event| match event {
                Event::Changes { changes, .. } => changes
                    .iter()
                    .find(|(kind, _)| *kind == select)
                    .and_then(|(_, attrs)| attrs.get("options")),
                _ => None,
            })
            .any(|options| {
                let groups = options
                    .as_array()
                    .is_some_and(|o| o.iter().any(|v| v == "MOVIE"));
                empty |= !groups;
                empty && groups
            })
    })
    .await;
}

#[tokio::test]
async fn a_new_source_name_that_plays_the_tuner_asks_the_names() {
    local(async {
        // The main source comes only from HTTP, as a name that the user gave.
        let http = older_receiver().await;
        http.set_main_source("Radio");
        let rig = rig_on(http, |_| cfg(), answers_all, QUICK).await;
        until_synced(&rig.events).await;
        assert_eq!(0, rig.telnet.count("OPTPN ?"));

        // The tuner gets that name, so the main source plays the tuner.
        rig.telnet.send("SSFUNTUNER Radio");
        rig.telnet.send("SSFUN END");
        until("the tuner presets", || rig.telnet.count("OPTPN ?") >= 1).await;
        // Time for a second query that must not come.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(1, rig.telnet.count("OPTPN ?"));
    })
    .await;
}

#[tokio::test]
async fn a_new_configuration_keeps_the_names_that_the_actor_learned() {
    local(async {
        let learned = vec!["Radio 1".to_owned()];
        let first = DeviceConfig {
            network_favorite_names: learned.clone(),
            tuner_presets_lettered: Some(true),
            ..cfg()
        };
        let rig = rig_with(move |_| first, answers_all, QUICK).await;
        until("the stored values", || stored_info(&rig.events).is_some()).await;
        let count = configs(&rig.events).len();
        // A setup with older names. Another poll time connects again, and the connect saves the
        // receiver values.
        let setup = DeviceConfig {
            network_favorite_names: vec!["Old".into()],
            signal_poll_secs: Some(5),
            ..cfg()
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        until("saved again", || configs(&rig.events).len() > count).await;
        let saved = configs(&rig.events).pop().expect("saved");
        assert_eq!(
            (learned, Some(true)),
            (saved.network_favorite_names, saved.tuner_presets_lettered)
        );
    })
    .await;
}

#[tokio::test]
async fn a_saved_configuration_has_the_count_of_the_new_configurations() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the stored values", || stored_info(&rig.events).is_some()).await;
        let versions = || -> Vec<u64> {
            rig.events
                .lock()
                .expect("lock")
                .iter()
                .filter_map(|event| match event {
                    Event::Config { version, .. } => Some(*version),
                    _ => None,
                })
                .collect()
        };
        // Another poll time connects again, and the connect saves the receiver values.
        let setup = DeviceConfig {
            signal_poll_secs: Some(5),
            ..cfg()
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        until("saved again", || versions().last() != Some(&0)).await;
        let versions = versions();
        assert_eq!(Some(&0), versions.first(), "{versions:?}");
        assert!(versions.is_sorted(), "{versions:?}");
        assert_eq!(Some(&1), versions.last(), "{versions:?}");
    })
    .await;
}

#[tokio::test]
async fn the_same_signal_time_in_another_form_does_not_connect_again() {
    local(async {
        let first = DeviceConfig {
            signal_poll_secs: None,
            ..cfg()
        };
        let rig = rig_with(move |_| first, answers_all, QUICK).await;
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) == 1
        })
        .await;
        // No value and 5 are the same time.
        let setup = DeviceConfig {
            signal_poll_secs: Some(DEFAULT_SIGNAL_SECS),
            ..cfg()
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        // Time for a reconnect that must not come.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(0, status_count(&rig.events, DeviceStatus::Disconnected));
        assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
    })
    .await;
}

#[tokio::test]
async fn the_connect_adds_the_receiver_kind_to_the_configuration() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        let reported = || {
            rig.events.lock().expect("lock").iter().any(|event| {
                matches!(event, Event::Config { cfg, .. }
                    if cfg.receiver_type == Some(config_store::ReceiverGeneration::AvrX)
                        && cfg.update_method == Some(config_store::HttpReadMethod::AppCommand))
            })
        };
        until("the receiver kind", reported).await;
    })
    .await;
}

#[tokio::test]
async fn the_connect_adds_the_mac_address_to_a_configuration_with_a_serial_number() {
    local(async {
        // A configuration of the Python integration: the serial number is the id.
        let cfg = DeviceConfig {
            id: FAKE_SERIAL.into(),
            mac: None,
            ..cfg()
        };
        let (_actor, events, _http) = connect_http_only(cfg).await;
        let added = || {
            events.lock().expect("lock").iter().any(|event| {
                matches!(event, Event::Config { cfg, .. }
                    if cfg.id == FAKE_SERIAL
                        && cfg.id_kind == config_store::IdKind::Serial
                        && cfg.mac.as_deref() == Some(FAKE_MAC)
                        && cfg.serial.as_deref() == Some(FAKE_SERIAL))
            })
        };
        until("the MAC address", added).await;
    })
    .await;
}

#[tokio::test]
async fn the_comm_api_version_is_saved() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        let saved = || {
            rig.events.lock().expect("lock").iter().any(|event| {
                matches!(event, Event::Config { cfg, .. }
                    if cfg.comm_api_version == CommApiVersion::parse("0301"))
            })
        };
        until("the version saved", saved).await;
    })
    .await;
}

#[tokio::test]
async fn the_form_of_the_tuner_presets_is_saved() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        rig.telnet.send("TPANA1");
        let saved = || {
            rig.events.lock().expect("lock").iter().any(|event| {
                matches!(event, Event::Config { cfg, .. } if cfg.tuner_presets_lettered == Some(true))
            })
        };
        until("the form saved", saved).await;
    })
    .await;
}

#[tokio::test]
async fn a_higher_reported_quick_select_is_saved() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        rig.telnet.send("SSQS6QSN Party");
        let saved = || {
            rig.events.lock().expect("lock").iter().any(|event| {
                matches!(event, Event::Config { cfg, .. }
                    if cfg.info().is_some_and(|info| info.reported_quick_selects == 6))
            })
        };
        until("the quick selects saved", saved).await;
        // A name of a lower slot does not save again: the next configuration has the form of the
        // tuner presets, which comes after the name.
        let before = configs(&rig.events).len();
        rig.telnet.send("SSQS2QSN Movie");
        rig.telnet.send("TPANA1");
        let form = || {
            rig.events.lock().expect("lock").iter().any(|event| {
                matches!(event, Event::Config { cfg, .. } if cfg.tuner_presets_lettered == Some(true))
            })
        };
        until("the form saved", form).await;
        let events = rig.events.lock().expect("lock");
        let after = events
            .iter()
            .filter_map(|event| match event {
                Event::Config { cfg, .. } => Some(cfg.tuner_presets_lettered),
                _ => None,
            })
            .skip(before);
        for lettered in after {
            assert_eq!(Some(true), lettered);
        }
    })
    .await;
}

/// The highest subwoofer whose level the receiver reported is saved, so its level number is
/// offered.
#[tokio::test]
async fn a_higher_reported_subwoofer_is_saved() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        after_the_extra_values(&rig).await;
        let saved = || -> Vec<u8> {
            let mut saved: Vec<u8> = configs(&rig.events)
                .iter()
                .filter_map(|cfg| cfg.reported_subwoofers)
                .collect();
            saved.dedup();
            saved
        };
        assert_eq!(Vec::<u8>::new(), saved());
        // The level adjust is not a level.
        rig.telnet.send("PSSWL ON");
        rig.telnet.send("PSSWL2 50");
        until("subwoofer 2 saved", || saved() == [2]).await;
        // A lower subwoofer does not save again, a higher one does.
        rig.telnet.send("PSSWL 505");
        rig.telnet.send("PSSWL4 485");
        until("subwoofer 4 saved", || saved() == [2, 4]).await;
        let level = EntityKind::Number(NumberKind::Subwoofer4Level);
        until("the level", || {
            entity_state(&rig.events, level, "value") == Some(serde_json::json!(-1.5))
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_higher_reported_quick_select_keeps_the_missing_sources() {
    local(async {
        let info = fake_info().await;
        let missing = denon_marantz::MissingSources {
            tone_control: true,
            ..denon_marantz::MissingSources::default()
        };
        let rig = rig_with(
            |port| DeviceConfig {
                missing,
                ..probed_cfg(&info, port, "1.0", "1.0")
            },
            answers_all,
            QUICK,
        )
        .await;
        after_the_extra_values(&rig).await;
        rig.telnet.send("SSQS6QSN Party");
        until("the quick selects saved", || {
            configs(&rig.events)
                .iter()
                .any(|c| c.info().is_some_and(|i| i.reported_quick_selects == 6))
        })
        .await;
        let sent = configs(&rig.events);
        assert!(
            sent.iter().all(|c| c.missing.tone_control),
            "{:?}",
            sent.iter().map(|c| c.missing).collect::<Vec<_>>()
        );
    })
    .await;
}

#[tokio::test]
async fn receiver_values_with_only_a_higher_quick_select_keep_the_missing_sources() {
    local(async {
        let info = fake_info().await;
        let missing = denon_marantz::MissingSources {
            tone_control: true,
            ..denon_marantz::MissingSources::default()
        };
        let rig = rig_with(
            |port| DeviceConfig {
                missing,
                ..probed_cfg(&info, port, "1.0", "1.0")
            },
            answers_all,
            QUICK,
        )
        .await;
        after_the_extra_values(&rig).await;
        until("the stored values", || stored_info(&rig.events).is_some()).await;
        let mut higher = stored_info(&rig.events).expect("info");
        assert_eq!(0, higher.reported_quick_selects);
        higher.reported_quick_selects = 6;
        rig.actor
            .send(TakeReceiverInfo(higher))
            .await
            .expect("send");
        until("the quick selects saved", || {
            configs(&rig.events)
                .iter()
                .any(|c| c.info().is_some_and(|i| i.reported_quick_selects == 6))
        })
        .await;
        let sent = configs(&rig.events);
        assert!(
            sent.iter().all(|c| c.missing.tone_control),
            "{:?}",
            sent.iter().map(|c| c.missing).collect::<Vec<_>>()
        );
    })
    .await;
}

#[tokio::test]
async fn a_connect_stores_the_receiver_values_and_the_next_one_uses_them() {
    local(async {
        let rig = rig(answers_all, QUICK).await;
        until("the stored values", || stored_info(&rig.events).is_some()).await;
        let reads = rig.http.description_reads();
        assert!(reads >= 1);
        let stored = rig
            .events
            .lock()
            .expect("lock")
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::Config { cfg, .. } if cfg.info().is_some() => Some(cfg.clone()),
                _ => None,
            });
        let stored = stored.expect("config");
        let text = serde_json::to_string(&stored).expect("json");
        assert_eq!(stored, serde_json::from_str(&text).expect("read"));
        // A failed connect before can have sent this status already.
        let before = status_count(&rig.events, DeviceStatus::Disconnected);
        rig.actor
            .send(DeviceMsg::Disconnect)
            .await
            .expect("disconnect");
        until("the disconnect", || {
            status_count(&rig.events, DeviceStatus::Disconnected) > before
        })
        .await;
        let connected = status_count(&rig.events, DeviceStatus::Connected);
        rig.actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the new connection", || {
            status_count(&rig.events, DeviceStatus::Connected) > connected
        })
        .await;
        assert_eq!(reads, rig.http.description_reads());
    })
    .await;
}

#[tokio::test]
async fn changed_receiver_values_are_stored_without_a_new_connect() {
    local(async {
        let mut info = fake_info().await;
        let name = info.friendly_name.clone();
        info.friendly_name = "Old name".into();
        let cfg = |port| cfg().with_info(on_port(info, port));
        let rig = rig_with(cfg, answers_all, QUICK).await;
        until("the new values", || {
            stored_info(&rig.events).is_some_and(|i| i.friendly_name == name)
        })
        .await;
        assert_eq!(0, rig.http.description_reads());
        assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
    })
    .await;
}

#[tokio::test]
async fn changed_receiver_values_are_stored_before_the_start_ends() {
    local(async {
        let mut info = fake_info().await;
        let name = info.friendly_name.clone();
        info.friendly_name = "Old name".into();
        let cfg = |port| cfg().with_info(on_port(info, port));
        let rig = rig_with(cfg, answers_all, QUICK).await;
        until("the new values", || {
            stored_info(&rig.events).is_some_and(|i| i.friendly_name == name)
        })
        .await;
        // The start reads the signal after the check. The fake answers that read late.
        assert_eq!(0, rig.http.audyssey_answers());
    })
    .await;
}

#[tokio::test]
async fn changed_receiver_values_of_a_connect_before_a_new_configuration_are_not_used() {
    local(async {
        let mut info = fake_info().await;
        info.friendly_name = "Old name".into();
        let http = Fake::start(true).await;
        let stored = DeviceConfig {
            missing: denon_marantz::MissingSources {
                web_pages: WebPages::of(VIDEO_PAGE),
                ..denon_marantz::MissingSources::default()
            },
            ..cfg()
        }
        .with_info(on_port(info, http.port()));
        let first = stored.clone();
        let rig = rig_on(http, move |_| first, answers_all, QUICK).await;
        // A new name does not connect again. The connect that runs has the old version.
        let renamed = DeviceConfig {
            name: "New name".into(),
            ..stored
        };
        rig.actor
            .send(DeviceMsg::UpdateConfig(Box::new(renamed)))
            .await
            .expect("update");
        until("connected", || {
            status_count(&rig.events, DeviceStatus::Connected) >= 1
        })
        .await;
        // The start reads the signal after the check of the stored values.
        until("the signal read", || rig.http.audyssey_reads() >= 1).await;
        // Time for a connect that must not come.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
        let saved = configs(&rig.events);
        assert!(
            saved
                .iter()
                .all(|c| c.missing.web_pages.contains(VIDEO_PAGE)
                    && c.info().is_some_and(|i| i.friendly_name == "Old name")),
            "{saved:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn changed_values_update_the_receiver_kind_without_a_new_connect() {
    local(async {
        let info = fake_info().await;
        let count = info.quick_select_count;
        let cfg = |port| {
            let mut info = on_port(info, port);
            info.quick_select_count = Some(99);
            cfg().with_info(info)
        };
        let rig = rig_with(cfg, answers_all, QUICK).await;
        let updated = || {
            rig.events.lock().expect("lock").iter().any(|event| {
                matches!(event, Event::Config { cfg, .. }
                    if cfg.info().is_some_and(|i| i.quick_select_count == count))
            })
        };
        until("the new receiver kind", updated).await;
        assert_eq!(1, status_count(&rig.events, DeviceStatus::Connected));
    })
    .await;
}

#[tokio::test]
async fn only_a_new_type_port_or_update_method_connects_again() {
    local(async {
        let info = fake_info().await;
        let mut renamed = info.clone();
        renamed.friendly_name = "Other name".into();
        assert!(!read_differently(&info, &renamed));
        let mut changed = [on_port(info.clone(), 1), info.clone(), info.clone()];
        changed[1].receiver_type = ReceiverType::AvrX2016;
        changed[2].update_method = UpdateMethod::StatusPages;
        for new in &changed {
            assert!(read_differently(&info, new), "{new:?}");
        }
    })
    .await;
}

fn pages_missing(cfg: &DeviceConfig) -> bool {
    cfg.missing.web_pages.contains(VIDEO_PAGE) && cfg.missing.web_pages.contains(CHANNELS_PAGE)
}

/// Connect until the actor saved the missing pages. Gives the saved configuration.
async fn learn_missing_pages(
    web: &FakeWeb,
) -> (DeviceAddr, Arc<Mutex<Vec<Event>>>, Fake, DeviceConfig) {
    let (actor, events, http) = http_actor_with_web(cfg(), web).await;
    until("the missing pages", || {
        configs(&events).iter().any(pages_missing)
    })
    .await;
    let saved = configs(&events)
        .into_iter()
        .find(pages_missing)
        .expect("saved");
    (actor, events, http, saved)
}

#[tokio::test]
async fn the_web_interface_port_is_saved() {
    local(async {
        let web = FakeWeb::start(404).await;
        let port = web.port();
        let saved_port = |events: &Mutex<Vec<Event>>| {
            configs(events)
                .into_iter()
                .find(|c| c.info().is_some_and(|i| i.web_interface_port == Some(port)))
        };
        let (actor, events, _http) = http_actor_with_web(cfg(), &web).await;
        until("the saved port", || saved_port(&events).is_some()).await;
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        // Stored values without the port: the start finds the same values, and the read of the web
        // interface gives the port.
        let mut info = saved_port(&events)
            .and_then(|c| c.info().cloned())
            .expect("info");
        info.web_interface_port = None;
        let (_actor, events, _http) = http_actor_with_web(cfg().with_info(info), &web).await;
        until("the saved port", || saved_port(&events).is_some()).await;
    })
    .await;
}

#[tokio::test]
async fn a_stored_web_interface_port_that_does_not_answer_is_looked_up_again() {
    local(async {
        let web = FakeWeb::start(404).await;
        let port = web.port();
        let has_port = |c: &DeviceConfig, p| c.info().is_some_and(|i| i.web_interface_port == p);
        let (actor, events, _http) = http_actor_with_web(cfg(), &web).await;
        until("the saved port", || {
            configs(&events).iter().any(|c| has_port(c, Some(port)))
        })
        .await;
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        let mut info = configs(&events)
            .into_iter()
            .rev()
            .find_map(|c| c.info().cloned())
            .expect("info");
        // A port that refuses the connection.
        let (closed, closed_port) = plain_listener("127.0.0.1").await;
        info.web_interface_port = Some(closed_port);
        drop(closed);
        WEB_CONFIG.set(Some(refused_web_http()));
        let (_actor, events, _http) = http_actor_with_web(cfg().with_info(info), &web).await;
        // The port is removed, and the next connect finds the port of the web interface.
        until("the found port after the removed one", || {
            let configs = configs(&events);
            configs
                .iter()
                .position(|c| has_port(c, None))
                .is_some_and(|at| configs[at..].iter().any(|c| has_port(c, Some(port))))
        })
        .await;
        assert_eq!(2, status_count(&events, DeviceStatus::Connected));
    })
    .await;
}

#[tokio::test]
async fn a_stored_web_interface_port_that_does_not_answer_is_looked_up_again_with_telnet() {
    local(async {
        let mut info = fake_info().await;
        // A port that refuses the connection.
        let (closed, closed_port) = plain_listener("127.0.0.1").await;
        drop(closed);
        info.web_interface_port = Some(closed_port);
        WEB_CONFIG.set(Some(refused_web_http()));
        let rig = rig_with(|_| cfg().with_info(info), answers_all, QUICK).await;
        let port = |c: &DeviceConfig| c.info().and_then(|i| i.web_interface_port);
        until("the found port after the removed one", || {
            let configs = configs(&rig.events);
            configs
                .iter()
                .position(|c| port(c).is_none())
                .is_some_and(|at| {
                    configs[at..]
                        .iter()
                        .any(|c| port(c).is_some_and(|p| p != closed_port))
                })
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn a_receiver_without_web_interface_connects_again_only_once() {
    local(async {
        // The stored port is also the port that the library looks at.
        let web = FakeWeb::closed().await;
        let mut info = fake_info().await;
        info.web_interface_port = Some(web.port());
        WEB_CONFIG.set(Some(refused_web_http()));
        let (_actor, events, _http) = http_actor_with_web(cfg().with_info(info), &web).await;
        let port = |c: &DeviceConfig| c.info().and_then(|i| i.web_interface_port);
        until("the removed port", || {
            configs(&events).iter().any(|c| port(c).is_none())
        })
        .await;
        until("the second connect", || {
            2 == status_count(&events, DeviceStatus::Connected)
        })
        .await;
        // Time for a third connect that must not come. Windows reports the refused connection late.
        let wait = if cfg!(windows) { 3000 } else { 500 };
        tokio::time::sleep(Duration::from_millis(wait)).await;
        assert_eq!(2, status_count(&events, DeviceStatus::Connected));
        // The second connect looked for the port: one more such connect marks the web interface as
        // missing.
        until("the refused mark", || {
            configs(&events)
                .last()
                .is_some_and(|c| c.missing.web_interface_refused)
        })
        .await;
        let last = configs(&events).pop().expect("saved");
        assert_eq!(None, port(&last));
        assert!(!last.missing.web_interface);
    })
    .await;
}

/// Stored values without a web interface port, and the mark of a refused probe.
async fn refused_before() -> DeviceConfig {
    let mut info = fake_info().await;
    info.web_interface_port = None;
    let mut cfg = cfg().with_info(info);
    cfg.missing.web_interface_refused = true;
    cfg
}

#[tokio::test]
async fn a_web_interface_that_refuses_on_two_connects_is_stored_as_missing() {
    local(async {
        let web = FakeWeb::closed().await;
        // The stored mark stands for the first connect.
        let cfg = refused_before().await;
        WEB_CONFIG.set(Some(refused_web_http()));
        let (_actor, events, _http) = http_actor_with_web(cfg, &web).await;
        until("the missing web interface", || {
            configs(&events).iter().any(|c| c.missing.web_interface)
        })
        .await;
        let last = configs(&events).pop().expect("saved");
        assert_eq!(WebPages::ALL, last.missing.all_web_pages());
        assert_eq!(1, status_count(&events, DeviceStatus::Connected));
    })
    .await;
}

#[tokio::test]
async fn a_web_interface_that_answers_clears_the_refused_mark() {
    local(async {
        let web = FakeWeb::start(404).await;
        let cfg = refused_before().await;
        let (_actor, events, _http) = http_actor_with_web(cfg, &web).await;
        until("the cleared mark", || {
            configs(&events)
                .iter()
                .any(|c| !c.missing.web_interface_refused)
        })
        .await;
        assert!(configs(&events).iter().all(|c| !c.missing.web_interface));
    })
    .await;
}

#[test]
fn a_failed_page_counts_from_the_second_connect_until_it_is_cleared() {
    let video = WebPages::of(VIDEO_PAGE);
    let mut failed = FailedPages::default();
    failed.connected();
    assert_eq!(WebPages::EMPTY, failed.take(video));
    // The same connection does not count twice.
    assert_eq!(WebPages::EMPTY, failed.take(video));
    failed.connected();
    assert_eq!(WebPages::EMPTY, failed.take(WebPages::of(CHANNELS_PAGE)));
    assert_eq!(video, failed.take(video));
    failed.clear();
    assert_eq!(WebPages::EMPTY, failed.take(video));
    failed.connected();
    assert_eq!(video, failed.take(video));
}

#[tokio::test]
async fn a_page_that_fails_is_stored_as_missing_on_the_second_connect() {
    local(async {
        let web = FakeWeb::start(500).await;
        let failed = |events: &Mutex<Vec<Event>>| {
            configs(events)
                .iter()
                .any(|c| c.missing.web_pages_failed.contains(VIDEO_PAGE))
        };
        let (actor, events, http) = http_actor_with_web(cfg(), &web).await;
        until("both tries of the video page", || {
            web.requests(VIDEO_PAGE) >= 2
        })
        .await;
        // Each HTTP poll stores what the reads found.
        let reads = http.app_commands();
        until("two more HTTP polls", || http.app_commands() >= reads + 2).await;
        assert!(!failed(&events));
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");
        actor.send(DeviceMsg::Connect).await.expect("connect");
        until("the failed page", || failed(&events)).await;
    })
    .await;
}

#[tokio::test]
async fn missing_pages_are_saved_once_and_not_asked_after_a_reconnect() {
    local(async {
        let web = FakeWeb::start(404).await;
        let (actor, events, _http, saved) = learn_missing_pages(&web).await;
        // More polls and signal reads save nothing new. Both run every 100 ms.
        let before = configs(&events).len();
        // Time for saves that must not come.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let later = configs(&events);
        assert!(
            later[before..].iter().all(|c| c.missing == saved.missing),
            "{:?}",
            later[before..]
                .iter()
                .map(|c| c.missing)
                .collect::<Vec<_>>()
        );
        actor.send(DeviceMsg::Disconnect).await.expect("disconnect");

        // With the stored values and missing sources, the pages are not asked again.
        let web = FakeWeb::start(404).await;
        let (_actor, events, _http) = http_actor_with_web(saved, &web).await;
        until("connected", || {
            status_count(&events, DeviceStatus::Connected) == 1
        })
        .await;
        // Time for page requests that must not come.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(
            (0, 0),
            (web.requests(VIDEO_PAGE), web.requests(CHANNELS_PAGE))
        );
    })
    .await;
}

/// New receiver values can change which entities the receiver has: all entities are sent after
/// them, also without a new connect.
#[tokio::test]
async fn new_receiver_values_send_all_entities() {
    local(async {
        let info = fake_info().await;
        let (actor, mut events) = channel_actor();
        actor
            .send(Run(|_: &mut DenonActor| ()))
            .await
            .expect("send");
        while events.try_recv().is_ok() {}
        let all = actor
            .send(RunCtx(move |act: &mut DenonActor, ctx: &mut Ctx<_>| {
                act.info_changed(info, act.cfg_version, ctx);
                assert!(act.timers.connect.is_none(), "no new connect");
                EntityKind::all(&act.cfg).count()
            }))
            .await
            .expect("send");
        let sent = std::iter::from_fn(|| events.try_recv().ok()).any(
            |event| matches!(event, DeviceEvent::Changes { changes, .. } if changes.len() == all),
        );
        assert!(sent, "no send of all entities");
    })
    .await;
}

/// The link asks for all entities after each change of the entities.
#[tokio::test]
async fn send_all_sends_all_entities() {
    local(async {
        let (actor, mut events) = channel_actor();
        actor
            .send(Run(|_: &mut DenonActor| ()))
            .await
            .expect("send");
        while events.try_recv().is_ok() {}
        actor.do_send(DeviceMsg::SendAll);
        let all = actor
            .send(Run(|act: &mut DenonActor| {
                EntityKind::all(&act.cfg).count()
            }))
            .await
            .expect("send");
        let sent = std::iter::from_fn(|| events.try_recv().ok()).any(
            |event| matches!(event, DeviceEvent::Changes { changes, .. } if changes.len() == all),
        );
        assert!(sent, "no send of all entities");
    })
    .await;
}

#[tokio::test]
async fn new_receiver_values_clear_the_missing_sources() {
    local(async {
        // Missing sources without receiver values: the connect reads new values.
        let web = FakeWeb::start(404).await;
        let cfg = DeviceConfig {
            missing: denon_marantz::MissingSources {
                tone_control: true,
                web_pages: WebPages::of(VIDEO_PAGE),
                ..denon_marantz::MissingSources::default()
            },
            ..cfg()
        };
        let (_actor, events, _http) = http_actor_with_web(cfg, &web).await;
        until("the receiver values", || {
            configs(&events).iter().any(|c| c.info().is_some())
        })
        .await;
        let first = configs(&events)
            .into_iter()
            .find(|c| c.info().is_some())
            .expect("saved");
        assert!(!first.missing.tone_control, "{:?}", first.missing);
    })
    .await;
}

#[tokio::test]
async fn a_new_setup_asks_the_missing_pages_again() {
    local(async {
        let web = FakeWeb::start(404).await;
        let (actor, events, _http, saved) = learn_missing_pages(&web).await;
        let connected = status_count(&events, DeviceStatus::Connected);
        let asked = web.requests(VIDEO_PAGE);
        // A new setup gives the configuration without missing sources.
        let setup = DeviceConfig {
            missing: denon_marantz::MissingSources::default(),
            ..saved
        };
        actor
            .send(DeviceMsg::UpdateConfig(Box::new(setup)))
            .await
            .expect("update");
        until("connected again", || {
            status_count(&events, DeviceStatus::Connected) > connected
        })
        .await;
        until("the video page asked again", || {
            web.requests(VIDEO_PAGE) > asked
        })
        .await;
    })
    .await;
}
