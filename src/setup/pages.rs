// Copyright (c) 2026 Henrik Widlund
// Copyright (c) 2023 Unfolded Circle ApS, Markus Zehnder <markus.z@unfoldedcircle.com>
// SPDX-License-Identifier: MPL-2.0

//! The own pages of the setup flow and the options of a receiver. The field ids are what the
//! flow reads from the answers. Most labels are the ones of the Python integration.

use super::network::Found;
use crate::config_store::{
    DEFAULT_SIGNAL_SECS, DeviceConfig, Feature, MIN_SIGNAL_SECS, VolumeStep,
};
use ucr_integration::setup::{Confirmation, Field, Form, InputValues};

/// Highest time between signal reads in seconds.
pub const MAX_SIGNAL_POLL_SECS: u16 = 3600;

/// Ids of the items of the volume step field.
pub const VOLUME_STEP_HALF: &str = "0.5";
pub const VOLUME_STEP_ONE: &str = "1";

/// The field of the configure page that asks for a new probe.
pub const PROBE_AGAIN: &str = "probe_again";
/// The field of the configure page with the address.
pub const ADDRESS: &str = "address";
/// The field of the turn-on page that skips the probe.
pub const SKIP: &str = "skip";

/// First paragraph of the note at the end of the option fields.
macro_rules! telnet_note {
    () => {
        "Using Telnet provides realtime updates for many values but older models allow a single connection only."
    };
}
#[cfg(test)]
pub(crate) use telnet_note;

/// How long the probe takes, for the setup pages.
macro_rules! probe_time {
    () => {
        "takes about 20 seconds, sometimes longer"
    };
}
#[cfg(test)]
pub(crate) use probe_time;

/// Note that the probe needs the main zone on, for the notes before a probe.
macro_rules! main_zone_note {
    () => {
        "The main zone must be on for this. If it is off, the setup asks you to turn the receiver on."
    };
}
#[cfg(test)]
pub(crate) use main_zone_note;

/// Note of a page that a probe follows when telnet is chosen.
pub const PROBE_NOTE: &str = concat!(
    telnet_note!(),
    "\n\nWith Telnet, the next step asks the receiver which settings it has. ",
    main_zone_note!(),
    " The check ",
    probe_time!(),
    ". Please wait and do not close the setup."
);

/// Note of the configure page, where a probe follows only with telnet and `probe_again`.
pub const PROBE_AGAIN_NOTE: &str = concat!(
    telnet_note!(),
    "\n\nWith Telnet and the check box above, the next step asks the receiver again which settings it has. ",
    main_zone_note!(),
    " The check ",
    probe_time!(),
    ". Please wait and do not close the setup."
);

/// Options of a receiver on the setup pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one option of the setup page"
)]
pub struct Options {
    pub show_all_inputs: bool,
    pub is_denon: bool,
    pub use_telnet: bool,
    pub is_dirac_supported: bool,
    pub has_tuner: bool,
    /// The setup could not find out if the receiver has a tuner: the field asks the user.
    pub tuner_unknown: bool,
    pub signal_poll_secs: u16,
    pub volume_step: VolumeStep,
    /// Show the signal field. Without the check of the library it applies only to the reads over
    /// HTTP (HTTP mode, and telnet mode while telnet is down), which are in steps of 10 s.
    pub signal_check: bool,
}

impl Options {
    /// The options of a configured receiver.
    pub fn of(cfg: &DeviceConfig) -> Self {
        Self {
            show_all_inputs: cfg.show_all_inputs,
            is_denon: cfg.is_denon,
            use_telnet: cfg.use_telnet,
            is_dirac_supported: cfg.has_dirac(),
            has_tuner: cfg.offers(Feature::Tuner),
            tuner_unknown: cfg.tuner.is_none() && cfg.has_tuner.is_none(),
            // A value from a backup or a changed file can be above the field limit.
            signal_poll_secs: cfg.signal_secs().min(MAX_SIGNAL_POLL_SECS),
            volume_step: cfg.volume_step,
            signal_check: cfg.has_signal_check(),
        }
    }

    /// The defaults of a found receiver.
    pub const fn for_found(found: &Found) -> Self {
        Self {
            show_all_inputs: false,
            is_denon: found.is_denon,
            use_telnet: true,
            is_dirac_supported: found.is_dirac_supported,
            has_tuner: !matches!(found.has_tuner, Some(false)),
            tuner_unknown: found.has_tuner.is_none(),
            signal_poll_secs: DEFAULT_SIGNAL_SECS,
            volume_step: VolumeStep::Half,
            signal_check: found.signal_check,
        }
    }

    /// Read the option fields of a page. A missing field keeps the value of `self`.
    pub fn read(mut self, values: &InputValues) -> Result<Self, String> {
        if let Some(v) = values.get("show_all_inputs") {
            self.show_all_inputs = v == "true";
        }
        if let Some(m) = values.get("manufacturer") {
            self.is_denon = m.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("denon"));
        }
        if let Some(mode) = values.get("connection_mode") {
            self.use_telnet = mode == "use_telnet";
        }
        if let Some(v) = values.get("is_dirac_supported") {
            self.is_dirac_supported = v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = values.get("has_tuner") {
            self.has_tuner = v.eq_ignore_ascii_case("true");
        }
        if let Some(step) = values.get("volume_step") {
            self.volume_step = if step == VOLUME_STEP_ONE {
                VolumeStep::One
            } else {
                VolumeStep::Half
            };
        }
        if let Some(secs) = values.get("signal_poll_secs") {
            let secs = secs.trim();
            self.signal_poll_secs = if secs.is_empty() {
                DEFAULT_SIGNAL_SECS
            } else {
                secs.parse()
                    .ok()
                    .filter(|s| *s == 0 || (MIN_SIGNAL_SECS..=MAX_SIGNAL_POLL_SECS).contains(s))
                    .ok_or_else(|| {
                        format!(
                            "The signal check time must be 0 or from {MIN_SIGNAL_SECS} to {MAX_SIGNAL_POLL_SECS}"
                        )
                    })?
            };
        }
        Ok(self)
    }

    /// Set the options in `cfg`. The address stays.
    pub const fn apply(self, cfg: &mut DeviceConfig) {
        cfg.show_all_inputs = self.show_all_inputs;
        cfg.is_denon = self.is_denon;
        cfg.use_telnet = self.use_telnet;
        cfg.is_dirac_supported = Some(self.is_dirac_supported);
        cfg.tuner = Some(self.has_tuner);
        cfg.signal_poll_secs = Some(self.signal_poll_secs);
        cfg.volume_step = self.volume_step;
    }

    /// `form` with the option fields. `extra` comes before the note, `note` is the last field.
    fn fields(self, mut form: Form, extra: Option<Field>, note: &'static str) -> Form {
        let yes_no = |value: bool| if value { "True" } else { "False" };
        let tuner_label = if self.tuner_unknown {
            "Receiver has an AM/FM tuner (the driver was unable to determine this capability)"
        } else {
            "Receiver has an AM/FM tuner"
        };
        form = form
            .field(Field::checkbox(
                "show_all_inputs",
                "Show all sources",
                self.show_all_inputs,
            ))
            .field(
                Field::dropdown(
                    "manufacturer",
                    "Select manufacturer",
                    [("denon", "Denon"), ("marantz", "Marantz")],
                )
                .selected(if self.is_denon { "denon" } else { "marantz" }),
            )
            .field(
                Field::dropdown(
                    "connection_mode",
                    "Connection mode",
                    [
                        ("use_telnet", "Use Telnet connection"),
                        ("use_http", "Use HTTP connection"),
                    ],
                )
                .selected(if self.use_telnet {
                    "use_telnet"
                } else {
                    "use_http"
                }),
            )
            .field(
                Field::dropdown(
                    "is_dirac_supported",
                    "Device supports Dirac",
                    [("True", "Yes"), ("False", "No")],
                )
                .selected(yes_no(self.is_dirac_supported)),
            )
            .field(
                Field::dropdown("has_tuner", tuner_label, [("True", "Yes"), ("False", "No")])
                    .selected(yes_no(self.has_tuner)),
            )
            .field(
                Field::dropdown(
                    "volume_step",
                    "Volume step of the volume up and down commands",
                    [(VOLUME_STEP_HALF, "0.5 dB"), (VOLUME_STEP_ONE, "1 dB")],
                )
                .selected(match self.volume_step {
                    VolumeStep::Half => VOLUME_STEP_HALF,
                    VolumeStep::One => VOLUME_STEP_ONE,
                }),
            );
        // Without the check of the library, the field would apply only to the reads over HTTP.
        if self.signal_check {
            form = form.field(
                Field::number(
                    "signal_poll_secs",
                    "Check the signal info every N seconds (0: off, else 3 or more). Over HTTP (without Telnet or while it is down): rounded up to steps of 10 s; without Telnet 0 reads only the main signal values, not the signal web pages",
                    self.signal_poll_secs,
                )
                .min(0)
                .max(MAX_SIGNAL_POLL_SECS)
                .steps(1)
                .decimals(0)
                .unit("s"),
            );
        }
        if let Some(extra) = extra {
            form = form.field(extra);
        }
        form.field(Field::label("info", "Please note:", note))
    }
}

/// The options of a new receiver, with the defaults of the found receiver.
pub fn options(found: &Found, options: Options) -> Form {
    let form = Form::new(format!("Options for {}", found.label())).id("options");
    options.fields(form, None, PROBE_NOTE)
}

/// The options of a configured receiver. The address only in the advanced setup (`expert`).
pub fn configure(cfg: &DeviceConfig, options: Options, expert: bool) -> Form {
    let mut form = Form::new(format!("Configure {}", cfg.name)).id("configure");
    if expert {
        form = form.field(
            Field::text(
                ADDRESS,
                "IP address or hostname (leave unchanged to keep it)",
            )
            .value(cfg.shown_address()),
        );
    }
    let probe_again = Field::checkbox(
        PROBE_AGAIN,
        "Check again which settings the receiver has (needs Telnet and the receiver on)",
        false,
    );
    options.fields(form, Some(probe_again), PROBE_AGAIN_NOTE)
}

/// The page while the setup asks the receiver.
pub fn asking() -> Confirmation {
    Confirmation::new("Asking the receiver…").id("asking")
}

/// The page while the setup asks the receiver which settings it has: it says how long it takes.
pub fn probing() -> Confirmation {
    let text = concat!(
        "The check ",
        probe_time!(),
        ". Please wait. Cancel ends the setup."
    );
    Confirmation::new("Asking the receiver…")
        .id("probing")
        .message(text)
}

/// The page that asks to turn on the receiver `name` for the probe.
pub fn turn_on(name: &str) -> Form {
    let text = format!(
        "The main zone of {name} is off. The setup asks the receiver which settings it has, and the main zone must be on for this. The integration does not turn the receiver on.\n\nTurn the receiver on, then click _Next_. The check {}. Please wait and do not close the setup.\n\nOr skip this check. If a check is due, the integration makes it later by itself when the main zone is on.",
        probe_time!()
    );
    Form::new("Turn on the receiver")
        .id("turn_on")
        .field(Field::label("info", "", text))
        .field(Field::checkbox(SKIP, "Skip the check", false))
}
