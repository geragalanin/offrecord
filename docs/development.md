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
The app logs to `<app data>/logs/app.log`; `OFFRECORD_LOG` sets the filter
(for example `info,offrecord_capture=debug`).

The desktop crate bundles the helpers (`externalBin`), so run
`bash scripts/prepare-sidecars.sh debug` once in a fresh checkout before
`cargo clippy` or `cargo test` on the workspace.

The call windows can be reviewed in the browser too:
`http://localhost:1420/prompt.html?ui=prompt` (also `starting`, `recording`,
`notice`, `saved`, `saved&key`, `error`) and `setup.html` for the first-launch
permission setup.

## Testing desktop call recording (macOS 14.2+)

macOS ties the System Audio Recording, Microphone and Screen Recording
permissions to the app's bundle id and code signature, so test a signed
bundle, not `bun run dev`:

```bash
cd apps/desktop
bun run tauri build --debug --bundles app --config '{"build":{"beforeBuildCommand":"bash ../../scripts/prepare-sidecars.sh debug && bun run build"}}'
cd ../..
bash scripts/sign-dev-app.sh
open -n --env OFFRECORD_HOME=/tmp/offrecord-test --env OFFRECORD_SKIP_HELPER_INSTALL=1 \
  --env OFFRECORD_LOG=info,offrecord_capture=debug target/debug/bundle/macos/Offrecord.app
```

- `scripts/sign-dev-app.sh` signs with your Developer ID Application or
  Apple Development certificate if the keychain has one (or
  `OFFRECORD_SIGN_IDENTITY`). That signature stays the same across builds, so
  macOS keeps the permissions and, after one **Always Allow**, lets every
  build read the API keys. The first time, macOS may ask to let `codesign`
  use the certificate's key. Without a certificate the script signs ad hoc,
  which changes with every build: macOS asks for System Audio Recording and
  the microphone again, Screen Recording has to be allowed again (then
  restart the app), and the keychain asks before the build first uses an API
  key.
- A solo "Meet now" in Teams is enough to test detection, recording and the
  automatic stop when you leave.
- A debug bundle needs several GB in `target/`.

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
