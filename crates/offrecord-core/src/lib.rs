//! Core library shared by the Offrecord desktop app, native messaging host,
//! MCP server and CLI: paths, configuration, library layout and processing.

pub mod attribution;
pub mod audio;
pub mod config;
pub mod convert;
pub mod export;
pub mod ffmpeg;
pub mod finalize;
pub mod fsutil;
pub mod import;
pub mod index;
pub mod library;
pub mod llm;
pub mod mcp_clients;
pub mod mcp_tools;
pub mod meeting;
pub mod naming;
pub mod native_host;
pub mod notes;
pub mod paths;
pub mod pipeline;
pub mod pricing;
pub mod protocol;
pub mod providers;
pub mod secrets;
pub mod speakers;
pub mod speech;
pub mod staging;
pub mod stitch;
pub mod storage;
pub mod stt;
pub mod tags;
pub mod templates;
pub mod transcript;
pub mod usage;
mod voices;
pub mod waveform;
