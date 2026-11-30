// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Typed calls of simple commands.

use super::Run;
use denon_marantz::Command;
use denon_marantz::proto::{
    AudioRestorer, AudysseyDsx, Auro3dMode, AuroMatic3dPreset, AutoStandby, BluetoothOutputMode,
    Channel, DacFilter, DialogEnhancerLevel, DigitalCodec, DimmerMode, DiracFilter, Drc,
    DynamicCompression, DynamicVolume, EcoMode, EffectSpeakerSelection, RemoteKey, Zone,
};

pub const TABLE: &[(&str, Run)] = &[
    call!("DIMMER_BRIGHT", |avr| avr
        .device()
        .set_dimmer(DimmerMode::Bright)),
    call!("DIMMER_DIM", |avr| avr.device().set_dimmer(DimmerMode::Dim)),
    call!("DIMMER_DARK", |avr| avr
        .device()
        .set_dimmer(DimmerMode::Dark)),
    call!("DIMMER_OFF", |avr| avr.device().set_dimmer(DimmerMode::Off)),
    call!("DIMMER_TOGGLE", |avr| avr.device().dimmer_next()),
    call!("ECO_ON", |avr| avr.device().set_eco_mode(EcoMode::On)),
    call!("ECO_AUTO", |avr| avr.device().set_eco_mode(EcoMode::Auto)),
    call!("ECO_OFF", |avr| avr.device().set_eco_mode(EcoMode::Off)),
    call!("ALL_ZONE_STEREO_OFF", |avr| avr
        .send(Zone::Main, Command::AllZoneStereo(false))),
    call!("ALL_ZONE_STEREO_ON", |avr| avr
        .send(Zone::Main, Command::AllZoneStereo(true))),
    call!("AUDIO_RESTORER_HIGH", |avr| avr
        .sound()
        .set_audio_restorer(AudioRestorer::High)),
    call!("AUDIO_RESTORER_LOW", |avr| avr
        .sound()
        .set_audio_restorer(AudioRestorer::Low)),
    call!("AUDIO_RESTORER_MEDIUM", |avr| avr
        .sound()
        .set_audio_restorer(AudioRestorer::Medium)),
    call!("AUDIO_RESTORER_OFF", |avr| avr
        .sound()
        .set_audio_restorer(AudioRestorer::Off)),
    call!("AUDYSSEY_LFC", |avr| avr.audyssey().set_lfc(true)),
    call!("AUDYSSEY_LFC_OFF", |avr| avr.audyssey().set_lfc(false)),
    call!("AUROMATIC_3D_PRESET_LARGE", |avr| avr
        .sound()
        .set_auro_matic_preset(AuroMatic3dPreset::Large)),
    call!("AUROMATIC_3D_PRESET_MEDIUM", |avr| avr
        .sound()
        .set_auro_matic_preset(AuroMatic3dPreset::Medium)),
    call!("AUROMATIC_3D_PRESET_MOVIE", |avr| avr
        .sound()
        .set_auro_matic_preset(AuroMatic3dPreset::Movie)),
    call!("AUROMATIC_3D_PRESET_SMALL", |avr| avr
        .sound()
        .set_auro_matic_preset(AuroMatic3dPreset::Small)),
    call!("AUROMATIC_3D_PRESET_SPEECH", |avr| avr
        .sound()
        .set_auro_matic_preset(AuroMatic3dPreset::Speech)),
    call!("AUROMATIC_3D_STRENGTH_DOWN", |avr| avr
        .sound()
        .auro_matic_strength_down()),
    call!("AUROMATIC_3D_STRENGTH_UP", |avr| avr
        .sound()
        .auro_matic_strength_up()),
    call!("AURO_3D_MODE_CHANNEL_EXPANSION", |avr| avr
        .sound()
        .set_auro_3d_mode(Auro3dMode::ChannelExpansion)),
    call!("AURO_3D_MODE_DIRECT", |avr| avr
        .sound()
        .set_auro_3d_mode(Auro3dMode::Direct)),
    call!("AUTO_LIP_SYNC_OFF", |avr| avr
        .send(Zone::Main, Command::AutoLipSync(false))),
    call!("AUTO_LIP_SYNC_ON", |avr| avr
        .send(Zone::Main, Command::AutoLipSync(true))),
    call!("AUTO_STANDBY_15MIN", |avr| async move {
        avr.zone(Zone::Main)?
            .set_auto_standby(AutoStandby::Minutes15)
            .await
    }),
    call!("AUTO_STANDBY_30MIN", |avr| async move {
        avr.zone(Zone::Main)?
            .set_auto_standby(AutoStandby::Minutes30)
            .await
    }),
    call!("AUTO_STANDBY_60MIN", |avr| async move {
        avr.zone(Zone::Main)?
            .set_auto_standby(AutoStandby::Minutes60)
            .await
    }),
    call!("AUTO_STANDBY_OFF", |avr| async move {
        avr.zone(Zone::Main)?
            .set_auto_standby(AutoStandby::Off)
            .await
    }),
    call!("BACK_DOLBY_LEFT_DOWN", |avr| avr
        .sound()
        .channel_volume_down(Channel::BackDolbyLeft)),
    call!("BACK_DOLBY_LEFT_UP", |avr| avr
        .sound()
        .channel_volume_up(Channel::BackDolbyLeft)),
    call!("BACK_DOLBY_RIGHT_DOWN", |avr| avr
        .sound()
        .channel_volume_down(Channel::BackDolbyRight)),
    call!("BACK_DOLBY_RIGHT_UP", |avr| avr
        .sound()
        .channel_volume_up(Channel::BackDolbyRight)),
    call!("BASS_DOWN", |avr| avr.tone().bass_down()),
    call!("BASS_SYNC_DOWN", |avr| avr.sound().bass_sync_down()),
    call!("BASS_SYNC_UP", |avr| avr.sound().bass_sync_up()),
    call!("BASS_UP", |avr| avr.tone().bass_up()),
    call!("BT_LEVEL_DOWN", |avr| avr.device().bluetooth_level_down()),
    call!("BT_LEVEL_UP", |avr| avr.device().bluetooth_level_up()),
    call!("BT_OUTPUT_MODE_BT_ONLY", |avr| avr
        .device()
        .set_bluetooth_output(BluetoothOutputMode::BluetoothOnly)),
    call!("BT_OUTPUT_MODE_BT_SPEAKER", |avr| avr
        .device()
        .set_bluetooth_output(
            BluetoothOutputMode::BluetoothAndSpeakers
        )),
    call!("BT_TRANSMITTER_OFF", |avr| avr
        .device()
        .set_bluetooth_transmitter(false)),
    call!("BT_TRANSMITTER_ON", |avr| avr
        .device()
        .set_bluetooth_transmitter(true)),
    call!("CENTER_DOWN", |avr| avr
        .sound()
        .channel_volume_down(Channel::Center)),
    call!("CENTER_HEIGHT_DOWN", |avr| avr
        .sound()
        .channel_volume_down(Channel::CenterHeight)),
    call!("CENTER_HEIGHT_UP", |avr| avr
        .sound()
        .channel_volume_up(Channel::CenterHeight)),
    call!("CENTER_SPREAD_OFF", |avr| avr
        .sound()
        .set_center_spread(false)),
    call!("CENTER_SPREAD_ON", |avr| avr
        .sound()
        .set_center_spread(true)),
    call!("CENTER_UP", |avr| avr
        .sound()
        .channel_volume_up(Channel::Center)),
    call!("CENTER_WIDTH_DOWN", |avr| avr.sound().center_width_down()),
    call!("CENTER_WIDTH_UP", |avr| avr.sound().center_width_up()),
    call!("CHANNEL_LEVEL_ADJUST_MENU", |avr| avr
        .device()
        .channel_level_menu()),
    call!("CHANNEL_VOLUMES_RESET", |avr| avr
        .sound()
        .reset_channel_volumes()),
    call!("CINEMA_EQ_OFF", |avr| avr.sound().set_cinema_eq(false)),
    call!("CINEMA_EQ_ON", |avr| avr.sound().set_cinema_eq(true)),
    call!("CONTAINMENT_AMOUNT_DOWN", |avr| avr
        .audyssey()
        .containment_amount_down()),
    call!("CONTAINMENT_AMOUNT_UP", |avr| avr
        .audyssey()
        .containment_amount_up()),
    call!("DAC_FILTER_MODE_1", |avr| avr
        .sound()
        .set_dac_filter(DacFilter::Mode1)),
    call!("DAC_FILTER_MODE_2", |avr| avr
        .sound()
        .set_dac_filter(DacFilter::Mode2)),
    call!("DELAY_DOWN", |avr| avr.sound().audio_delay_down()),
    call!("DELAY_TIME_DOWN", |avr| avr.sound().delay_time_down()),
    call!("DELAY_TIME_UP", |avr| avr.sound().delay_time_up()),
    call!("DELAY_UP", |avr| avr.sound().audio_delay_up()),
    call!("DIALOG_CONTROL_DOWN", |avr| avr
        .sound()
        .dialog_control_down()),
    call!("DIALOG_CONTROL_UP", |avr| avr.sound().dialog_control_up()),
    call!("DIALOG_ENHANCER_HIGH", |avr| avr
        .sound()
        .set_dialog_enhancer(DialogEnhancerLevel::High)),
    call!("DIALOG_ENHANCER_LOW", |avr| avr
        .sound()
        .set_dialog_enhancer(DialogEnhancerLevel::Low)),
    call!("DIALOG_ENHANCER_MEDIUM", |avr| avr
        .sound()
        .set_dialog_enhancer(DialogEnhancerLevel::Medium)),
    call!("DIALOG_ENHANCER_OFF", |avr| avr
        .sound()
        .set_dialog_enhancer(DialogEnhancerLevel::Off)),
    call!("DIGITAL_INPUT_AUTO", |avr| avr
        .device()
        .set_digital_codec(DigitalCodec::Auto)),
    call!("DIGITAL_INPUT_DTS", |avr| avr
        .device()
        .set_digital_codec(DigitalCodec::Dts)),
    call!("DIGITAL_INPUT_PCM", |avr| avr
        .device()
        .set_digital_codec(DigitalCodec::Pcm)),
    call!("DIMENSION_DOWN", |avr| avr.sound().dimension_down()),
    call!("DIMENSION_UP", |avr| avr.sound().dimension_up()),
    call!("DIRAC_LIVE_FILTER_OFF", |avr| async move {
        avr.dirac()?.set_filter(DiracFilter::Off).await
    }),
    call!("DIRAC_LIVE_FILTER_SLOT1", |avr| async move {
        avr.dirac()?.set_filter(DiracFilter::Slot1).await
    }),
    call!("DIRAC_LIVE_FILTER_SLOT2", |avr| async move {
        avr.dirac()?.set_filter(DiracFilter::Slot2).await
    }),
    call!("DIRAC_LIVE_FILTER_SLOT3", |avr| async move {
        avr.dirac()?.set_filter(DiracFilter::Slot3).await
    }),
    call!("DISABLE_TONE_CONTROL", |avr| avr.tone().set_enabled(false)),
    call!("DRC_AUTO", |avr| avr.sound().set_drc(Drc::Auto)),
    call!("DRC_HI", |avr| avr.sound().set_drc(Drc::High)),
    call!("DRC_LOW", |avr| avr.sound().set_drc(Drc::Low)),
    call!("DRC_MID", |avr| avr.sound().set_drc(Drc::Mid)),
    call!("DRC_OFF", |avr| avr.sound().set_drc(Drc::Off)),
    call!("DYNAMIC_EQ_OFF", |avr| avr.audyssey().set_dynamic_eq(false)),
    call!("DYNAMIC_EQ_ON", |avr| avr.audyssey().set_dynamic_eq(true)),
    call!("DYNAMIC_VOLUME_HEAVY", |avr| avr
        .audyssey()
        .set_dynamic_volume(DynamicVolume::Heavy)),
    call!("DYNAMIC_VOLUME_LIGHT", |avr| avr
        .audyssey()
        .set_dynamic_volume(DynamicVolume::Light)),
    call!("DYNAMIC_VOLUME_MEDIUM", |avr| avr
        .audyssey()
        .set_dynamic_volume(DynamicVolume::Medium)),
    call!("DYNAMIC_VOLUME_OFF", |avr| avr
        .audyssey()
        .set_dynamic_volume(DynamicVolume::Off)),
    call!("EFFECT_SPEAKER_SELECTION_FLOOR", |avr| avr
        .sound()
        .set_effect_speakers(EffectSpeakerSelection::Floor)),
    call!("EFFECT_SPEAKER_SELECTION_FRONT", |avr| avr
        .sound()
        .set_effect_speakers(EffectSpeakerSelection::Front)),
    call!("EFFECT_SPEAKER_SELECTION_FRONT_HEIGHT", |avr| avr
        .sound()
        .set_effect_speakers(EffectSpeakerSelection::FrontHeight)),
    call!("EFFECT_SPEAKER_SELECTION_FRONT_HEIGHT_WIDE", |avr| avr
        .sound()
        .set_effect_speakers(
            EffectSpeakerSelection::FrontHeightAndWide
        )),
    call!("EFFECT_SPEAKER_SELECTION_FRONT_WIDE", |avr| avr
        .sound()
        .set_effect_speakers(EffectSpeakerSelection::FrontWide)),
    call!("EFFECT_SPEAKER_SELECTION_HEIGHT_FLOOR", |avr| avr
        .sound()
        .set_effect_speakers(EffectSpeakerSelection::HeightAndFloor)),
    call!("EFFECT_SPEAKER_SELECTION_SURROUND_BACK", |avr| avr
        .sound()
        .set_effect_speakers(EffectSpeakerSelection::SurroundBack)),
    call!("AUDYSSEY_DSX_OFF", |avr| avr
        .sound()
        .set_audyssey_dsx(AudysseyDsx::Off)),
    call!("AUDYSSEY_DSX_HEIGHT", |avr| avr
        .sound()
        .set_audyssey_dsx(AudysseyDsx::Height)),
    call!("AUDYSSEY_DSX_WIDE", |avr| avr
        .sound()
        .set_audyssey_dsx(AudysseyDsx::Wide)),
    call!("AUDYSSEY_DSX_HEIGHT_WIDE", |avr| avr
        .sound()
        .set_audyssey_dsx(AudysseyDsx::HeightAndWide)),
    call!("AUTO_FLAG_DETECT_ON", |avr| avr
        .sound()
        .set_auto_flag_detect(true)),
    call!("AUTO_FLAG_DETECT_OFF", |avr| avr
        .sound()
        .set_auto_flag_detect(false)),
    call!("DIALOG_LEVEL_ADJUST_ON", |avr| avr
        .sound()
        .set_dialog_level_adjust(true)),
    call!("DIALOG_LEVEL_ADJUST_OFF", |avr| avr
        .sound()
        .set_dialog_level_adjust(false)),
    call!("DIALOG_LEVEL_DOWN", |avr| avr.sound().dialog_level_down()),
    call!("DIALOG_LEVEL_UP", |avr| avr.sound().dialog_level_up()),
    call!("DOLBY_ATMOS_TOGGLE", |avr| avr
        .zone(Zone::Main)?
        .press(RemoteKey::DolbyAtmosToggle)),
    call!("DYNAMIC_COMPRESSION_OFF", |avr| avr
        .sound()
        .set_dynamic_compression(DynamicCompression::Off)),
    call!("DYNAMIC_COMPRESSION_LOW", |avr| avr
        .sound()
        .set_dynamic_compression(DynamicCompression::Low)),
    call!("DYNAMIC_COMPRESSION_MID", |avr| avr
        .sound()
        .set_dynamic_compression(DynamicCompression::Mid)),
    call!("DYNAMIC_COMPRESSION_HIGH", |avr| avr
        .sound()
        .set_dynamic_compression(DynamicCompression::High)),
    call!("EFFECT_SPEAKER_SELECTION_OFF", |avr| avr
        .sound()
        .set_effect_speakers(EffectSpeakerSelection::Off)),
];
