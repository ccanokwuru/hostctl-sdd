//! hostctl - Lightweight VPS Management Tool
//!
//! A single Rust binary providing CLI and socket-activated Web UI for managing
//! containerized workloads on resource-constrained VPS (1 vCPU, 1 GB RAM).

pub mod cli;
pub mod core;
pub mod database;
pub mod deploy;
pub mod discovery;
pub mod manifest;
pub mod networking;
pub mod quadlet;
pub mod reconcile;
pub mod registry;
pub mod routing;
pub mod runtime;
pub mod security;
pub mod web;
