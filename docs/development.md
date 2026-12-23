# Development

## Prerequisites

- Rust (stable), [Bun](https://bun.sh), ffmpeg on `PATH` (only releases
  bring their own, see [below](#offrecords-own-ffmpeg))
- macOS: Xcode command line tools
- Windows: Visual Studio Build Tools with "Desktop development with C++"
  (what Rust's MSVC toolchain needs), WebView2 (part of Windows 10 and 11)
  and Git for Windows: the scripts run in Git Bash, and `bun run dev` and
  `tauri build` call `bash`, which must be Git's (not WSL's) first on `PATH`
- Linux (Ubuntu 22.04 or later, or the same packages elsewhere):

  ```bash
  sudo apt install build-essential libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
    librsvg2-dev libxdo-dev libssl-dev libdbus-1-dev patchelf file ffmpeg
  ```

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
launch the app copies the helpers to `<app data>/bin/` and registers the
native messaging host (both the release and the development host names):
with a manifest in each browser's folder on macOS (Chrome, Arc, Brave, Edge,
Chromium, Vivaldi) and Linux (Chrome, Chromium, Brave, Edge, Vivaldi), and
with registry keys under `HKEY_CURRENT_USER` on Windows (Chrome, Edge, Brave,
Chromium) pointing at `<app data>\NativeMessagingHosts\<host name>.json`. The
app data folder is `~/Library/Application Support/Offrecord` on macOS,
`%APPDATA%\Offrecord` on Windows and `~/.local/share/offrecord` on Linux.

Then load the extension from `apps/extension/.output/chrome-mv3` (see
[getting-started.md](getting-started.md)). Its ID is pinned to
`dliknlimicbmmofejghbldneclgkofel` by the manifest key.

To review the UI in a browser without the backend, run `bun run --cwd
apps/desktop dev` and open http://localhost:1420: a development-only mock
(`apps/desktop/src/dev/mock.ts`) answers the commands with sample data.
**Import** acts out an import of two files; with `?broken` in the address the
second one fails, and the player shows a file that doesn't play. `?speakers=8`
gives the sample meeting eight speakers (up to 10), more than fit below the
player. `?saving` takes the recording that is being processed (Weekly sync)
through saving, transcription and notes, 6 seconds each, to watch its card and
its page change; with `?saving=failed` it can't be saved until **Try again**.
`?demo` shows the tidy library of the README's pictures instead
(`?demo=recording`: with a Zoom call being recorded).

Set `OFFRECORD_HOME=/some/dir` to use a separate app data folder, and
`OFFRECORD_SKIP_HELPER_INSTALL=1` to keep the app from registering helpers.
The app logs to `<app data>/logs/app.log`; `OFFRECORD_LOG` sets the filter
(for example `info,offrecord_capture=debug`). `OFFRECORD_FFMPEG` and
`OFFRECORD_FFPROBE` point at a specific ffmpeg and ffprobe; otherwise they are
looked up in `<app data>/bin`, next to the app (where releases for macOS and
Windows have their own), on `PATH`, then in `/opt/homebrew/bin`,
`/usr/local/bin` and `/usr/bin` (on Windows, in the folders of winget, Scoop
and Chocolatey).

CI (`.github/workflows/ci.yml`) checks pull requests on Linux and Windows,
which nobody here can run, and macOS after a merge to `main` or when started
from **Run workflow**: everyone works on a Mac and runs the checks
(CLAUDE.md) there before pushing. Dependabot's Rust updates are checked on
macOS too. A release builds and checks all three.

The desktop crate bundles the helpers (`externalBin`) and the extension, so
run `bun install` and `bash scripts/prepare-sidecars.sh debug` once in a fresh
checkout before `cargo clippy` or `cargo test` on the workspace.

The call windows can be reviewed in the browser too:
`http://localhost:1420/prompt.html?ui=prompt` (also `offer`, `starting`,
`recording`, `notice`, `saved`, `saved&key`, `error`; `prompt&audio` for an
app set to audio only) and `setup.html` for the first-launch permission setup.
Settings → About and the sidebar take
`?update=ready|password|downloading|installing|checking|failed|source|never`. The
first meeting (Weekly product sync) shows names read from the video and a
merge made from it (**1 merged** unfolds it, **Separate** works in the mock, and
**Read names again** ends with "No new names in the video");
`?names=running|failed` shows
naming in progress or failed, `?names=first` the first naming, with the notes
waiting for it, and `?names=stale` notes older than the names.
It also has notes of several kinds: general notes in two versions, key
takeaways and an email by own instructions. Writing (three seconds), deleting
and saving a template work; `?notes=failed` makes writing fail, and
`?notes=stale` shows notes older than the transcript.
`?trash=none|big` is a library without a Trash, or with meetings too big for
it, to see what **Move to Trash** and **Keep audio only** offer then. Two of its
meetings (Customer call and Microsoft Teams call) have a leftover video, which
Settings → Storage shows too.
`?work=transcribing|reading_names|writing_notes|keeping_audio|deleting` shows
the app at work on that meeting.
Design review: onboarding has names waiting for review (**Names to
review** in the sidebar opens it, with drawn frames, and **Apply** works):
two names, a merge, a speaker who is two people, and two the video doesn't
settle.
Settings → General lists seven older video meetings to name.
What is chosen in Settings → Transcription and AI notes stays until a reload:
with Ollama, AI notes shows its server address, and **Other model…** a field
for the model. "Order:" keeps the order of Auto.
`?stt=openai` is an app with only an OpenAI key, whose model doesn't tell
voices apart: today's Microsoft Teams call has "Others", the imported Customer
call no speakers. `?stt=openai-first` has another key too.

## The README and its pictures

The README is Offrecord's landing page: there is no website. It is written for
people who don't program, so it says what the app does and how to start, and
leaves the rest to these docs. The pictures of the app are the app itself on
made-up data (`apps/desktop/src/dev/demo.ts`) with generated portraits of people
who don't exist, never a real library. When a screen in them changes, take them
again, with the UI running in another terminal:

```bash
bun run --cwd apps/desktop dev
bun scripts/readme-screens.ts          # or some of them: … meeting popup
```

It needs Google Chrome (`CHROME` points at another Chromium) and writes
`docs/assets/screens/`; [docs/assets](assets/README.md) lists the other
pictures.

## Dependency updates

Dependabot (`.github/dependabot.yml`) opens pull requests once a week: one for
the routine minor and patch updates of crates, one for those of npm packages,
one for GitHub Actions and one for the `objc2` crates. Other breaking versions
come one by one, and so do all updates of Biome, TypeScript and WXT. When
Biome's pull request fails the lint check, run `bun install` and
`bun run format` on that branch and push the result (Dependabot stops rebasing
the pull request after that). They are all reviewed and merged like any other
pull request.

- **Tauri's minor and major versions are raised by hand.** A crate and its npm
  package (`tauri` and `@tauri-apps/api`, `tauri-plugin-dialog` and
  `@tauri-apps/plugin-dialog`...) have to share them, and Dependabot updates
  Rust and npm in separate pull requests. Raise both sides in one.
  `bun run test` compares the two lockfiles. `tauri build` has a check of its
  own, but it doesn't see the npm packages in a Bun workspace, so it would let
  a mismatch into a release.
- **Rust updates are checked on macOS too**, unlike other pull requests: the
  code that records calls compiles only there. Try a recording as well when
  the `objc2` crates change.
- **`gio` follows Tauri.** `offrecord-trash` uses it on Linux in the version
  that Tauri's GTK crates use, because Cargo allows only one that links GIO.
  Dependabot leaves its breaking versions alone: raise it together with Tauri.
- **`windows` and `windows-registry` follow the crates that share them.** Cargo
  would allow newer versions, but the Windows build would then have two copies.
  Dependabot leaves the breaking versions of both alone. Raise `windows`
  (`offrecord-trash`) in the pull request where Tauri brings a newer one, and
  `windows-registry` (`offrecord-core`) only when `auto-launch`, which comes
  with `tauri-plugin-autostart`, allows it: `hyper-util` uses it too, but
  accepts newer versions sooner.
- **Vulnerabilities in crates** open a pull request by themselves: Dependabot
  alerts and security updates are switched on in the repository's Settings →
  Advanced Security. Dependabot has no security updates for Bun, and alerts
  don't cover actions pinned to a commit, as in `release.yml`.
- **The Dependency audit job in CI** fails when `Cargo.lock` has a known
  vulnerability, or the npm packages under `dependencies` and what they bring
  have a moderate or worse one; put build tools under `devDependencies`.
  `cargo update -p <crate>` or `bun update <package>` usually fixes it. When
  there is no fix yet and the vulnerability doesn't affect Offrecord, ignore
  that one advisory and say why next to it: in `.cargo/audit.toml`
  (`[advisories] ignore`) or with `--ignore <GHSA id>` in `ci.yml`. Use a
  current Bun for both commands: 1.3.7 ignores `bun audit --prod` and reports
  build tools too, and its `bun update` adds a package that came with another
  one to `package.json`.
- **`dtolnay/rust-toolchain` in `release.yml`** is pinned to a commit of a
  branch without versions, which Dependabot can't follow. Update it by hand.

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
- A meeting with nobody else in it is enough to test detection, recording and
  the automatic stop when you leave: **New meeting** in Zoom, "Meet now" in
  Teams. In Zoom, **Settings → Audio → Test speaker** plays something for the
  others' track.
- Quit and reopen Zoom before testing its video: only in the first meeting
  after a launch is the meeting window older than the home window. Try **Record**
  with the meeting minimized, on another desktop and behind the home window
  too. `offrecord_capture=debug` logs the number of the window it picked.
- A debug bundle needs several GB in `target/`.

## Testing what the extension reads from a call

Google changes Meet's page without notice, and the only sign is that names
are missing from later recordings. An empty call is enough to check it:

1. Start one at <https://meet.google.com/new> and join it again from a second
   tab (**Other ways to join → Join here too**).
2. Record half a minute in the first tab and open `speaker-hints.jsonl` in the
   meeting's folder. It should have a line with two devices, `is_self` on one
   of them, and `"others":1`.
3. With a third tab and **Adjust view → Spotlight**, which shows one person, a
   line names one other device but says `"others":2`. Meet keeps the layout for
   later calls, so set it back.

`apps/extension/tests/platforms.test.ts` holds a cut-down copy of the page.
When Meet changes, bring it up to date, with made-up names.

Look at the recording pill too, in a wide and in a narrow window: it should be
in the bottom left corner or above the bar, and cover neither a button nor a
name. `apps/extension/tests/place.test.ts` has the positions of Meet's buttons.

## Building from source

No certificate or account is needed:

```bash
bun install
bun run --cwd apps/desktop tauri build
```

- **macOS:** `target/release/bundle/macos/Offrecord.app` and a `.dmg` for
  your Mac's architecture, signed ad hoc.
- **Windows** (in Git Bash): add `--bundles nsis` for the installer,
  `target/release/bundle/nsis/Offrecord_<version>_x64-setup.exe` (the MSI
  bundler refuses pre-release versions such as `0.2.0-rc.1`).
- **Linux:** add `--bundles appimage,deb` for an AppImage and a `.deb` under
  `target/release/bundle/`.

A build from source doesn't update itself (only release builds do);
Settings → About links to the releases instead.

macOS keeps the permissions (System Audio Recording, Microphone, Screen
Recording) and the keychain's trust per code signature, and an ad-hoc
signature changes with every build. With an Apple Development or Developer ID
certificate in your keychain, sign each build to keep them:

```bash
bash scripts/sign-dev-app.sh target/release/bundle/macos/Offrecord.app
```

## Offrecord's own ffmpeg

Releases for macOS and Windows come with an ffmpeg and ffprobe that
`scripts/build-ffmpeg.sh` builds from pinned sources
([why, and what is in it](ARCHITECTURE.md#ffmpeg)). Development builds use the
one on `PATH`: it saves the build, and `tauri.ffmpeg.conf.json`, which adds
the two programs to the bundle, is only given to the release scripts. On a Mac
(about four minutes, once):

```bash
bash scripts/build-ffmpeg.sh universal-apple-darwin
```

To make an app with it, for your Mac's architecture:

```bash
bash scripts/build-ffmpeg.sh aarch64-apple-darwin
bun run --cwd apps/desktop tauri build --bundles app --config src-tauri/tauri.ffmpeg.conf.json
```

The one for Windows is built on Linux or in WSL (`x86_64-pc-windows-msvc`
instead, with the package `gcc-mingw-w64-x86-64`). The results are in
`target/ffmpeg/<target>/`.

It reads many formats but writes only what the app needs, and the tests need
files in all the formats people import. To run them with it, name the folder
of a complete ffmpeg that makes those files; CI does this on macOS and
Windows:

```bash
OFFRECORD_FFMPEG="$PWD/target/ffmpeg/aarch64-apple-darwin/ffmpeg" \
  OFFRECORD_FFPROBE="$PWD/target/ffmpeg/aarch64-apple-darwin/ffprobe" \
  OFFRECORD_TEST_FFMPEG=/opt/homebrew/bin cargo test --workspace
```

`crates/offrecord-core/tests/formats.rs` takes one file of each format
through an import. When the app asks ffmpeg for something new (a filter, a
format, an encoder), add it to the lists in the script. **To update** ffmpeg
or one of its libraries, change the version and the SHA-256 there, after
comparing the hash with another source (the project's signature, Homebrew's
formula), read the release notes for removed options, look for new notices in
files we compile (`licenses/ffmpeg.txt`), and run the tests as above. Do it
soon after a security release: people open files from others with it.

## Releases

A version tag runs `.github/workflows/release.yml`: one job per platform,
then one that puts it all together.

- **macOS** (`scripts/release-macos.sh`, an Intel macOS runner): a universal
  app with ffmpeg inside; every executable signed with the Developer ID certificate, the
  hardened runtime and `apps/desktop/src-tauri/Entitlements.plist`; the app
  and the disk image notarized by Apple.
- **Linux** (`scripts/release-linux.sh`, Ubuntu 22.04, the oldest Offrecord
  supports, so the AppImage runs on newer systems): an AppImage and a `.deb`
  that depends on ffmpeg.
- **Windows** (`scripts/release-windows.sh`, Windows Server 2025): an NSIS
  installer for the current user, with ffmpeg inside, which a job on Linux
  builds before. Signed with Azure Artifact Signing when its
  secrets are set (below), unsigned otherwise.
- **Draft release** (`scripts/release-manifest.sh`): checks every update
  signature against `plugins.updater.pubkey` and the version, writes
  `latest.json` for all platforms and uploads everything to a **draft**
  release:

| File | What |
| --- | --- |
| `Offrecord_<version>_universal.dmg` | macOS download |
| `Offrecord_<version>_universal.app.tar.gz` and `.sig` | macOS update |
| `Offrecord_<version>_x64-setup.exe` and `.sig` | Windows download, also the update |
| `Offrecord_<version>_amd64.AppImage` and `.sig` | Linux download, also the update |
| `Offrecord_<version>_amd64.deb` and `.sig` | Debian and Ubuntu download, also the update of a `.deb` install |
| `Offrecord_<version>_ffmpeg-sources.tar` | the sources of the ffmpeg in the macOS and Windows apps, which its license asks for; keep it on every release |
| `latest.json` | what installed apps read to find the update |

Compiling runs without secrets; only the signing steps get them. Each
platform script checks its own result before anything is uploaded. macOS:
the signatures, the hardened runtime, both architectures, notarization, and
that ffmpeg is there and runs. Linux: the helpers, the extension, the ffmpeg
dependency and the package type in both packages, and that Debian sorts a
pre-release's `.deb` before the final version. Windows: the code
signatures, when it signs. The workflow then runs the Windows installer, and
runs it again as an update while the app and its ffmpeg are running
(`scripts/check-windows-install.ps1`).

A pull request that changes the release (the workflow, these scripts,
`prepare-sidecars.sh`, `build-ffmpeg.sh` or the bundler's configuration) runs
it as a dry run: Windows and Linux are built and packaged, their updates
signed with a throwaway key made for the run, and `latest.json` is kept as the
run's artifact. It uses
no secrets, creates no release and leaves macOS out (it needs the Apple
certificate).

The disk image's window is laid out by dmgbuild from `scripts/dmg/`:
`settings.py` (window size, icon positions) and the background, which
`background.swift` draws. Change them together, then run
`swift scripts/dmg/background.swift` and commit the two pictures it writes.
To build a release on a Mac you also need Python 3.11 or later as
`python3` (the script sets up dmgbuild and ffmpeg's build tools on its first
run), `minisign` and
`jq`, and no disk image named Offrecord mounted.

### Setting up releases (once)

Releases build in a private repository too, but GitHub serves release files
(the downloads, `latest.json`, the updates) without sign-in only for public
repositories. While the repository is private, only people signed in with
access can download a release, and installed apps can't update (Settings →
About says it can't read the latest release). For private repositories
GitHub also bills macOS and Windows runner minutes at higher rates than Linux
ones (macOS ten times, Windows twice), so each release uses a noticeable
part of the included minutes.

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
| `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET` | optional, Windows code signing: the app registration allowed to sign |
| `ARTIFACT_SIGNING_ENDPOINT`, `ARTIFACT_SIGNING_ACCOUNT`, `ARTIFACT_SIGNING_PROFILE` | optional: the Artifact Signing endpoint, account and certificate profile |

### Signing the Windows installer (optional)

Without a code signature the installer works, but Windows SmartScreen says
it "protected your PC" from an unknown publisher until the user chooses
**More info → Run anyway**, and some company computers block it. The
release workflow signs the installer, the uninstaller, the app and its
helpers when the six secrets above are set, and leaves them unsigned (with a
warning in the run) when any is missing. Updates are checked with the updater
key either way, so an unsigned build is no less safe to update.

The options, as of December 2026:

- **Azure Artifact Signing** (formerly Trusted Signing), what the workflow
  uses: $9.99 a month (Basic, 5,000 signatures; a release uses about ten). A
  certificate in the publisher's name, issued and renewed by Microsoft;
  SmartScreen builds a reputation for it over the first downloads. Open to
  individuals only in the US and Canada (organizations in more countries),
  after an identity check.
- **An OV code signing certificate** from a certificate authority (Sectigo,
  DigiCert, SSL.com, Certum...): about $200 to $500 a year. The key has to
  live on a hardware token or in the CA's cloud signing service, so CI needs
  the CA's cloud signing tool, which would replace `scripts/sign-windows.ps1`.
- **SignPath Foundation**: free code signing for open-source projects, once
  the repository is public and released, with a signing policy and manual
  approval of each release; the certificate names SignPath Foundation as the
  publisher. Signing happens in SignPath's service, which would mean a
  different workflow step.

To use Artifact Signing: create an Artifact Signing account in the Azure
portal, verify your identity, create a Public Trust certificate profile,
register an app (Microsoft Entra ID → App registrations) with a client
secret and give it the **Artifact Signing Certificate Profile Signer** role on
the account. Then:

```bash
gh secret set AZURE_TENANT_ID --repo geragalanin/offrecord
gh secret set AZURE_CLIENT_ID --repo geragalanin/offrecord
gh secret set AZURE_CLIENT_SECRET --repo geragalanin/offrecord
gh secret set ARTIFACT_SIGNING_ENDPOINT --repo geragalanin/offrecord
gh secret set ARTIFACT_SIGNING_ACCOUNT --repo geragalanin/offrecord
gh secret set ARTIFACT_SIGNING_PROFILE --repo geragalanin/offrecord
```

`AZURE_TENANT_ID` is the directory (tenant) ID and `AZURE_CLIENT_ID` the
application (client) ID of the app registration, `AZURE_CLIENT_SECRET` its
secret's value. `ARTIFACT_SIGNING_ENDPOINT` is the account's region endpoint
(for example `https://weu.codesigning.azure.net`), then the account's name
and the certificate profile's name. The workflow signs with `signtool` and
Microsoft's Artifact Signing client (`Microsoft.ArtifactSigning.Client`,
pinned by version and hash in the workflow).

### Cutting a release

1. Set the version in `Cargo.toml` (`[workspace.package] version`): `0.2.0`,
   or `0.2.0-rc.1` for a pre-release. It is the app's only version number;
   the bundled Chrome extension takes it too.
2. Bring the new version to `main` in a pull request, as any other change:

   ```bash
   git switch -c release-0.2.0
   cargo update --workspace
   git commit -am "Release 0.2.0"
   git push -u origin release-0.2.0
   ```

   Once it is merged, tag the merge commit `v<version>` and push only the tag,
   which starts the release:

   ```bash
   git switch main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. The Release workflow takes one to two hours, most of it for macOS (the
   first notarization of a new Developer ID can take longer). It fails before
   building if a secret is missing or the tag doesn't match the version. If one
   platform fails, nothing is released: fix it and re-run the failed jobs.
4. Open the draft release and try the downloads: the `.dmg` should open
   without a Gatekeeper warning, the Windows installer without SmartScreen's
   warning once it is signed. On the Mac, check that agents still connect:
   these apps update on their own and may move or change their MCP config.
   In Agents (MCP), connect Claude Desktop (its window should show our icon
   and the row turn to Connected after Install), ChatGPT and Codex, and
   Cursor, run the Claude Code command, restart each app but Claude and ask
   it to list your recordings; every row should say "Last loaded just now".
   If one doesn't, fix `agents.rs` or `claude_extension.rs` and the manual
   steps first. Check too that the extension still
   [reads who is in a Meet call](#testing-what-the-extension-reads-from-a-call).
   Publish it. A full release becomes the latest one, which
   installed apps pick up within a day; a version with a `-` is published as
   a pre-release, which they never get.
5. After a full release, point the README at the new version, on a branch as
   any other change (a pre-release is for testers and stays off the page):

   ```bash
   bash scripts/readme-release.sh
   ```

   It takes the latest full release, checks that its files can be
   downloaded and rewrites the download links and the version. They can't
   follow releases by themselves: the file names have the version in them. Not
   before publishing: the links would lead nowhere.

A maintainer can build a platform's files on that platform too, with the
same environment variables (on a Mac `APPLE_API_KEY_PATH` points at the
`.p8` file): `bash scripts/release-macos.sh all v0.2.0` (or
`release-linux.sh`, or `release-windows.sh` in Git Bash) leaves them in
`target/release-assets/`. `bash scripts/release-manifest.sh v0.2.0 <folder>`
then checks the updates gathered in one folder and writes its `latest.json`
(set `RELEASE_PLATFORMS` to the platforms present). Every release script
needs `jq`; `release-manifest.sh` also needs `minisign`.

### Testing an update

Installed apps look only at the latest full release. To try an update from
a published pre-release, quit Offrecord and start an earlier version pointed
at the newer pre-release's `latest.json`:

```bash
open -n --env OFFRECORD_UPDATE_URL=https://github.com/geragalanin/offrecord/releases/download/v0.2.0-rc.2/latest.json /Applications/Offrecord.app
```

On Windows (in PowerShell) and Linux:

```powershell
$env:OFFRECORD_UPDATE_URL = "https://github.com/geragalanin/offrecord/releases/download/v0.2.0-rc.2/latest.json"; & "$env:LOCALAPPDATA\Offrecord\offrecord-desktop.exe"
```

```bash
OFFRECORD_UPDATE_URL=https://github.com/geragalanin/offrecord/releases/download/v0.2.0-rc.2/latest.json ~/Applications/Offrecord_0.2.0-rc.1_amd64.AppImage
```

Offrecord → **Check for Updates…** (Settings → About on Windows and Linux),
then **Restart to update**. The app restarts as the new version: on Windows
the installer shows its progress for a moment first, and an AppImage keeps
its old file name with the new version inside. A restart doesn't keep environment variables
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

Every provider works on its own: with only an xAI, OpenAI or OpenRouter key,
that provider transcribes and writes notes. Anthropic, Gemini and local models
write notes but cannot transcribe.

```bash
cargo run -p offrecord-cli -- set-key xai          # or openai, anthropic, ...
cargo run -p offrecord-cli -- info                 # shows which providers will be used
cargo run -p offrecord-cli -- import ~/Downloads/call.mp4
cargo run -p offrecord-cli -- transcribe --pending
cargo run -p offrecord-cli -- name-speakers "<meeting folder>"   # or --pending, --review
cargo run -p offrecord-cli -- summarize "<meeting folder>" --template action-items
cargo run -p offrecord-cli -- summarize "<meeting folder>" --instructions "A short follow-up email"
cargo run -p offrecord-cli -- search budget
```

`name-speakers` sends the meeting's frames to the notes provider and prints
how many speakers it named, merged and split (`--pending`: every transcribed video
meeting not named yet). It applies the names at once; `--review` leaves
them for review in the app instead, as **Name from video** does.
`raw/names-video.json` in the meeting folder has each frame's time, the
speaker it was taken for, what the model read and which look it was (the
second one is for speakers the first left open).

When the keychain has no key, the app and the CLI also read `XAI_API_KEY`,
`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY`
(or `OFFRECORD_<PROVIDER>_API_KEY`), so `bun run dev` started from a shell
with one of these set uses that key.

Tests must not: a key of yours would send them to the real service and cost
money. `secrets::init_mock` gives a test a key store in memory and turns these
variables off, so every test that transcribes, writes notes or names speakers
calls it first.

Logs of the native host: `<app data>/logs/host.log`.
Set `OFFRECORD_HOME=/some/dir` to use a separate app data folder while testing.

For `bun run dev:extension` (WXT dev mode) the extension uses the development
host name, which the debug app registers too (or run
`cargo run -p offrecord-cli -- install-host --dev`).
