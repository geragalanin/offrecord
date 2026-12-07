# Development

## Prerequisites

- Rust (stable), [Bun](https://bun.sh), ffmpeg on `PATH`
- macOS: Xcode command line tools

```bash
bun install
cargo build --workspace
```

## Running the app

```bash
bun run dev
```

This builds the native messaging host, the MCP server and the extension
(`scripts/prepare-sidecars.sh debug`), starts Vite and opens the app. On
launch the app copies the helpers to `~/Library/Application Support/Offrecord/bin/`
and registers the native messaging host for Chrome, Arc, Brave, Edge and
Chromium (both the release and the development host names).

Then load the extension from `apps/extension/.output/chrome-mv3` (see
[getting-started.md](getting-started.md)). Its ID is pinned to
`dliknlimicbmmofejghbldneclgkofel` by the manifest key.

To review the UI in a browser without the backend, run `bun run --cwd
apps/desktop dev` and open http://localhost:1420: a development-only mock
(`apps/desktop/src/dev/mock.ts`) answers the commands with sample data.

Set `OFFRECORD_HOME=/some/dir` to use a separate app data folder, and
`OFFRECORD_SKIP_HELPER_INSTALL=1` to keep the app from registering helpers.

## Building a release

```bash
bun run --cwd apps/desktop tauri build
```

Produces `target/release/bundle/macos/Offrecord.app` and a `.dmg`. Builds are
not signed or notarized yet.

## Recording without the app (CLI)

1. Choose a library folder:

   ```bash
   cargo run -p offrecord-cli -- set-library ~/Offrecord
   ```

2. Register the native messaging host:

   ```bash
   cargo build -p offrecord-host && cargo run -p offrecord-cli -- install-host
   ```

3. Record a call with the extension, then finalize it into the library:

   ```bash
   cargo run -p offrecord-cli -- staging
   cargo run -p offrecord-cli -- finalize
   ```

## Transcribing and searching without the UI

Every provider works on its own: with only an xAI or only an OpenAI key,
that provider transcribes and writes notes. Anthropic and other language-model
providers write notes but cannot transcribe.

```bash
cargo run -p offrecord-cli -- set-key xai          # or openai, anthropic, ...
cargo run -p offrecord-cli -- info                 # shows which providers will be used
cargo run -p offrecord-cli -- import ~/Downloads/call.mp4
cargo run -p offrecord-cli -- transcribe --pending
cargo run -p offrecord-cli -- search budget
```

For development the CLI also reads `XAI_API_KEY`, `OPENAI_API_KEY`,
`ANTHROPIC_API_KEY` (or `OFFRECORD_<PROVIDER>_API_KEY`) when the keychain has
no key.

Logs of the native host: `~/Library/Application Support/Offrecord/logs/host.log`.
Set `OFFRECORD_HOME=/some/dir` to use a separate app data folder while testing.

For `bun run dev:extension` (WXT dev mode) the extension uses the development
host name, which the debug app registers too (or run
`cargo run -p offrecord-cli -- install-host --dev`).
