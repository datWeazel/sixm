//! FiveM layer tests, one file per area. Add a new test to the file of its area (or a new
//! area file), not to the end of the biggest one: it keeps open pull requests from colliding.
//! Shared VMs, mocks and helpers live in `helpers.rs`.

mod helpers;

mod vehicles;
mod blips_markers;
mod players;
mod game;
mod resources;
mod events;
mod math_time;
mod entities;
mod network;
