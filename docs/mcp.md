# Connecting AI agents (MCP)

Offrecord ships an MCP server, `offrecord-mcp`, that lets your AI agents read
your meetings and add or remove their tags; it changes nothing else. It runs
on your computer over stdio, reads the local search index and library folder,
and works while the Offrecord app is closed, once the app has run and built
the index. Nothing is uploaded by the server itself; what an agent does with
the text is up to that agent. Besides tags, the only thing it writes is which
app started it and when, for Settings → Agents.

## Tools

| Tool | What it returns |
| --- | --- |
| `list_recordings` | Meetings with their tags, newest first; filter by words, `from`/`to` dates (`YYYY-MM-DD`, UTC days), `source` (`recorded`, `imported`) or `tag` (any case); `limit` (default 50, at most 500). An imported file also has `imported_at`, when it was added; its `started_at` is the date the user gave it, or else the file's |
| `list_tags` | Your tags, with how many meetings have each |
| `search_transcripts` | Matching lines across all transcripts, titles and notes, with meeting, time and speaker; `meeting_id` searches one meeting, `tag` the meetings with that tag (any case), `context` adds up to 10 lines before and after each match; `limit` (default 20, at most 200) |
| `get_recording` | Title, date (and for an imported file `imported_at`, when it was added), duration, tags, participants, speakers, processing status and the AI notes. A meeting can have several kinds of notes: it returns the main ones and the names of the others (`other_notes`); `notes` with one of those names returns that kind instead. Of two templates with the same name, one has its id added |
| `get_transcript` | `[time] Speaker: text` lines, without a name when the transcript doesn't say who spoke; `start`/`end` (`mm:ss`, `hh:mm:ss` or seconds) read around a moment; a long transcript comes in parts, continued with `from_line` |
| `get_recording_files` | Absolute paths of the video/audio, the separate microphone and meeting tracks, transcript and notes (the newest version of each kind) |
| `add_tags` | Adds `tags` to the meetings in `ids` (up to 500 meetings and 20 tags); a tag you already have keeps its spelling. Returns each meeting's tags afterwards, ids that match no meeting and meetings it could not update |
| `remove_tags` | Removes `tags` (any case) from the meetings in `ids`; the meetings stay |

`add_tags` and `remove_tags` are marked as tools that change something, and
every other tool as read-only, so agents that ask before a change (Claude Code,
Claude Desktop) ask only for those two. A tag added by an agent shows in the
app within a few seconds.

AI apps limit how much text one answer may have (Codex and ChatGPT about
10,000 tokens by default) and cut the rest. So the server returns a long
transcript in parts of about 20 to 45 minutes of talk, and each part tells the
agent which lines it has and how to get the next one. For most questions the
agent doesn't need them: it reads the AI notes first and searches for details.

## Setup

Open **Agents (MCP)** in the app's sidebar:

| App | What to do |
| --- | --- |
| Claude Desktop | Click **Connect**, then **Install** in the Claude window that opens. No restart needed. |
| Claude Code | Click **Copy command** and run it in Terminal. It works in every project and in the Claude app's Code tab. |
| ChatGPT and Codex | Click **Connect**; restart the ChatGPT app or Codex if it's open. The ChatGPT desktop app, the Codex CLI and the IDE extension share one config. |
| Cursor | Click **Connect**; restart Cursor if it's open. |
| Other apps | Click **Copy prompt** and paste it into the app's chat. Its agent finds where the app keeps MCP servers, adds Offrecord there and tells you how to check it. |

For Claude Desktop, **Connect** opens an extension that starts the server
installed with Offrecord, so it stays up to date. Remove it or switch it off
in Claude: Settings → Desktop app → Extensions. If you added Offrecord to
Claude's settings file before, Claude lists it twice; **Remove old entry**
takes it out of the file.

For ChatGPT and Codex and for Cursor, **Connect** adds an `offrecord` entry to
the app's config file and changes nothing else in it; the trash button removes
the entry.

Each row shows whether the app is connected, or **Update** when it points at
another copy of the server, and when the app last loaded Offrecord ("Last
loaded 2 hours ago"). Until a connected app has loaded it, the row says what
restart it needs. **Other apps** lists every other app that loaded Offrecord in
the last 30 days, so you can see that the prompt worked.

If Offrecord can't connect an app (the app isn't found, or its config file
can't be read or changed), the row says why and shows the steps to do it by
hand; Offrecord leaves the file alone, and **Show file** opens it. **Set it up
by hand** shows the same steps at any time, for example when a connected app
doesn't show Offrecord. Under **Other apps** it has the settings to paste
yourself, for an app whose agent can't change them.

The desktop app installs the server to
`~/Library/Application Support/Offrecord/bin/offrecord-mcp` (macOS),
`%APPDATA%\Offrecord\bin\offrecord-mcp.exe` (Windows) or
`~/.local/share/offrecord/bin/offrecord-mcp` (Linux). From a source checkout:

```bash
cargo build -p offrecord-mcp && cargo run -p offrecord-cli -- install-mcp
```

### By hand

Claude Code:

```bash
claude mcp add --scope user offrecord -- "$HOME/Library/Application Support/Offrecord/bin/offrecord-mcp"
```

Claude Desktop: in Settings → Desktop app → Extensions → Manage, drop the
file that **Show file** under Set it up by hand opens. If your organization
blocks extensions, use Claude's settings file as below; it works the same,
without the icon.

Cursor: **Add in Cursor** under Set it up by hand opens Cursor's own install
prompt.

Cursor (`~/.cursor/mcp.json`), Claude Desktop's settings file
(`~/Library/Application Support/Claude/claude_desktop_config.json`, or
Edit config on the Extensions page) and most other apps: add `offrecord` under
`mcpServers`, keeping the servers already there, and restart the app.

```json
{
  "mcpServers": {
    "offrecord": {
      "command": "/Users/you/Library/Application Support/Offrecord/bin/offrecord-mcp"
    }
  }
}
```

ChatGPT desktop app: Settings → Plugins → MCPs → Add → Add MCP server. Enter
the name `offrecord`, choose STDIO, paste the server path into Command to
launch, save and restart the app. Or, in Terminal:

```bash
codex mcp add offrecord -- "$HOME/Library/Application Support/Offrecord/bin/offrecord-mcp"
```

or in `~/.codex/config.toml`:

```toml
[mcp_servers.offrecord]
command = "/Users/you/Library/Application Support/Offrecord/bin/offrecord-mcp"
```

## Try it

Ask your agent things like "What did we decide about the budget last week?",
"List my calls with Anna in November", "Summarize the action items from my
last three meetings", "What did Acme ask for in the calls tagged Acme?", or
"Tag every call with Anna this month as Hiring".
