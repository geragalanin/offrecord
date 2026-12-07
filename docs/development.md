# Development

## Prerequisites

- Rust (stable), [Bun](https://bun.sh), ffmpeg on `PATH`
- macOS: Xcode command line tools

```bash
bun install
cargo build --workspace
```

## Recording a Google Meet call end to end

Until the desktop app does this automatically, use the CLI.

1. Choose a library folder:

   ```bash
   cargo run -p offrecord-cli -- set-library ~/Offrecord
   ```

2. Register the native messaging host for your Chromium-based browsers
   (writes `app.offrecord.host.json` into each browser's `NativeMessagingHosts`
   folder and copies the host binary to the app data `bin/` folder):

   ```bash
   cargo build -p offrecord-host && cargo run -p offrecord-cli -- install-host
   ```

3. Build the extension and load it:

   ```bash
   bun run build:extension
   ```

   In Chrome open `chrome://extensions`, turn on **Developer mode**, click
   **Load unpacked** and pick `apps/extension/.output/chrome-mv3`. The extension
   ID must be `dliknlimicbmmofejghbldneclgkofel` (pinned by the manifest key).
   Allow the microphone on the setup page that opens, and pin the extension.

4. Join a call (`https://meet.new`), click the Offrecord icon in the toolbar
   and press **Start recording** (or press <kbd>⌥⇧R</kbd>). After the first
   click on the icon, the **Record** button on the Meet page works for that tab.

5. Stop the recording, then finalize it into the library:

   ```bash
   cargo run -p offrecord-cli -- staging
   cargo run -p offrecord-cli -- finalize
   ```

Logs of the native host: `~/Library/Application Support/Offrecord/logs/host.log`.
Set `OFFRECORD_HOME=/some/dir` to use a separate app data folder while testing.

For `bun run dev:extension` (WXT dev mode) register the development host name
too: `cargo run -p offrecord-cli -- install-host --dev`.
