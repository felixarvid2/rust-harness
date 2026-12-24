//! The engine of Loriner, without a window: providers, the agent loop, tools,
//! permissions, sessions, and the connections to other agents (Claude Code,
//! Codex, Antigravity and the system agent of the LFS build).

pub mod accounts;
pub mod acp;
pub mod agent;
pub mod bots;
pub mod browser;
pub mod choose;
pub mod claude;
pub mod codex;
pub mod config;
pub mod engine;
pub mod event;
pub mod files;
pub mod find;
pub mod git;
pub mod kit;
pub mod mail;
pub mod mcp;
pub mod models;
pub mod paths;
pub mod permission;
pub mod prompt;
pub mod providers;
pub mod rpc;
pub mod search;
pub mod session;
pub mod system;
pub mod tools;
pub mod transcript;
pub mod usage;
pub mod wire;
pub mod words;
