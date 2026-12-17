// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The driver on `ucr-integration`: the device manager, the link of each receiver, its entities
//! and their command handlers.

#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the driver is used once main.rs runs on ucr-integration"
    )
)]

pub mod attrs;
pub mod entity_set;
pub mod handlers;
pub mod link;
pub mod manager;
pub mod position;
