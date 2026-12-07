//! Core library shared by the Offrecord desktop app, native messaging host,
//! MCP server and CLI: paths, configuration, library layout and processing.

pub mod config;
pub mod ffmpeg;
pub mod finalize;
pub mod fsutil;
pub mod library;
pub mod meeting;
pub mod native_host;
pub mod paths;
pub mod protocol;
pub mod staging;
