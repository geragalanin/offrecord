//! The MCP server's tools, as shown to people before they connect an app
//! (the Claude extension's install window). `offrecord-mcp` has a test that
//! keeps this list the same as the tools it serves.

/// Name and what it gives an agent.
pub const TOOLS: [(&str, &str); 8] = [
    ("list_recordings", "List your meetings, newest first"),
    ("list_tags", "List your tags"),
    (
        "search_transcripts",
        "Search transcripts, titles and notes of all meetings",
    ),
    ("get_recording", "Read a meeting's details and AI notes"),
    (
        "get_transcript",
        "Read what was said, with times and speakers",
    ),
    ("get_recording_files", "Get the paths of a meeting's files"),
    ("add_tags", "Add tags to meetings"),
    ("remove_tags", "Remove tags from meetings"),
];
