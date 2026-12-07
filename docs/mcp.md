# Connecting AI agents (MCP)

Offrecord ships an MCP server, `offrecord-mcp`, that gives your AI agents
read-only access to your meetings. It runs on your computer over stdio, reads
the local search index and library folder, and works while the Offrecord app is
closed. Nothing is uploaded by the server itself; what an agent does with the
text is up to that agent.

## Tools

| Tool | What it returns |
| --- | --- |
| `list_recordings` | Meetings, newest first; filter by words, `from`/`to` dates (`YYYY-MM-DD`) or `source` (`recorded`, `imported`) |
| `search_transcripts` | Matching lines across all transcripts, titles and notes, with meeting, time and speaker |
| `get_recording` | Title, date, duration, participants, speakers, processing status and the AI notes |
| `get_transcript` | `[time] Speaker: text` lines; `start`/`end` (`mm:ss`) read part of a long meeting |
| `get_recording_files` | Absolute paths of the video/audio, the separate microphone and meeting tracks, transcript and notes |

## Setup

The desktop app installs the server to
`~/Library/Application Support/Offrecord/bin/offrecord-mcp` (macOS) and shows
these commands in **Settings → Agents**. From a source checkout:

```bash
cargo build -p offrecord-mcp && cargo run -p offrecord-cli -- install-mcp
```

### Claude Code

```bash
claude mcp add offrecord -- "$HOME/Library/Application Support/Offrecord/bin/offrecord-mcp"
```

### Claude Desktop and Cursor

Add to `mcpServers` in `claude_desktop_config.json` (Claude Desktop) or
`~/.cursor/mcp.json` (Cursor):

```json
{
  "mcpServers": {
    "offrecord": {
      "command": "/Users/you/Library/Application Support/Offrecord/bin/offrecord-mcp"
    }
  }
}
```

### Codex

In `~/.codex/config.toml`:

```toml
[mcp_servers.offrecord]
command = "/Users/you/Library/Application Support/Offrecord/bin/offrecord-mcp"
```

## Try it

Ask your agent things like "What did we decide about the budget last week?",
"List my calls with Anna in November", or "Summarize the action items from my
last three meetings".
