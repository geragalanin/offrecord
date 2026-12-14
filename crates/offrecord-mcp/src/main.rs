//! Offrecord MCP server (stdio): lets AI agents list, search and read the
//! user's meetings and add or remove their tags; works while the desktop app
//! is closed. Besides tags (`meeting.json` and the index rows of those
//! meetings), it only writes which app started it
//! (`offrecord_core::mcp_clients`).
//!
//! Register it with an agent, for example:
//! `claude mcp add offrecord -- "~/Library/Application Support/Offrecord/bin/offrecord-mcp"`

mod parts;
mod server;

use rmcp::ServiceExt;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // stdout carries the protocol; logs go to stderr. Nobody reads them once
    // the app that started us is gone, and by default the subscriber reports
    // that with `eprintln!`, which panics and leaves a crash report.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .log_internal_errors(false)
        .init();
    let service = server::OffrecordServer::new()
        .serve(rmcp::transport::stdio())
        .await?;
    service.waiting().await?;
    Ok(())
}
