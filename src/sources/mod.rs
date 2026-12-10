//! One module per outside interface. Each returns plain values and knows
//! nothing about the others, so a change in one interface is a change in one
//! file.

pub mod agents;
pub mod apple_terminal;
pub mod auth;
pub mod ghostty;
pub mod git;
pub mod iterm;
pub mod json;
pub mod ports;
pub mod procs;
pub mod statusline;
pub mod subprocess;
pub mod terminal;
pub mod wezterm;
