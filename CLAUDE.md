# Offrecord: notes for Claude

Local-first meeting recorder: a Tauri desktop app (Rust + React), a Chrome
extension and Rust crates. Read these before changing behavior:

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how it works and why,
  including the decisions below in more detail.
- [docs/development.md](docs/development.md): running, reviewing the UI with
  mocks, testing desktop call recording on macOS.
- [CONTRIBUTING.md](CONTRIBUTING.md): checks and design rules.

## Rules

- Everything in the repository is English: code, comments, UI text, docs,
  commit messages, PR descriptions. Talk to the user in their language.
- Local-first: no telemetry, no servers of our own. API keys live only in the
  OS keychain and never reach the webview or `config.json`.
- Library files are the source of truth; `index.db` is a rebuildable cache.
  Write files through write-to-temp + rename (`offrecord_core::fsutil`), and
  change an existing `meeting.json` only with `Meeting::update`, which keeps
  the app, its jobs and the MCP server from undoing each other's edits.
- `unsafe` is forbidden in the workspace except in `crates/offrecord-capture`
  (`src/macos/` plus one `pre_exec`) and `crates/offrecord-trash`
  (`src/windows.rs`). Platform code compiles stubs on other platforms, so the
  workspace builds and tests on Linux and Windows CI.
- UI: flat (no shadows or gradients), neutral palette with a monochrome
  accent, red for recording (a darker red for errors and destructive
  actions), Lucide icons, light and dark themes. Short, plain UI copy.
- Docs change in the same commit as the behavior: ARCHITECTURE for how and
  why, getting-started for users, development for setup, scripts,
  environment variables and releases, mcp.md when MCP tools change, ROADMAP
  for what is left, PRIVACY when data or recording consent is affected.

## README: the landing page

There is no website: README.md is where people decide whether to install
Offrecord. It is written for people who don't program: plain words, short, no
internals. Keep it true:

- **When the app changes for its users, the README changes in the same pull
  request:** a new or removed feature, a call app, browser, AI service or
  system it works with, a step of the install, what it costs, what data goes
  where. Before opening a pull request, check the README against it. Something
  important gets a place on the page, not only a line in a list.
- **After every full release the download links change:** right after
  publishing run `bash scripts/readme-release.sh` and open a pull request with
  the result. A release isn't done until the README offers it. Pre-releases
  are for testers and don't go on the page.
- **When a screen in the pictures changes, take them again**
  (`scripts/readme-screens.ts`): only made-up data, nothing from a real library.

## Checks

```bash
bun install && bash scripts/prepare-sidecars.sh debug   # once per fresh checkout
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bun run lint
bun run typecheck
bun run test
bun run build:extension
bun run build:ui
```

Run them on the Mac before every push: CI checks pull requests on Linux
and Windows only, and macOS after a merge to main (or from Run workflow).
Dependabot's Rust updates are the exception: CI checks them on macOS too.

## Pull requests and review comments

Every change reaches `main` through a pull request: work on a branch, push
it, open a PR, and merge only when the user says so. Never push to `main`
directly and never merge on your own: a PR runs CI on every platform, gets
reviewed and leaves the decision to the user. Work from another session's
branch goes the same way: that session updates its branch from `main` and
opens the PR.

A pull request is not ready, and is not reported as ready to merge, until it
has had an independent review and its review comments are handled. An agent
that did not write the code always reviews the diff, whether or not Codex
does. People review too, and so does Codex (`chatgpt-codex-connector[bot]`)
when a pull request opens: its comments are checked, fixed, answered and
resolved like people's, by the steps below. If Codex has not finished a
review within 30 minutes (a comment that it is running, failed or reached its
limits is not a review), ask it once with `@codex review`; if another
30 minutes bring none, go on without it and say so.

1. After opening a PR, have that agent review the whole diff against `main`.
   Give it the diff and the goal, not your own conclusions. Wait for CI, then
   read what people wrote, with `gh api --paginate` (without it only the first
   30 items come back):
   `repos/geragalanin/offrecord/pulls/<n>/comments` (inline),
   `repos/geragalanin/offrecord/pulls/<n>/reviews` (summaries) and
   `repos/geragalanin/offrecord/issues/<n>/comments` (the conversation).
2. Check each claim before acting on it: reproduce it, run it against the
   real service or a test. Reviewers are sometimes right for one case and
   wrong for another.
3. Fix what is real, with a test where one fits, run the checks above and
   push.
4. Reply on each thread people opened: what was changed (commit) and how it
   was checked, or why nothing changed, with the evidence. Then resolve it
   (GraphQL `resolveReviewThread`; thread ids from
   `pullRequest { reviewThreads(first: 100) { nodes { id isResolved comments(first: 1) { nodes { databaseId } } } } }`).
5. After pushing fixes, have an agent that did not write them review them
   once: they can bring problems of their own. Fix what is real there too, but
   don't ask for a third review.
6. After the last push, wait for CI and read new comments again. Only then say
   the PR is ready. Say what the reviews found, what is still open and why,
   which fixes nobody reviewed and what was not verified.
7. GitHub deletes the pull request's branch when it merges. That setting
   (*Automatically delete head branches*) stays on. Further work on the same
   thing starts a new branch from `origin/main`.

## Patterns

- **One staging format for every recorder.** The extension (through
  `offrecord-host`) and desktop calls (`offrecord-capture`) write
  `staging/<id>/` the same way (segments, `progress.json`, a session lock).
  The app's staging watcher finalizes sessions into the library; recorders
  never write the library themselves.
- **Jobs run one at a time** (`apps/desktop/src-tauri/src/jobs.rs`) and tell
  the UI with the `library-changed` event. A job marks its stage `running`
  (and reindexes) when it starts, so the UI shows progress for the whole job.
- **Show work at once.** Staged sessions appear in the library as Recording
  or Processing cards; meetings show a loader with a caption while they are
  transcribed or get notes.
- **Call detection stays app-agnostic.** A listed app is in a call while one
  of its processes both records from a microphone and plays audio. Adding an
  app means listing its bundle ids in `offrecord_capture::apps`; no window
  titles or other app internals that change with updates. The window to film is
  followed from the start of the call the same way (`offrecord_capture::window`):
  never "the newest" or "the front one" at the moment of recording.
- **Notes are never overwritten.** `summary.md` is the main notes; other kinds
  and earlier versions are in `notes/`, and each tells about itself. Read and
  write them only through `offrecord_core::note_files`.
- **Agents connect through their own way in.** Settings → Agents opens an
  extension in Claude Desktop (`claude_extension.rs`), edits the config files
  of Codex (shared with the ChatGPT app) and Cursor and gives Claude Code a
  command (`agents.rs`, both in `apps/desktop/src-tauri/src`); the MCP server
  records which app started it, so each row shows whether the connection
  really works. When one of these apps changes how it stores MCP servers,
  update that code, the manual steps (`ManualSteps` in `Settings.tsx`) and
  `docs/mcp.md` together. The release check in `docs/development.md` catches
  such changes. A new MCP tool also goes in `offrecord_core::mcp_tools`.
- **Nothing is deleted without a question.** Meetings and videos go to the
  Trash through `offrecord_trash::move_to_trash`, which leaves alone what the
  Trash can't take; the app then asks before deleting a meeting permanently.
- **Don't cover the call.** The recording indicator is the menu bar (red
  icon, running time, Stop, Show Recording Controls). Floating windows appear
  only for a decision (the prompt), a problem (a notice or an error) or when
  the user asks (the controls), plus a short "Saved" pill when a recording
  ends. They never take focus, and give focus back to the call app when
  clicked.
- **Permissions ahead of time.** First-launch setup asks for them; Screen
  Recording is never requested mid-call (that call is recorded as audio).
- **Releases run with the hardened runtime.** A new protected resource
  (camera, Apple Events...) needs its entitlement in
  `apps/desktop/src-tauri/Entitlements.plist`, or a notarized build is
  silently refused it; `scripts/sign-dev-app.sh` signs test builds the same
  way. Only release builds (`OFFRECORD_UPDATES=1`) update themselves.
- **Providers declare capabilities** (diarization, times, size and length
  limits) and the pipeline adapts: long audio is cut at pauses into
  overlapping parts, rejected parts are halved, parts are stitched so a
  speaker keeps one id (the user matched by the microphone track); a model
  that returns text without times gets one line of speech per request
  (`offrecord_core::speech`). No per-provider branches in the pipeline.
- **Tauri's crates and npm packages move together.** They have to share their
  major and minor version, so Dependabot leaves those alone: raise both sides
  in one pull request (`docs/development.md`, "Dependency updates").
- **Pure logic apart from I/O, unit-tested:** the detection state machine,
  the mixer, cut planning, stitching, attribution.
- **Tauri:** commands that touch windows while holding app state are
  `#[tauri::command(async)]` (sync commands run on the main thread and can
  deadlock with window calls); build and style windows on the main thread.
- **UI without the backend:** `apps/desktop/src/dev/mock.ts` answers every
  command; add mocks for new commands and window states.

## Writing

- Commit titles say what changes for the user in a plain sentence ("Show a
  recording in the library while it records"), no type prefixes; the body
  says why.
- Comments explain why, not what. Docs record decisions with their reasons.
