// SPDX-License-Identifier: GPL-2.0-only

//! Game engine state and fixed-timestep simulation.
//!
//! This crate is deliberately platform-independent: windowing, audio and
//! networking live in `doom-platform`/`doom`.

pub mod attack;
pub mod c_dsg;
pub mod chat;
pub mod demo;
pub mod enemy;
pub mod game;
pub mod gfx;
pub mod ids;
pub mod inter;
pub mod items;
pub mod level;
pub mod maputl;
pub mod movement;
pub mod net;
pub mod player;
pub mod preview;
pub mod pspr;
pub mod render;
pub mod resources;
pub mod save;
pub mod sight;
pub mod sound;
pub mod spec;
pub mod timing;
pub mod ui;
