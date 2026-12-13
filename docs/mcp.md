# Connecting AI agents (MCP)

Offrecord ships an MCP server, `offrecord-mcp`, that lets your AI agents read
your meetings and add or remove their tags; it changes nothing else. It runs on your computer over stdio, reads
the local search index and library folder, and works while the Offrecord app is
closed, once the app has run and built the index. Nothing is uploaded by the
server itself; what an agent does with the text is up to that agent.

## Tools

| Tool | What it returns |
| --- | --- |
| `list_recordings` | Meetings with their tags, newest first; filter by words, `from`/`to` dates (`YYYY-MM-DD`, UTC days), `source` (`recorded`, `imported`) or `tag` (any case); `limit` (default 50, at most 500) |
| `list_tags` | Your tags, with how many meetings have each |
| `search_transcripts` | Matching lines across all transcripts, titles and notes, with meeting, time and speaker; `tag` searches only meetings with that tag; `limit` (default 20, at most 200) |
| `get_recording` | Title, date, duration, tags, participants, speakers, processing status and the AI notes |
| `get_transcript` | `[time] Speaker: text` lines; `start`/`end` (`mm:ss`, `hh:mm:ss` or seconds) read part of a long meeting |
| `get_recording_files` | Absolute paths of the video/audio, the separate microphone and meeting tracks, transcript and notes |
| `add_tags` | Adds `tags` to the meetings in `ids` (up to 500 meetings and 20 tags); a tag you already have keeps its spelling. Returns each meeting's tags afterwards |
| `remove_tags` | Removes `tags` (any case) from the meetings in `ids`; the meetings stay |

`add_tags` and `remove_tags` are marked as tools that change something, and
every other tool as read-only, so agents that ask before a change (Claude Code,
Claude Desktop) ask only for those two. A tag added by an agent shows in the
app within a few seconds.

## Setup

The desktop app installs the server to
`~/Library/Application Support/Offrecord/bin/offrecord-mcp` (macOS),
`%APPDATA%\Offrecord\bin\offrecord-mcp.exe` (Windows) or
`~/.local/share/offrecord/bin/offrecord-mcp` (Linux), and shows these commands
in **Settings → Agents**. From a source checkout:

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
"List my calls with Anna in November", "Summarize the action items from my
last three meetings", "What did Acme ask for in the calls tagged Acme?", or
"Tag every call with Anna this month as Hiring".
