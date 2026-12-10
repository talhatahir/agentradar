//! agentradar: a terminal dashboard of running coding-agent sessions.
//!
//! Data flows one way: `sources` read the outside world, `merge` joins what
//! they found into the `model`, and the front ends (`table`, `doctor`, and
//! the dashboard) only ever read the model. `capture` and `setup` are the
//! write side: saving status line payloads, and installing that step.
//! `config` reads the optional config file, `history` keeps recent context
//! figures in memory, and `demo` invents a whole snapshot for `--demo`.

pub mod actions;
pub mod app;
pub mod bench;
pub mod capture;
pub mod config;
pub mod demo;
pub mod doctor;
pub mod format;
pub mod history;
pub mod merge;
pub mod model;
pub mod poller;
pub mod setup;
pub mod sources;
pub mod table;
pub mod ui;
