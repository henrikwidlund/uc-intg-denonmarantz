// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! A second connection to the receiver. It gives the values that the receiver has, to compare
//! them with the values that the driver shows.

use crate::Fail;
use crate::restore::no_answer;
use denon_marantz::proto::{DeviceState, DiracFilter, DiracSlot, Power, Sleep, SourceInfo};
use denon_marantz::{
    Ask, AskWait, Avr, Feature, Info, Query, QueryGroup, Setting, SettingStatus, Source,
    StartOptions, State, Zone,
};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// The longest wait for the answers, see [`ask_wait`]. The receiver answers late while other
/// queries of the connection wait before them.
pub const ANSWER_LIMIT: Duration = Duration::from_secs(15);

/// The longest wait of [`fresh_volume`]. The library sends the volume query after the queries that
/// wait on the connection, and keeps unanswered queries after a time-out. Another task can ask many
/// queries at the same time, for example [`Oracle::refresh`] (about 11 s on a real receiver). It
/// waits [`ANSWER_LIMIT`] for the queries before it and 10 s for its own answer.
const VOLUME_ANSWER: Duration = Duration::from_secs(10).saturating_add(ANSWER_LIMIT);

/// The longest wait for a receiver that is busy after a speaker preset change. An AVC-A10H gave no
/// answer for more than 20 s.
pub const PRESET_QUIET: Duration = Duration::from_secs(45);

/// The result of [`ask_wait`] and [`ask_again`].
#[derive(Debug)]
pub struct Asked {
    /// The queries that were not answered, each once.
    pub unanswered: Vec<Cow<'static, str>>,
    /// The limit was reached: the unanswered queries are late. False if the receiver answered
    /// some queries and the others counted as not answered after the quiet time of the library.
    pub late: bool,
}

/// What [`ask_again`] does after a call of [`Avr::telnet_ask_wait`] or
/// [`Avr::telnet_refresh_wait`].
#[derive(Debug, PartialEq, Eq)]
enum AskStep {
    /// The receiver answered no query: ask the unanswered queries again.
    Again,
    /// Done. `late` tells if the unanswered queries are late, see [`Asked::late`].
    Done { late: bool },
}

/// The [`AskStep`] after a call that gave `wait`, which lists the queries that it waited for in
/// [`AskWait::waited`]. `limit_reached` tells if the limit of the caller is reached. A receiver
/// that answers no query in the quiet time is busy, so the queries are asked again until the limit.
/// A query that counts as not answered while other queries got answers is not late: a receiver does
/// not answer some queries in some modes. A read with no query in [`AskWait::unanswered`] has
/// nothing to ask again: the library leaves out a `DC?` that counted as not answered.
fn ask_step(wait: &AskWait, limit_reached: bool) -> AskStep {
    let all_silent = wait.none_answered() && !wait.unanswered.is_empty();
    if wait.timed_out {
        AskStep::Done { late: true }
    } else if !all_silent {
        AskStep::Done { late: false }
    } else if limit_reached {
        AskStep::Done { late: true }
    } else {
        AskStep::Again
    }
}

/// Asks `asks` with [`Avr::telnet_ask_wait`] and waits at most `limit` in all, see [`ask_again`].
/// To read the answer lines, subscribe to [`Avr::telnet_events`] before this call.
pub async fn ask_wait(avr: &Avr, asks: &[Ask<'_>], limit: Duration) -> Result<Asked, Fail> {
    let start = Instant::now();
    let wait = avr.telnet_ask_wait(asks, limit).await?;
    ask_again(avr, wait, start, limit).await
}

/// Go on after the first wait `wait` of a read that started at `start`, until `limit` in all:
/// while the receiver answers none of the queries of [`AskWait::waited`], the unanswered queries
/// are asked again with the time that is left, see [`ask_step`].
async fn ask_again(
    avr: &Avr,
    mut wait: AskWait,
    start: Instant,
    limit: Duration,
) -> Result<Asked, Fail> {
    loop {
        let left = limit.saturating_sub(start.elapsed());
        match ask_step(&wait, left.is_zero()) {
            AskStep::Done { late } => {
                return Ok(Asked {
                    unanswered: wait.unanswered,
                    late,
                });
            }
            AskStep::Again => {
                let again: Vec<Ask<'_>> = wait.unanswered.iter().map(|q| Ask::Raw(q)).collect();
                wait = avr.telnet_ask_wait(&again, left).await?;
            }
        }
    }
}

/// Ask the values that a speaker preset change changes (`Setting::quiet_changes`) and wait until
/// the receiver answers, at most [`PRESET_QUIET`], with the rule of [`ask_again`]. The receiver
/// answers no query for a while after a speaker preset change. Queries that are late are printed
/// and are not an error.
pub async fn wait_after_preset(avr: &Avr) -> Result<(), Fail> {
    let info = avr.info();
    let asks: Vec<Ask<'_>> = Setting::SpeakerPreset
        .quiet_changes(Some(Zone::Main))
        .iter()
        .copied()
        .filter(|&q| info.offers(q))
        .map(Ask::from)
        .collect();
    let asked = ask_wait(avr, &asks, PRESET_QUIET).await?;
    if asked.late && !asked.unanswered.is_empty() {
        crate::say(format_args!(
            "      no answer within {} s after the speaker preset to {:?}",
            PRESET_QUIET.as_secs(),
            asked.unanswered
        ));
    }
    Ok(())
}

/// The second connection. A clone shares the connection.
#[derive(Clone)]
pub struct Oracle {
    avr: Arc<Avr>,
}

/// The name that the driver shows for a listed source, without the text that it adds when two
/// shown sources share a name: the name that the user gave, else the display name. The driver does
/// not read the default names of the web interface.
pub(crate) fn driver_name(info: &SourceInfo) -> &str {
    info.name
        .as_deref()
        .unwrap_or_else(|| info.source.display_name())
}

/// The text that the driver adds in parentheses when two shown sources share a name, for example
/// `SAT/CBL`: the telnet name, else the display name.
pub(crate) fn label_suffix(source: &Source) -> &str {
    source
        .select_text()
        .unwrap_or_else(|| source.display_name())
}

/// Expected value of an entity. `None` is shown as `--`.
pub type Expected = (&'static str, Option<String>);

impl Oracle {
    pub async fn connect(host: &str) -> Result<Self, Fail> {
        let avr = Arc::new(Avr::builder(host).connect().await?);
        avr.start_with(StartOptions::new()).await?;
        let oracle = Self { avr };
        // The sound and device groups and the Bluetooth level are not in the default groups. A
        // receiver that is not on answers few queries: then they are asked without a wait.
        let extra = extra_asks(&oracle.avr.info());
        if oracle.main_on() {
            print_late(&ask_wait(&oracle.avr, extra, ANSWER_LIMIT).await?);
        } else {
            oracle.avr.telnet_ask(extra).await?;
        }
        Ok(oracle)
    }

    /// Read all values from the receiver again with [`Avr::telnet_refresh_wait`] and wait at most
    /// [`ANSWER_LIMIT`] for the answers, with the rule of [`ask_again`]. So the receiver is not
    /// busy with these answers when the next read starts. Besides the refresh, it asks
    /// [`extra_asks`]. Late queries are printed, see [`print_late`].
    pub async fn refresh(&self) -> Result<(), Fail> {
        let start = Instant::now();
        let wait = self
            .avr
            .telnet_refresh_wait(extra_asks(&self.avr.info()), ANSWER_LIMIT)
            .await?;
        print_late(&ask_again(&self.avr, wait, start, ANSWER_LIMIT).await?);
        Ok(())
    }

    /// The main zone is on, as the connection knows it.
    pub(crate) fn main_on(&self) -> bool {
        self.with_state(|state| state.zone(Zone::Main).power == Some(Power::On))
    }

    /// Ask again for the values that a speaker preset change changes: the receiver does not send
    /// them. It waits 1.5 s, then asks with [`wait_after_preset`], so the receiver answers again
    /// when this returns, or [`PRESET_QUIET`] is over.
    pub async fn ask_after_preset(&self) -> Result<(), Fail> {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        wait_after_preset(&self.avr).await
    }

    /// What the library says about a setting, from the values of the second connection.
    pub fn status(&self, feature: Feature) -> SettingStatus {
        self.avr.setting_status(feature)
    }

    /// See [`fresh_volume`].
    pub async fn fresh_volume(&self) -> Result<f64, Fail> {
        fresh_volume(&self.avr).await
    }

    /// The volume of the main zone that the connection has, on the scale of the Remote. It is not
    /// asked again: see [`Oracle::fresh_volume`].
    pub fn volume(&self) -> Option<f64> {
        self.with_state(remote_volume)
    }

    pub fn avr(&self) -> &Avr {
        &self.avr
    }

    pub fn state(&self) -> State {
        self.avr.snapshot()
    }

    /// Read the state now with `read`, without a copy of the state. The state is locked while
    /// `read` runs: keep it short and call no method of the receiver in it.
    pub fn with_state<T>(&self, read: impl FnOnce(&State) -> T) -> T {
        self.avr.with_state(read)
    }

    pub async fn close(&self) {
        self.avr.telnet_disconnect().await;
    }
}

/// Ask the receiver for the volume of the main zone with [`ask_fresh`]. The volume is on the scale
/// of the Remote (dB plus 80).
pub async fn fresh_volume(avr: &Avr) -> Result<f64, Fail> {
    let asks = [Ask::Query(Query::Volume)];
    ask_fresh(avr, &asks, VOLUME_ANSWER, remote_volume)
        .await?
        .ok_or_else(|| Fail::new("the receiver has no volume of the main zone"))
}

/// Ask the queries `asks`, wait at most `limit`, and read the answers from the state with `read`,
/// without a copy of the state. Error if a query was not answered: a value from before the
/// question is not used. The state is locked while `read` runs: keep it short and call no method
/// of the receiver in it.
pub async fn ask_fresh<T>(
    avr: &Avr,
    asks: &[Ask<'_>],
    limit: Duration,
    read: impl FnOnce(&State) -> T,
) -> Result<T, Fail> {
    let asked = ask_wait(avr, asks, limit).await?;
    if !asked.unanswered.is_empty() {
        return Err(Fail::new(format!(
            "the receiver did not answer {}",
            asked.unanswered.join(", ")
        )));
    }
    Ok(avr.with_state(read))
}

/// Read the default and automatic names of the sources and the input levels of the current
/// source from the web interface into the state of `avr`. Telnet gives only the names that the
/// user gave. Error if the names page or the levels page was not read now, so that no older value
/// is used.
pub async fn read_source_names(avr: &Avr) -> Result<(), Fail> {
    let details = avr.update_source_details().await?;
    if !details.names.is_read() {
        return Err(Fail::new(format!(
            "source names page not read: {:?}",
            details.names
        )));
    }
    if !details.levels.is_read() {
        return Err(Fail::new(format!(
            "input levels page not read: {:?}",
            details.levels
        )));
    }
    Ok(())
}

/// Print the queries of `asked` that are late, with [`no_answer`], as
/// [`restore::read`](crate::restore::read) prints them.
fn print_late(asked: &Asked) {
    if asked.late && !asked.unanswered.is_empty() {
        let late: Vec<&str> = asked.unanswered.iter().map(AsRef::as_ref).collect();
        crate::say(format_args!("      {}", no_answer(&late)));
    }
}

/// The queries that the second connection asks besides the default groups: the sound group, the
/// device group (for example the speaker preset and the dimmer), and the Bluetooth level, if the
/// receiver offers it (see [`Info::offers`]).
fn extra_asks(info: &Info) -> &'static [Ask<'static>] {
    const WITH_BLUETOOTH: &[Ask<'static>] = &[
        Ask::Group(QueryGroup::Sound),
        Ask::Group(QueryGroup::Device),
        Ask::Query(Query::BluetoothLevel),
    ];
    if info.offers(Query::BluetoothLevel) {
        WITH_BLUETOOTH
    } else {
        &WITH_BLUETOOTH[..2]
    }
}

/// The volume of the main zone on the scale of the Remote: dB plus 80.
fn remote_volume(state: &State) -> Option<f64> {
    state
        .zone(Zone::Main)
        .volume
        .map(|v| f64::from(v.db_above_min()))
}

fn on_off(value: Option<bool>) -> Option<String> {
    value.map(|on| if on { "ON" } else { "OFF" }.to_owned())
}

/// Dirac filters in the option order of the driver.
const DIRAC_FILTERS: [DiracFilter; 4] = [
    DiracFilter::Slot1,
    DiracFilter::Slot2,
    DiracFilter::Slot3,
    DiracFilter::Off,
];

/// The Dirac filter as the driver shows it: the name that the filter was saved with, else
/// `Slot 1` to `Slot 3` or `Off`. A label that two options share gets the slot label in
/// parentheses, for example `Cinema (Slot 2)`.
fn dirac_label(device: &DeviceState, filter: Option<DiracFilter>) -> Option<String> {
    let name = |i: usize| {
        device
            .dirac_slot(DIRAC_FILTERS[i])
            .and_then(|slot| slot.name.as_deref())
            .unwrap_or(DIRAC_FILTERS[i].label())
    };
    let i = DIRAC_FILTERS.iter().position(|f| Some(*f) == filter)?;
    let own = name(i);
    let shared = (0..DIRAC_FILTERS.len()).any(|j| j != i && name(j) == own);
    Some(if shared {
        format!("{own} ({})", DIRAC_FILTERS[i].label())
    } else {
        own.to_owned()
    })
}

/// The Dirac filter options as the driver shows them while `active` is the active filter, in slot
/// order: each slot with a filter or not known yet, and the active slot, then `Off`. See
/// [`dirac_label`].
pub fn dirac_options(device: &DeviceState, active: Option<DiracFilter>) -> Vec<String> {
    DIRAC_FILTERS
        .iter()
        .filter(|&&filter| {
            active == Some(filter) || device.dirac_slot(filter).is_none_or(DiracSlot::has_filter)
        })
        .filter_map(|&filter| dirac_label(device, Some(filter)))
        .collect()
}

fn label<T: Copy>(value: Option<T>, f: fn(T) -> &'static str) -> Option<String> {
    value.map(|v| f(v).to_owned())
}

/// The values that the entities must show. Keys are `select.<kind>` and `sensor.<kind>`. The
/// source entries are left out when two sources share a name.
pub fn expected(state: &State) -> Vec<Expected> {
    use denon_marantz::proto::{
        BluetoothOutputMode, DigitalCodec, DimmerMode, DynamicVolume, EcoMode, HdmiOutput, MultiEq,
        PictureMode, ReferenceLevelOffset, SpeakerPreset, Trigger, TunerBand,
    };
    let zone = state.zone(Zone::Main);
    let device = state.device();
    let sound = &device.sound_settings;
    // The name as the driver shows it, see `driver_name`. A source that is not in the list gets
    // its display name.
    let source_label = |source: &Source| {
        device
            .sources
            .get(source)
            .map_or_else(|| source.display_name(), driver_name)
            .to_owned()
    };
    // The driver adds the telnet name, else the display name (see `label_suffix`), to the name when
    // two shown sources share a name. Which sources the driver shows depends on its settings, so
    // the source is not compared when any two sources share a name.
    let shared = {
        let sources = device.sources.as_slice();
        let name = |i: usize| driver_name(&sources[i]);
        (0..sources.len()).any(|i| (i + 1..sources.len()).any(|j| name(i) == name(j)))
    };
    // The select and the sensor show the same name.
    let source = zone.source.as_ref().map(source_label);
    let dimmer = label(device.dimmer, DimmerMode::label);
    let eco = label(device.eco_mode, EcoMode::label);
    let monitor = label(device.video_settings.hdmi_output, HdmiOutput::label);
    let picture = label(device.picture_settings.mode, PictureMode::label);
    let codec = label(device.digital_codec, DigitalCodec::label);
    let dirac = dirac_label(device, device.dirac_filter);
    let db = zone.volume.map(|v| f64::from(v.db()));
    let absolute = remote_volume(state);
    let mut values = vec![
        ("select.dimmer", dimmer.clone()),
        ("select.eco_mode", eco.clone()),
        ("select.monitor_output", monitor.clone()),
        ("select.picture_mode", picture.clone()),
        ("select.digital_codec", codec.clone()),
        ("select.dirac_filter", dirac.clone()),
        (
            "select.reference_level_offset",
            label(device.reference_level_offset, ReferenceLevelOffset::label),
        ),
        (
            "select.dynamic_volume",
            label(device.dynamic_volume, DynamicVolume::label),
        ),
        (
            "select.speaker_preset",
            device.speaker_preset.map(|p| match p {
                SpeakerPreset::One => "1".to_owned(),
                _ => "2".to_owned(),
            }),
        ),
        ("sensor.dimmer", dimmer),
        ("sensor.eco_mode", eco),
        ("sensor.monitor_output", monitor),
        ("sensor.picture_mode", picture),
        ("sensor.digital_codec", codec),
        ("sensor.dirac_filter", dirac),
        (
            "sensor.mute",
            Some(
                if zone.muted == Some(true) {
                    "on"
                } else {
                    "off"
                }
                .to_owned(),
            ),
        ),
        ("sensor.volume_db", db.map(|d| format!("{d:.1}"))),
        ("select.multi_eq", label(device.multi_eq, MultiEq::label)),
        (
            "select.tuner_band",
            label(device.tuner.band, TunerBand::label),
        ),
        (
            "select.bluetooth_output",
            label(device.bluetooth_output, BluetoothOutputMode::label),
        ),
        ("switch.tone_control", on_off(device.tone_control)),
        ("switch.dynamic_eq", on_off(device.dynamic_eq)),
        ("switch.trigger_1", on_off(device.trigger(Trigger::One))),
        ("switch.trigger_2", on_off(device.trigger(Trigger::Two))),
        ("switch.trigger_3", on_off(device.trigger(Trigger::Three))),
        (
            "switch.bluetooth_transmitter",
            on_off(device.bluetooth_transmitter),
        ),
        ("switch.subwoofer", on_off(sound.subwoofer)),
        (
            "switch.subwoofer_level_adjust",
            on_off(sound.subwoofer_level_adjust),
        ),
        ("switch.cinema_eq", on_off(sound.cinema_eq)),
        (
            "switch.loudness_management",
            on_off(sound.loudness_management),
        ),
        (
            "switch.speaker_virtualizer",
            on_off(sound.speaker_virtualizer),
        ),
        ("switch.neural_x", on_off(sound.neural_x)),
        ("switch.center_spread", on_off(sound.center_spread)),
        ("switch.audyssey_lfc", on_off(device.lfc)),
        ("switch.graphic_eq", on_off(sound.graphic_eq)),
        ("switch.headphone_eq", on_off(sound.headphone_eq)),
        (
            "switch.dialog_level_adjust",
            on_off(sound.dialog_level_adjust),
        ),
        ("switch.front_height", on_off(sound.front_height)),
        (
            "switch.tactile_transducer",
            on_off(sound.tactile_transducer),
        ),
        (
            "switch.imax_subwoofer_mode",
            on_off(sound.imax_subwoofer_mode),
        ),
        ("number.bass", zone.bass.map(|l| l.db().to_string())),
        ("number.treble", zone.treble.map(|l| l.db().to_string())),
        (
            "sensor.volume_absolute",
            absolute.map(|d| format!("{d:.1}")),
        ),
        (
            "sensor.sleep_timer",
            Some(match zone.sleep {
                Some(Sleep::Minutes(m)) => m.to_string(),
                _ => "Off".to_owned(),
            }),
        ),
        ("sensor.all_zone_stereo", on_off(device.all_zone_stereo)),
        (
            "sensor.bluetooth_level",
            device.bluetooth_level_db().map(|db| db.to_string()),
        ),
        (
            "sensor.sound_mode_category",
            zone.sound_mode_category.map(|c| c.label().to_owned()),
        ),
    ];
    values.extend(signal_expected(state));
    if !shared {
        values.extend([
            ("select.input_source", source.clone()),
            ("sensor.input_source", source),
        ]);
    }
    values
}

/// The values of the signal sensors, the part of [`expected`] that the signal check reads on each
/// poll. Keys are `sensor.<kind>`.
pub fn signal_expected(state: &State) -> [Expected; 6] {
    let signal = &state.device().signal;
    let color = signal.video_color();
    let depth = signal.effective_pixel_depth();
    [
        // The color space with BT.2020, as the driver shows it.
        (
            "sensor.colorspace_input",
            color.input.map(|c| c.to_string()),
        ),
        (
            "sensor.colorspace_output",
            color.output.map(|c| c.to_string()),
        ),
        // The HDR format as the receiver reports it, for example `HDR10`. `---` is no value.
        ("sensor.hdr_input", signal.hdr.input.clone()),
        ("sensor.hdr_output", signal.hdr.output.clone()),
        (
            "sensor.pixel_depth_input",
            depth.input.map(|d| d.label().to_owned()),
        ),
        (
            "sensor.pixel_depth_output",
            depth.output.map(|d| d.label().to_owned()),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use denon_marantz::proto::telnet::Message;
    use denon_marantz::{Brand, DeviceFeature, DeviceFeatures};

    #[test]
    fn the_dirac_options_are_the_filled_slots_the_active_slot_and_off() {
        let mut device = DeviceState::default();
        assert_eq!(
            dirac_options(&device, None),
            ["Slot 1", "Slot 2", "Slot 3", "Off"],
            "slots not known yet"
        );
        for slot in &mut device.dirac_slots {
            slot.imported = Some(false);
        }
        assert_eq!(dirac_options(&device, Some(DiracFilter::Off)), ["Off"]);
        device.dirac_slots[1].imported = Some(true);
        device.dirac_slots[1].name = Some("Cinema".to_owned());
        assert_eq!(dirac_options(&device, None), ["Cinema", "Off"]);
        assert_eq!(
            dirac_options(&device, Some(DiracFilter::Slot3)),
            ["Cinema", "Slot 3", "Off"],
            "the active slot is shown"
        );
        assert_eq!(
            dirac_options(&device, Some(DiracFilter::Slot2)),
            ["Cinema", "Off"],
            "an active slot with a filter is shown once"
        );
        device.dirac_slots[0].imported = Some(true);
        device.dirac_slots[0].name = Some("Cinema".to_owned());
        assert_eq!(
            dirac_options(&device, None),
            ["Cinema (Slot 1)", "Cinema (Slot 2)", "Off"]
        );
        device.dirac_slots[0].imported = Some(false);
        assert_eq!(
            dirac_options(&device, None),
            ["Cinema (Slot 2)", "Off"],
            "a hidden slot with the same name"
        );
    }

    #[test]
    fn the_extra_asks_have_the_sound_and_device_groups_and_an_offered_bluetooth_level() {
        let features = DeviceFeatures::default();
        let infos = [
            crate::restore::test_info(Brand::Denon, "0301", Some(features)),
            crate::restore::test_info(
                Brand::Denon,
                "0301",
                Some(features.with(DeviceFeature::Bttx)),
            ),
        ];
        assert!(!infos[0].offers(Query::BluetoothLevel));
        assert!(infos[1].offers(Query::BluetoothLevel));
        for info in &infos {
            let asks = extra_asks(info);
            assert_eq!(asks[0], Ask::Group(QueryGroup::Sound));
            assert_eq!(asks[1], Ask::Group(QueryGroup::Device));
            let bluetooth = info.offers(Query::BluetoothLevel);
            assert_eq!(asks.contains(&Ask::Query(Query::BluetoothLevel)), bluetooth);
            assert_eq!(asks.len(), 2 + usize::from(bluetooth));
        }
    }

    fn state(lines: &[&str]) -> State {
        let mut state = State::new(true);
        for line in lines {
            let message = Message::parse(line).unwrap_or_else(|| panic!("not a message: {line}"));
            state.apply_message(&message);
        }
        state
    }

    fn dirac(lines: &[&str]) -> Option<String> {
        let state = state(lines);
        expected(&state)
            .into_iter()
            .find(|(name, _)| *name == "select.dirac_filter")
            .and_then(|(_, value)| value)
    }

    fn source(lines: &[&str]) -> Option<String> {
        let state = state(lines);
        expected(&state)
            .into_iter()
            .find(|(name, _)| *name == "select.input_source")
            .and_then(|(_, value)| value)
    }

    fn wait(unanswered: &[&'static str], timed_out: bool) -> AskWait {
        let mut wait = AskWait::default();
        wait.unanswered = unanswered.iter().map(|q| Cow::Borrowed(*q)).collect();
        wait.timed_out = timed_out;
        wait.waited = WAITED.to_vec();
        wait
    }

    const WAITED: [Cow<'static, str>; 2] = [Cow::Borrowed("MV?"), Cow::Borrowed("PSPAN ?")];

    #[test]
    fn a_silent_receiver_is_asked_again_until_the_limit() {
        let silent = wait(&["MV?", "PSPAN ?"], false);
        assert_eq!(ask_step(&silent, false), AskStep::Again);
        assert_eq!(ask_step(&silent, true), AskStep::Done { late: true });
    }

    #[test]
    fn queries_missed_while_others_were_answered_are_not_late() {
        for limit_reached in [false, true] {
            assert_eq!(
                ask_step(&wait(&["PSPAN ?"], false), limit_reached),
                AskStep::Done { late: false }
            );
            assert_eq!(
                ask_step(&wait(&[], false), limit_reached),
                AskStep::Done { late: false }
            );
        }
    }

    #[test]
    fn a_silent_digital_codec_query_does_not_count_as_an_answer() {
        let dc = Cow::Borrowed("DC?");
        // `MV?` got no answer, and the library leaves the silent `DC?` out of `unanswered`.
        let mut silent = wait(&["MV?"], false);
        silent.waited = vec![Cow::Borrowed("MV?"), dc.clone()];
        silent.quiet_missed = vec![dc.clone()];
        assert_eq!(ask_step(&silent, false), AskStep::Again);
        assert_eq!(ask_step(&silent, true), AskStep::Done { late: true });
        // Only `DC?` was asked: there is nothing to ask again.
        let mut only_dc = wait(&[], false);
        only_dc.waited = vec![dc.clone()];
        only_dc.quiet_missed = vec![dc];
        assert_eq!(ask_step(&only_dc, false), AskStep::Done { late: false });
    }

    #[test]
    fn unanswered_queries_at_the_library_limit_are_late() {
        assert_eq!(
            ask_step(&wait(&["PSPAN ?"], true), false),
            AskStep::Done { late: true }
        );
        assert_eq!(
            ask_step(&wait(&["MV?", "PSPAN ?"], true), false),
            AskStep::Done { late: true }
        );
    }

    #[test]
    fn nothing_to_wait_for_is_done_at_once() {
        assert_eq!(
            ask_step(&AskWait::default(), false),
            AskStep::Done { late: false }
        );
    }

    #[test]
    fn the_source_label_is_the_one_of_the_driver() {
        assert_eq!(
            Some("Blu-ray"),
            source(&["SSFUNBD Blu-ray", "SIBD"]).as_deref()
        );
        assert_eq!(
            Some("BD"),
            source(&["SSSODBD USE", "SIBD"]).as_deref(),
            "no name"
        );
        assert_eq!(
            Some(Source::MediaPlayer.display_name()),
            source(&["SIMPLAY"]).as_deref(),
            "not in the list"
        );
    }

    fn value(lines: &[&str], name: &str) -> Option<String> {
        expected(&state(lines))
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("no entry {name}"))
            .1
    }

    #[test]
    fn the_select_and_the_sensor_show_the_listed_name() {
        let radio = ["SSFUNIRADIO My Radio", "SIIRADIO"];
        assert_eq!(
            Some("My Radio"),
            value(&radio, "select.input_source").as_deref()
        );
        assert_eq!(
            Some("My Radio"),
            value(&radio, "sensor.input_source").as_deref()
        );
        // The second telnet name of internet radio is the same source.
        let irp = ["SSFUNIRADIO My Radio", "SIIRP"];
        assert_eq!(
            Some("My Radio"),
            value(&irp, "sensor.input_source").as_deref()
        );
        let listed = ["SSFUNBD Blu-ray", "SIBD"];
        assert_eq!(
            value(&listed, "select.input_source"),
            value(&listed, "sensor.input_source")
        );
        assert_eq!(None, value(&["PWON"], "sensor.input_source"));
    }

    #[test]
    fn the_source_is_not_compared_when_two_sources_share_a_name() {
        let has_source = |lines: &[&str]| {
            expected(&state(lines))
                .iter()
                .any(|(n, _)| n.ends_with(".input_source"))
        };
        assert!(!has_source(&["SSFUNBD Movies", "SSFUNDVD Movies", "SIBD"]));
        assert!(
            !has_source(&["SSFUNBD TV", "SSSODTV USE", "SIBD"]),
            "name and display name"
        );
        assert!(has_source(&["SSFUNBD Movies", "SSFUNDVD Disc", "SIBD"]));
        assert!(has_source(&["PWON"]));
    }

    #[test]
    fn the_hdr_format_is_shown_as_the_receiver_reports_it() {
        let hdr = ["SSINFSIGHDR IHDR10", "SSINFSIGHDR ODolby Vision"];
        assert_eq!(Some("HDR10"), value(&hdr, "sensor.hdr_input").as_deref());
        assert_eq!(
            Some("Dolby Vision"),
            value(&hdr, "sensor.hdr_output").as_deref()
        );
        let none = ["SSINFSIGHDR IHDR10", "SSINFSIGHDR I---"];
        assert_eq!(None, value(&none, "sensor.hdr_input"), "--- is no value");
        assert_eq!(None, value(&[], "sensor.hdr_output"));
    }

    #[test]
    fn the_signal_values_are_the_ones_of_all_values() {
        let state = state(&["SSINFSIGCOS 11", "SSINFSIGHDR IHDR10"]);
        let all = expected(&state);
        for entry in signal_expected(&state) {
            assert!(all.contains(&entry), "{entry:?}");
        }
    }

    #[test]
    fn the_volume_is_on_the_scale_of_the_remote() {
        assert_eq!(None, remote_volume(&state(&["PWON"])));
        assert_eq!(Some(45.0), remote_volume(&state(&["PWON", "MV45"])));
        assert_eq!(Some(35.5), remote_volume(&state(&["PWON", "MV355"])));
    }

    #[test]
    fn the_dirac_filter_is_shown_as_the_driver_shows_it() {
        assert_eq!(None, dirac(&["PWON"]));
        assert_eq!(Some("Off".to_owned()), dirac(&["PWON", "PSDIRAC OFF"]));
        assert_eq!(Some("Slot 2".to_owned()), dirac(&["PWON", "PSDIRAC 2"]));
        let named = ["PWON", "OPDLSSL3NAME Music", "PSDIRAC 3"];
        assert_eq!(Some("Music".to_owned()), dirac(&named));
        let same = [
            "PWON",
            "OPDLSSL1NAME Cinema",
            "OPDLSSL2NAME Cinema",
            "PSDIRAC 2",
        ];
        assert_eq!(Some("Cinema (Slot 2)".to_owned()), dirac(&same));
        let spaces = ["PWON", "OPDLSSL1NAME    ", "PSDIRAC 1"];
        assert_eq!(Some("Slot 1".to_owned()), dirac(&spaces));
        let padded = ["PWON", "OPDLSSL2NAME Dirac ART      ", "PSDIRAC 2"];
        assert_eq!(Some("Dirac ART".to_owned()), dirac(&padded));
        let off = ["PWON", "OPDLSSL1NAME Off"];
        assert_eq!(
            Some("Off (Slot 1)".to_owned()),
            dirac(&[&off[..], &["PSDIRAC 1"]].concat())
        );
        assert_eq!(
            Some("Off (Off)".to_owned()),
            dirac(&[&off[..], &["PSDIRAC OFF"]].concat())
        );
    }
}
