// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The driver on `ucr-integration`: the device manager, the link of each receiver, its entities
//! and their command handlers.

pub mod entity_set;
pub mod handlers;
pub mod link;
pub mod manager;
pub mod position;
pub mod release_gate;
