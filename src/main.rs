//! hostctl - Lightweight VPS Management Tool
//!
//! A single Rust binary providing CLI and socket-activated Web UI for managing
//! containerized workloads on resource-constrained VPS (1 vCPU, 1 GB RAM).

use clap::Parser;
use tracing_subscriber::{fmt, EnvFilter};

mod cli;
mod core;

use cli::Cli;
use core::errors::HostctlError;

fn main() {
    // Initialize tracing early
    init_tracing();

    // Parse CLI and execute
    let cli = Cli::parse();
    let result = cli.run();

    // Handle result with proper exit codes
    match result {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            let exit_code = e.exit_code();
            if cli.json {
                let json = serde_json::json!({
                    "error": e.to_string(),
                    "exit_code": exit_code
                });
                eprintln!("{}", serde_json::to_string(&json).unwrap());
            } else {
                eprintln!("Error: {}", e);
            }
            std::process::exit(exit_code);
        }
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"));

    fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_thread_ids(false)
        .with_file(false)
        .with_line_number(false)
        .init();
}