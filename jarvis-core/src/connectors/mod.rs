//! Work handed to other programs: external coding agents, the Hermes worker in its own
//! container, and the router that picks the agent for a task.

pub mod agents;
pub mod hermes;
pub mod router;
pub mod telegram;
pub mod twring;
