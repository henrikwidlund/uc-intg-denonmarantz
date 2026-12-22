// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The command handlers of the entities of one receiver: each one checks a command of the library
//! and queues it to the device actor.
//!
//! A handler answers at once and never waits for the receiver: all entities of a device share
//! one command lane in the library, so a slow receiver would hold the next press and the HEOS
//! commands. A command that the parse refuses is answered with its error and is not queued. A
//! refusal that the user can send again (see [`ServiceError::answers_ok`]) is answered OK. The
//! actor logs each error of a queued command. A command for an actor that has stopped is answered
//! with [`device_stopped`]: always 503.

use crate::device::{Command, DeviceAddr, DeviceMsg};
use crate::entities::command::{EntityCommand, log_refused};
use crate::entities::{NumberKind, SelectKind, SwitchKind};
use crate::errors::{ServiceError, device_stopped};
use crate::logging::RemoteText;
use log::warn;
use ucr_integration::entity::{
    CommandError, CommandHandler, EntityHandle, EntityKind as LibKind, MediaPlayer,
    MediaPlayerCommand, Number, NumberCommand, Remote, RemoteCommand, Select, SelectCommand,
    Switch, SwitchCommand,
};

/// The command handler of the media player entity.
pub struct MediaPlayerHandler {
    pub actor: DeviceAddr,
    /// The entity has the press-and-hold feature: the hold and release commands of the library
    /// go to the device actor.
    pub press_and_hold: bool,
}

impl CommandHandler<MediaPlayer> for MediaPlayerHandler {
    fn command(
        &self,
        entity: &EntityHandle<MediaPlayer>,
        command: MediaPlayerCommand,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        let command = if self.press_and_hold {
            EntityCommand::MediaPlayerPressAndHold(command)
        } else {
            EntityCommand::MediaPlayer(command)
        };
        std::future::ready(send(&self.actor, entity, command))
    }
}

/// The command handler of the remote entity.
pub struct RemoteHandler {
    pub actor: DeviceAddr,
    /// The entity has the press-and-hold feature: the hold, release and stop commands of the
    /// library go to the device actor. Without it they are not supported (501).
    pub press_and_hold: bool,
}

impl CommandHandler<Remote> for RemoteHandler {
    fn command(
        &self,
        entity: &EntityHandle<Remote>,
        command: RemoteCommand,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        let command = if self.press_and_hold {
            EntityCommand::PressAndHold(command)
        } else {
            EntityCommand::Remote(command)
        };
        std::future::ready(send(&self.actor, entity, command))
    }
}

/// The command handler of one select entity.
pub struct SelectHandler {
    pub actor: DeviceAddr,
    pub kind: SelectKind,
}

impl CommandHandler<Select> for SelectHandler {
    fn command(
        &self,
        entity: &EntityHandle<Select>,
        command: SelectCommand,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        let command = EntityCommand::Select(self.kind, command);
        std::future::ready(send(&self.actor, entity, command))
    }
}

/// The command handler of one switch entity.
pub struct SwitchHandler {
    pub actor: DeviceAddr,
    pub kind: SwitchKind,
}

impl CommandHandler<Switch> for SwitchHandler {
    fn command(
        &self,
        entity: &EntityHandle<Switch>,
        command: SwitchCommand,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        let command = EntityCommand::Switch(self.kind, command);
        std::future::ready(send(&self.actor, entity, command))
    }
}

/// The command handler of one number entity.
pub struct NumberHandler {
    pub actor: DeviceAddr,
    pub kind: NumberKind,
}

impl CommandHandler<Number> for NumberHandler {
    fn command(
        &self,
        entity: &EntityHandle<Number>,
        command: NumberCommand,
    ) -> impl Future<Output = Result<(), CommandError>> + Send {
        let command = EntityCommand::Number(self.kind, command);
        std::future::ready(send(&self.actor, entity, command))
    }
}

/// Parse `command` and queue it to the actor, see [`queue`]. The answer does not wait for the
/// actor: the actor logs each error that comes later.
fn send<K: LibKind>(
    actor: &DeviceAddr,
    entity: &EntityHandle<K>,
    command: EntityCommand,
) -> Result<(), CommandError> {
    match Command::from_entity(command) {
        Ok(msg) => queue(actor, msg, entity.id()),
        Err((name, e)) => refused(&name, entity.id(), e),
    }
}

/// Queue `msg` to the actor. A command for an actor that has stopped is dropped with a warning,
/// and the answer is [`device_stopped`]. The actor stops when the receiver is removed (the device
/// manager removes the entities first, so this is rare) or after a panic, see [`crate::panics`].
fn queue(actor: &DeviceAddr, msg: Command, entity_id: &str) -> Result<(), CommandError> {
    actor.try_send(msg).map_err(|msg| {
        if let DeviceMsg::Command(msg, _) = msg {
            warn!(
                "{} for {entity_id} not sent: the device actor has stopped",
                RemoteText(&msg.name)
            );
        }
        device_stopped()
    })
}

/// The answer to a command that the parse refused, see [`log_refused`]. An error that
/// [`ServiceError::answers_ok`] is answered OK.
fn refused(name: &str, entity_id: &str, e: ServiceError) -> Result<(), CommandError> {
    log_refused(name, entity_id, &e);
    if e.answers_ok() {
        return Ok(());
    }
    Err(e.into())
}

#[cfg(test)]
mod tests;
