//! MCP (Model Context Protocol) both ways.
//!
//! - As a client: the servers in jarvis.toml and in the dashboard's `mcp.json` are
//!   connected at start; their tools become `mcp__<server>__<tool>` ([`manager`]).
//! - As a server: agents ask Jarvis, search its memory and speak through it, each with its
//!   own token and scopes ([`server`], [`clients`]).

pub mod clients;
pub mod link;
pub mod manager;
pub mod server;
pub mod user;
