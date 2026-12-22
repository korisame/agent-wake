//! Passive source readers and private IPC shared by the two executables.
//! No model invocations, shell commands or network services here.
pub mod alerts;
pub mod arrival;
pub mod events;
pub mod handoff;
pub mod http_json;
pub mod ipc;
pub mod journal;
pub mod log_line;
mod mail;
pub mod mailset;
mod opencode;
pub mod process;
pub mod quiet;
pub mod requests;
pub mod sources;
pub mod turn;
mod usage;
pub mod web_badge;
pub mod whatsapp;
