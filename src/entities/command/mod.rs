// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! Entity commands as the library parses them, and their parse to an operation of the device
//! actor. A command that the parse refuses does not reach the actor.

use crate::entities::number::{self, NumberOp};
use crate::entities::remote::{self, PressAndHold, RemoteRun};
use crate::entities::select::{self, SelectOp};
use crate::entities::switch::{self, SwitchOp};
use crate::entities::{
    EntityKind, NumberKind, SelectKind, SwitchKind, media_player, simple_commands,
};
use crate::errors::ServiceError;
use crate::logging::{REMOTE_TEXT_CHARS, RemoteError, RemoteText, cut};
use log::{debug, info, warn};
use std::borrow::Cow;
use ucr_integration::entity as lib;

/// A library command of an entity whose commands go to the device actor. Sensors have no
/// commands.
#[derive(Debug, Clone)]
pub enum EntityCommand {
    /// A command of the media player entity.
    MediaPlayer(lib::MediaPlayerCommand),
    /// A command of the remote entity.
    Remote(lib::RemoteCommand),
    /// A command of a remote entity with the press-and-hold feature: a hold, a release and a stop
    /// go to [`remote::parse_held`], each other command as [`Self::Remote`].
    PressAndHold(lib::RemoteCommand),
    /// A command of the select entity of this kind.
    Select(SelectKind, lib::SelectCommand),
    /// A command of the switch entity of this kind.
    Switch(SwitchKind, lib::SwitchCommand),
    /// A command of the number entity of this kind.
    Number(NumberKind, lib::NumberCommand),
}

/// What the device actor does for an entity command.
#[derive(Debug, Clone)]
pub enum DeviceOp {
    /// The actions of a media player or remote command. A media player command is a run of one
    /// action.
    Run(RemoteRun),
    /// A command of a select entity.
    Select(SelectOp),
    /// A command of a switch entity.
    Switch(SwitchOp),
    /// A command of a number entity.
    Number(NumberOp),
    /// The release of a held button or a stop of the remote entity: end the repeat of a hold and
    /// the remote runs that run or wait. Always answered OK.
    EndRuns,
}

impl EntityCommand {
    /// The command `cmd_id` of the Integration API with `params` for the entity `kind`, as the
    /// library reads it. A sensor has no commands: its commands are not supported. For tests:
    /// the live path is the library.
    #[cfg(test)]
    pub fn from_api(
        kind: EntityKind,
        cmd_id: &str,
        params: serde_json::Map<String, serde_json::Value>,
    ) -> Result<Self, ServiceError> {
        use ucr_integration::entity::EntityKind as _;
        let command = match kind {
            EntityKind::MediaPlayer => {
                lib::MediaPlayer::parse_command(cmd_id, params).map(Self::MediaPlayer)
            }
            EntityKind::Remote => lib::Remote::parse_command(cmd_id, params).map(Self::Remote),
            EntityKind::Select(kind) => {
                lib::Select::parse_command(cmd_id, params).map(|c| Self::Select(kind, c))
            }
            EntityKind::Switch(kind) => {
                lib::Switch::parse_command(cmd_id, params).map(|c| Self::Switch(kind, c))
            }
            EntityKind::Number(kind) => {
                lib::Number::parse_command(cmd_id, params).map(|c| Self::Number(kind, c))
            }
            EntityKind::Sensor(_) => {
                let text = format!("unknown command: {}", RemoteText(cmd_id));
                return Err(ServiceError::NotSupported(text));
            }
        };
        command.map_err(ServiceError::from)
    }

    /// The entity kind of the command.
    pub const fn kind(&self) -> EntityKind {
        match self {
            Self::MediaPlayer(_) => EntityKind::MediaPlayer,
            Self::Remote(_) | Self::PressAndHold(_) => EntityKind::Remote,
            Self::Select(kind, _) => EntityKind::Select(*kind),
            Self::Switch(kind, _) => EntityKind::Switch(*kind),
            Self::Number(kind, _) => EntityKind::Number(*kind),
        }
    }

    /// The name for the log and the parse of the command. It needs no receiver.
    ///
    /// The name is the text of a simple media player command and the command of a remote
    /// `send_cmd` or hold (see [`text_name`]), else the name that the parse of the entity gives.
    pub fn parse(self) -> (Cow<'static, str>, Result<DeviceOp, ServiceError>) {
        let text = match &self {
            Self::MediaPlayer(lib::MediaPlayerCommand::Simple(text))
            | Self::Remote(lib::RemoteCommand::Send { command: text, .. })
            | Self::PressAndHold(
                lib::RemoteCommand::Send { command: text, .. }
                | lib::RemoteCommand::Hold { command: text, .. },
            ) => Some(text_name(text)),
            _ => None,
        };
        let (name, op) = match self {
            Self::MediaPlayer(cmd) => {
                let (name, action) = media_player::parse(cmd);
                (name, action.map(|a| DeviceOp::Run(RemoteRun::once(a))))
            }
            Self::Remote(cmd) => {
                let (name, run) = remote::parse(cmd);
                (Cow::Borrowed(name), run.map(DeviceOp::Run))
            }
            Self::PressAndHold(cmd) => {
                let (name, op) = match remote::parse_held(cmd) {
                    Ok((name, held)) => (
                        name,
                        held.map(|held| match held {
                            PressAndHold::Hold(run) => DeviceOp::Run(run),
                            PressAndHold::Release | PressAndHold::Stop => DeviceOp::EndRuns,
                        }),
                    ),
                    Err(cmd) => {
                        let (name, run) = remote::parse(cmd);
                        (name, run.map(DeviceOp::Run))
                    }
                };
                (Cow::Borrowed(name), op)
            }
            Self::Select(_, cmd) => {
                let (name, op) = select::parse(cmd);
                (Cow::Borrowed(name), op.map(DeviceOp::Select))
            }
            Self::Switch(_, cmd) => {
                let (name, op) = switch::parse(cmd);
                (Cow::Borrowed(name), op.map(DeviceOp::Switch))
            }
            Self::Number(_, cmd) => {
                let (name, op) = number::parse(cmd);
                (Cow::Borrowed(name), op.map(DeviceOp::Number))
            }
        };
        (text.unwrap_or(name), op)
    }
}

/// The log name of text that the Remote sent. A command of the table and a command id of the API
/// give their static name, so that most commands need no copy. Other text is copied. Text longer
/// than [`MAX_RAW_LEN`](media_player::MAX_RAW_LEN) is cut to what [`RemoteText`] writes, so that
/// the log line stays the same.
pub(crate) fn text_name(text: &str) -> Cow<'static, str> {
    use strum::VariantNames;
    if let Some(entry) = simple_commands::get(text) {
        return Cow::Borrowed(entry.name);
    }
    uc_api::MediaPlayerCommand::VARIANTS
        .iter()
        .chain(uc_api::intg::IntgRemoteCommand::VARIANTS)
        .find(|name| **name == text)
        .map_or_else(
            || {
                let kept = if text.len() <= media_player::MAX_RAW_LEN {
                    text
                } else {
                    // One more character than the log writes keeps the mark of the cut.
                    cut(text, REMOTE_TEXT_CHARS + 1)
                };
                Cow::Owned(kept.to_owned())
            },
            |name| Cow::Borrowed(*name),
        )
}

/// Log a command that the parse refused, as the actor logs its errors: at debug when the receiver
/// has no command for it, at info for another refusal, else as a warning. `name` comes from the
/// Remote.
pub fn log_refused(name: &str, entity_id: &str, e: &ServiceError) {
    let name = RemoteText(name);
    match e {
        ServiceError::Blocked(reason) => {
            debug!("{name} for {entity_id} ignored: {}", RemoteError(reason));
        }
        e if e.is_refusal() => info!("{name} for {entity_id} not run: {e}"),
        e => warn!("{name} for {entity_id} failed: {e}"),
    }
}

#[cfg(test)]
pub(crate) mod tests;
