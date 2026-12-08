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

- `scripts/sign-dev-app.sh` signs like a release (hardened runtime and
  `Entitlements.plist`), with your Developer ID Application or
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

## Building from source

No certificate or account is needed:

```bash
bun install
bun run --cwd apps/desktop tauri build
```

This makes `target/release/bundle/macos/Offrecord.app` and a `.dmg` for your
Mac's architecture, signed ad hoc. A build from source doesn't update itself
(only release builds do); Settings → About links to the releases instead.

macOS keeps the permissions (System Audio Recording, Microphone, Screen
Recording) and the keychain's trust per code signature, and an ad-hoc
signature changes with every build. With an Apple Development or Developer ID
certificate in your keychain, sign each build to keep them:

```bash
bash scripts/sign-dev-app.sh target/release/bundle/macos/Offrecord.app
```

## Releases

A version tag runs `.github/workflows/release.yml` on a macOS runner. It
builds a universal app with `scripts/release-macos.sh`, signs every
executable with the Developer ID certificate, the hardened runtime and
`apps/desktop/src-tauri/Entitlements.plist`, has Apple notarize the app and
the disk image, checks the result and uploads to a **draft** release:

- `Offrecord_<version>_universal.dmg`, the download;
- `Offrecord_<version>_universal.app.tar.gz` and its `.sig`, the update;
- `latest.json`, which installed apps read to find the update.

Compiling runs without secrets; only the signing step gets them.

The disk image's window is laid out by dmgbuild from `scripts/dmg/`:
`settings.py` (window size, icon positions) and the background, which
`background.swift` draws. Change them together, then run
`swift scripts/dmg/background.swift` and commit the two pictures it writes.
To build a release on a Mac you also need Python 3.11 or later as
`python3` (the script sets up dmgbuild on its first run) and `minisign`, and
no disk image named Offrecord mounted.

### Setting up releases (once)

Releases build in a private repository too, but GitHub serves release files
(the `.dmg`, `latest.json`, the update) without sign-in only for public
repositories. While the repository is private, only people signed in with
access can download a release, and installed apps can't update (Settings →
About says it can't read the latest release). For private repositories
GitHub also bills macOS runner minutes at a much higher rate than Linux
ones, so each release (about half an hour) uses a noticeable part of the
included minutes.

Nothing below goes into the repository. Each `gh secret set NAME` without
input asks for the value and stores it encrypted in the repository's
settings; `--repo` makes the commands work from any folder.

1. **Developer ID certificate.** In Keychain Access, open the login
   keychain → My Certificates, right-click **Developer ID Application: …**,
   choose **Export…**, save it as `developer-id.p12` with a new password.
   Then:

   ```bash
   base64 -i developer-id.p12 | gh secret set APPLE_CERTIFICATE --repo geragalanin/offrecord
   gh secret set APPLE_CERTIFICATE_PASSWORD --repo geragalanin/offrecord
   security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: .*\)"$/\1/p' | head -1 | gh secret set APPLE_SIGNING_IDENTITY --repo geragalanin/offrecord
   rm developer-id.p12
   ```

2. **Notarization**, with an App Store Connect API key (preferred): in
   App Store Connect → Users and Access → Integrations → App Store Connect
   API → Team Keys, press **+** next to Active, name the key (for example
   "Offrecord notarization") and give it **Developer** access, the least
   that notarizing needs. Download `AuthKey_<key id>.p8` from its row (only
   once possible). Then:

   ```bash
   gh secret set APPLE_API_KEY --repo geragalanin/offrecord
   gh secret set APPLE_API_ISSUER --repo geragalanin/offrecord
   gh secret set APPLE_API_PRIVATE_KEY --repo geragalanin/offrecord < ~/Downloads/AuthKey_XXXXXXXXXX.p8
   ```

   `APPLE_API_KEY` is the key's Key ID, `APPLE_API_ISSUER` the Issuer ID
   shown above the list of keys. Or, with your Apple ID: make an app-specific
   password at account.apple.com → Sign-In and Security → App-Specific
   Passwords, and set `APPLE_ID`, `APPLE_PASSWORD` (that password) and
   `APPLE_TEAM_ID` (the ten characters in brackets in the certificate's
   name) the same way.

3. **Updater key pair.** Updates are signed with the private key; installed
   apps check them with the public key in `tauri.conf.json`. Keep the key
   file and its password in a password manager too: without them, apps out
   there can't be updated anymore.

   ```bash
   bun run --cwd apps/desktop tauri signer generate -w ~/.tauri/offrecord-updater.key
   gh secret set TAURI_SIGNING_PRIVATE_KEY --repo geragalanin/offrecord < ~/.tauri/offrecord-updater.key
   gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD --repo geragalanin/offrecord
   ```

   The first command runs in the repository folder (it uses the project's
   Tauri CLI).

   Put the contents of `~/.tauri/offrecord-updater.key.pub` into
   `plugins.updater.pubkey` in `apps/desktop/src-tauri/tauri.conf.json` and
   commit it. A release fails while it is empty.

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE` | the Developer ID Application certificate with its private key, `.p12`, base64 |
| `APPLE_CERTIFICATE_PASSWORD` | the password of that `.p12` |
| `APPLE_SIGNING_IDENTITY` | the certificate's name, `Developer ID Application: <name> (<team id>)` |
| `APPLE_API_KEY` | App Store Connect API key ID |
| `APPLE_API_ISSUER` | its Issuer ID |
| `APPLE_API_PRIVATE_KEY` | the contents of `AuthKey_<key id>.p8` |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | instead of the API key: Apple ID, app-specific password, team ID |
| `TAURI_SIGNING_PRIVATE_KEY` | the updater private key (contents of the `.key` file) |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | its password |

### Cutting a release

1. Set the version in `Cargo.toml` (`[workspace.package] version`): `0.2.0`,
   or `0.2.0-rc.1` for a pre-release. It is the app's only version number;
   the bundled Chrome extension takes it too.
2. Commit, tag `v<version>` and push both:

   ```bash
   cargo update --workspace
   git commit -am "Release 0.2.0"
   git tag v0.2.0
   git push origin main v0.2.0
   ```

3. The Release workflow takes about half an hour (the first notarization of
   a new Developer ID can take longer). It fails before building if a secret
   is missing or the tag doesn't match the version.
4. Open the draft release, download the `.dmg` and install it: it should open
   without a Gatekeeper warning. Publish it. A full release becomes the
   latest one, which installed apps pick up within a day; a version with a
   `-` is published as a pre-release, which they never get.

A maintainer can build a release on a Mac too, with the same environment
variables (`APPLE_API_KEY_PATH` pointing at the `.p8` file):
`bash scripts/release-macos.sh all v0.2.0` leaves the files in
`target/release-assets/` for `gh release create`.

### Testing an update

Installed apps look only at the latest full release. To try an update from
a published pre-release, quit Offrecord and start an earlier version pointed
at the newer pre-release's `latest.json`:

```bash
open -n --env OFFRECORD_UPDATE_URL=https://github.com/geragalanin/offrecord/releases/download/v0.2.0-rc.2/latest.json /Applications/Offrecord.app
```

Offrecord → **Check for Updates…**, then **Restart to update**. The app
restarts as the new version. A restart doesn't keep environment variables
(this one, `OFFRECORD_HOME`...), and with the window closed and **Install
updates automatically** on, the app restarts by itself.

To try the updater without GitHub, build with `OFFRECORD_UPDATES=1` and
`createUpdaterArtifacts`, sign the update with a throwaway key
(`tauri signer generate`), and serve `latest.json` and the archive from
`http://127.0.0.1` (debug builds accept plain HTTP); pass that key's public
half and the address with `--config` instead of editing `tauri.conf.json`.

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
