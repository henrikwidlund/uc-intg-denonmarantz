// Copyright (c) 2026 Henrik Widlund
// SPDX-License-Identifier: MPL-2.0

//! The driver on `ucr-integration`: the command handlers of the entities.

#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the handlers are used once main.rs runs on ucr-integration"
    )
)]

pub mod handlers;
