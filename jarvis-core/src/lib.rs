//! The Rust core of Jarvis.
//!
//! The desktop app (Tauri) and the `jarvis` command both run this core: model providers,
//! tools under the permission engine, memory, and the HTTP/WebSocket API the dashboard
//! talks to (the same routes and events as Jarvis's Python server).

pub mod agents;
pub mod attachments;
pub mod config;
pub mod connectors;
pub mod evals;
pub mod events;
pub mod games;
pub mod gestures;
pub mod google;
pub mod mcp;
pub mod memory;
pub mod permissions;
pub mod point;
pub mod providers;
pub mod quick;
pub mod pyjson;
pub mod redact;
pub mod skills;
pub mod studio;
pub mod takeover;
pub mod textsim;
pub mod usage;
pub mod tools;
pub mod assistant;
pub mod import;
pub mod instant;
pub mod audit;
pub mod backup;
pub mod browser;
pub mod budget;
pub mod checkpoints;
pub mod knowledge;
pub mod life;
pub mod logs;
pub mod loop_guard;
pub mod net_guard;
pub mod obsidian;
pub mod desk;
pub mod devices;
pub mod doctor;
pub mod service;
pub mod runtime;
pub mod server;
pub mod voice;
