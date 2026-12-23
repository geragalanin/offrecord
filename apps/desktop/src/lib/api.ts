import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type { LibraryFilter } from "./route";

// Types mirror the Rust commands in src-tauri/src/commands.rs and
// crates/offrecord-core (snake_case, as serialized by serde).

export type Theme = "system" | "light" | "dark";
export type StageStatus = "pending" | "running" | "done" | "failed" | "skipped";

export interface Config {
  library_dir: string | null;
  theme: Theme;
  auto_transcribe: boolean;
  auto_summarize: boolean;
  /** Show a few frames of video meetings to the notes provider to read who talks. */
  name_speakers_from_video: boolean;
  /** Keep only the audio of recordings older than this many days. */
  auto_audio_only_days?: number | null;
  transcription: {
    provider: string | null;
    model: string | null;
    language: string | null;
    fallback: boolean;
  };
  summary: {
    provider: string | null;
    model: string | null;
    base_url: string | null;
    template: string;
    language: string | null;
    fallback: boolean;
  };
  /** Ask GitHub for a new version at launch and once a day. */
  check_for_updates: boolean;
  /** Install a downloaded update by restarting when Offrecord is idle. */
  install_updates: boolean;
}

export interface ProviderView {
  id: string;
  name: string;
  has_key: boolean;
  needs_key: boolean;
  key_url: string;
  stt_models: string[];
  llm_models: string[];
  stt_usd_per_hour: number | null;
  /** Its transcription model tells voices apart. */
  labels_speakers: boolean;
}

export interface ChainItem {
  provider: string;
  name: string;
  model: string;
  /** The model tells voices apart (transcription only). */
  labels_speakers: boolean;
}

export interface Template {
  id: string;
  name: string;
  description: string;
  prompt: string;
  builtin: boolean;
  /** The user's version of a built-in one, which is back once it is deleted. */
  customized: boolean;
}

export interface AppInfo {
  version: string;
  config: Config;
  library_ok: boolean;
  suggested_library: string;
  ffmpeg_ok: boolean;
  providers: ProviderView[];
  stt_chain: ChainItem[];
  stt_error: string | null;
  llm_chain: ChainItem[];
  llm_error: string | null;
  templates: Template[];
  extension_id: string;
  extension_dir: string | null;
  host_installed: boolean;
  mcp_path: string | null;
  recording: boolean;
  /** The month's budget is spent: nothing is transcribed or written by itself. */
  over_budget: boolean;
  failed_recordings: string[];
  /** Recordings not in the library yet, newest first. */
  pending_recordings: PendingRecording[];
}

export type AgentClientId = "claude_desktop" | "claude_code" | "codex" | "cursor";

/** An AI app that can use the MCP server (src-tauri/src/agents.rs). */
export interface AgentClient {
  id: AgentClientId;
  name: string;
  config_path: string;
  /** Offrecord edits the app's config itself; otherwise the UI gives a command. */
  can_connect: boolean;
  /** The app has run on this computer (its config folder exists). */
  found: boolean;
  /** "outdated": listed with another command, such as an older install. */
  connection: "connected" | "outdated" | "not_connected";
  /** The config exists but couldn't be read; Offrecord leaves it alone. */
  error: string | null;
  /** When the app last started the server at the current path. */
  last_seen_ms: number | null;
  /** Connect opens the app's own install window (Claude Desktop's extension). */
  installer: boolean;
  /** Claude Desktop has the extension. */
  extension: boolean;
  /** The app's config file lists Offrecord. */
  in_config: boolean;
  /** Listed, but switched off in the app. */
  off: boolean;
}

/** An app without a row of its own that loaded the MCP server lately. */
export interface OtherAgent {
  name: string;
  last_seen_ms: number;
}

/** A recording still in progress, or stopped and being saved to the library. */
export interface PendingRecording {
  id: string;
  /** The title the meeting will get. */
  title: string;
  platform: string;
  started_at: string;
  /** Known once the recording stopped. */
  duration_ms: number | null;
  media_kind: "video" | "audio";
  state: "recording" | "processing";
}

export interface MeetingCard {
  id: string;
  title: string;
  started_at: string;
  duration_ms: number | null;
  source: "recorded" | "imported";
  platform: string | null;
  media_kind: "video" | "audio" | null;
  thumbnail: string | null;
  transcribe: StageStatus;
  /** Naming speakers from the video; "review": the names wait for the user. */
  speakers: StageStatus | "review";
  summarize: StageStatus;
  /** Sorted without regard to case. */
  tags: string[];
}

export interface Stage {
  status: StageStatus;
  error?: string;
  updated_at?: string;
}

export interface FailedAttempt {
  provider: string;
  model: string;
  error: string;
}

export interface ProviderInfo {
  provider: string;
  model: string;
  at: string;
  template?: string;
  failed?: FailedAttempt[];
}

/** What notes are written from, which makes their kind. */
export type NotesFrom =
  /** A template's id. */
  | { template: string }
  /** The user's own words, for this meeting only. */
  | { instructions: string };

/** One version of a meeting's notes. */
export interface NotesVersion extends ProviderInfo {
  /** What the template was called: it may be deleted since. */
  template_name?: string;
  /** What the user asked for, in notes without a template. */
  instructions?: string;
  markdown: string;
  /** `summary.md`: what agents read first and what names the meeting. */
  main: boolean;
}

export interface UsageRecord {
  at: string;
  kind: "transcription" | "notes" | "speaker_names";
  provider: string;
  model: string;
  meeting_id?: string;
  meeting_title?: string;
  audio_ms?: number;
  input_tokens?: number;
  output_tokens?: number;
  cache_read_tokens?: number;
  cache_write_tokens?: number;
  cost_usd: number | null;
  cost_reported?: boolean;
}

export type UsagePeriod = "last7_days" | "last30_days" | "this_month" | "this_year" | "all";

export interface UsageSummary {
  total_usd: number;
  transcription_usd: number;
  notes_usd: number;
  audio_ms: number;
  tokens: number;
  meetings: number;
  unpriced_requests: number;
  by_provider: {
    provider: string;
    transcription_usd: number;
    notes_usd: number;
    audio_ms: number;
    tokens: number;
    requests: number;
  }[];
  by_meeting: {
    meeting_id: string;
    title: string;
    last_at: string | null;
    transcription_usd: number;
    notes_usd: number;
  }[];
  by_day: { date: string; usd: number }[];
  this_month_usd: number;
}

export interface UsageView {
  summary: UsageSummary;
  budget_usd: number | null;
  pause_when_over_budget: boolean;
  prices_as_of: string;
}

export type ChosenBy = "user" | "video";

export interface Speaker {
  name: string;
  is_me?: boolean;
  /** Who gave the name when it is not the automatic one. */
  named_by?: ChosenBy;
}

/** Two speakers made one person; `speaker` is `from`'s entry, given back when separated. */
export interface SpeakerMerge {
  from: string;
  into: string;
  speaker?: Speaker;
  by: ChosenBy;
  at: string;
}

export interface Meeting {
  id: string;
  title: string;
  title_is_custom?: boolean;
  source: "recorded" | "imported";
  platform?: string;
  meeting_url?: string;
  started_at: string;
  /** The user set `started_at`; an imported file is dated by the file until then. */
  started_at_is_custom?: boolean;
  ended_at?: string;
  duration_ms?: number;
  media?: { kind: "video" | "audio"; file: string; width?: number; height?: number };
  tracks?: { mic: string; remote: string };
  thumbnail?: string;
  /** Set when the video was removed and only the audio kept. */
  video_removed?: { at: string; file: string; bytes: number };
  language?: string;
  participants?: { name: string; id?: string; is_self?: boolean }[];
  speakers?: Record<string, Speaker>;
  merges?: SpeakerMerge[];
  stages: {
    finalize: Stage;
    transcribe: Stage;
    speakers: Stage;
    summarize: Stage;
    /** Which notes `summarize` is about; not in meetings from before kinds. */
    summarize_from?: NotesFrom;
    /** The user's own instructions, until there are notes from them. */
    unwritten?: string;
  };
  recording?: { interrupted?: boolean; mic_captured?: boolean };
  import?: { original_path: string; imported_at: string; mode: string };
  transcription?: ProviderInfo;
  /** Who read the speakers' names from the video. */
  naming?: ProviderInfo;
  /** Names read from the video, waiting for the user's review. */
  names_review?: NamesReview;
  usage?: UsageRecord[];
  tags?: string[];
}

/** A frame kept to show in a review (fetched with `namesReviewFrames`). */
export interface ReviewFrame {
  file: string;
  at_ms: number;
}

/** One change the video suggests, with the frames that show it. */
export type NameChange =
  | { kind: "rename"; speaker: string; name: string; frames: ReviewFrame[] }
  | { kind: "merge"; from: string; into: string; frames: ReviewFrame[] }
  | { kind: "me"; speaker: string; name?: string; frames: ReviewFrame[] };

/** Lines of one speaker that are another person's. */
export interface VoiceSplit {
  from: string;
  /** The speaker those lines get once a change for it is kept. */
  id: string;
  /** When they start. */
  lines: number[];
  /**
   * What the voice is called from then on, if not as before: it keeps lines
   * that may be anybody's, and its name was read for all of it.
   */
  rest?: string;
}

/** A speaker the video did not settle. */
export interface UnclearVoice {
  speaker: string;
  /**
   * Too little talk for a frame, nobody to read in the frames, somebody in the
   * user's room, or lines left of several people that may be anybody's.
   */
  why: "short" | "unread" | "room" | "unsure";
  frames: ReviewFrame[];
}

export interface NamesReview {
  info: ProviderInfo;
  frames_read: number;
  changes: NameChange[];
  splits?: VoiceSplit[];
  unclear?: UnclearVoice[];
  participants?: { name: string; id?: string; is_self?: boolean }[];
}

/** What the user decided in a review, as it ends: nobody is merged into a speaker who is merged too. */
export interface NamesChoice {
  /** Parts of voices to split off. */
  splits: string[];
  /** Speakers who are somebody else in the list, each with who that is. */
  merges: Record<string, string>;
  /** Names to give, as read or typed. */
  names: Record<string, string>;
  /** The speaker who is the user. */
  me?: string;
}

export interface Segment {
  start_ms: number;
  end_ms: number;
  speaker?: string;
  /** The speaker the transcription gave this line, before a merge. */
  original_speaker?: string;
  text: string;
}

export interface Transcript {
  language?: string;
  provider: string;
  model: string;
  segments: Segment[];
}

export type MeetingWork =
  | { kind: "transcribing" }
  /** From the video; `notes_follow`: the notes are written right after. */
  | { kind: "reading_names"; notes_follow: boolean }
  /** `from`: `null` for the usual kind, which is decided when it starts. */
  | { kind: "writing_notes"; from: NotesFrom | null }
  /** The video is replaced by its audio, or one left from that is removed. */
  | { kind: "keeping_audio" }
  /** It goes to the Trash or is deleted permanently. */
  | { kind: "deleting" };

export interface MeetingDetail {
  meeting: Meeting;
  dir: string;
  /** Space the meeting's folder takes, and the video's part of it. */
  size: { total_bytes: number; video_bytes: number };
  left_video: LeftVideo | null;
  media_path: string | null;
  transcript: Transcript | null;
  /** Every version of every kind, the oldest first. */
  notes: NotesVersion[];
  /** What notes come from by themselves, as after a new transcript. */
  usual_notes: NotesFrom;
  /** What the main notes are written from again. */
  notes_again: NotesFrom;
  /** What the app does with it, waiting or running. */
  work: MeetingWork | null;
  estimated_cost_usd: number | null;
  stt_provider: string | null;
  /** The model that made the transcript tells voices apart. */
  labels_speakers: boolean | null;
}

export interface SearchHit {
  meeting_id: string;
  title: string;
  started_at_ms: number;
  start_ms: number | null;
  speaker: string | null;
  snippet: string;
}

export type ConfigPatch = Partial<{
  theme: Theme;
  auto_transcribe: boolean;
  auto_summarize: boolean;
  name_speakers_from_video: boolean;
  transcription_provider: string | null;
  transcription_model: string | null;
  transcription_language: string | null;
  transcription_fallback: boolean;
  summary_provider: string | null;
  summary_model: string | null;
  summary_base_url: string | null;
  summary_template: string;
  summary_language: string | null;
  summary_fallback: boolean;
  check_for_updates: boolean;
  install_updates: boolean;
}>;

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  updateConfig: (patch: ConfigPatch) => invoke<Config>("update_config", { patch }),
  setApiKey: (provider: string, key: string) => invoke<void>("set_api_key", { provider, key }),
  deleteApiKey: (provider: string) => invoke<void>("delete_api_key", { provider }),
  /** Returns how many recordings stayed in the old folder. */
  setLibrary: (path: string, change: "use" | "move") =>
    invoke<number>("set_library", { path, change }),
  listMeetings: (source?: string) =>
    invoke<MeetingCard[]>("list_meetings", { source: source ?? null }),
  getMeeting: (id: string) => invoke<MeetingDetail>("get_meeting", { id }),
  renameMeeting: (id: string, title: string) => invoke<void>("rename_meeting", { id, title }),
  /** Dates an imported meeting by when it was recorded (ISO). */
  setMeetingDate: (id: string, startedAt: string) =>
    invoke<void>("set_meeting_date", { id, startedAt }),
  renameSpeaker: (id: string, speaker: string, name: string) =>
    invoke<void>("rename_speaker", { id, speaker, name }),
  /** Makes `from` the same person as `into` ("unknown": lines without a speaker). */
  mergeSpeakers: (id: string, from: string, into: string) =>
    invoke<void>("merge_speakers", { id, from, into }),
  /** Undoes the merge of `speaker` into another one. */
  separateSpeakers: (id: string, speaker: string) =>
    invoke<void>("separate_speakers", { id, speaker }),
  /** Reads the speakers' names from the meeting's video. */
  nameSpeakers: (id: string) => invoke<void>("name_speakers", { id }),
  /** Older video meetings whose speakers were never named from the video. */
  namingBacklog: () => invoke<NamingBacklog>("naming_backlog"),
  /** Reads them all, one at a time, each for review; returns how many were queued. */
  nameSpeakersInLibrary: () => invoke<number>("name_speakers_in_library"),
  /** Applies what the user kept from a meeting's review of names. */
  applyNames: (id: string, choice: NamesChoice, rewriteNotes: boolean) =>
    invoke<void>("apply_names", { id, choice, rewriteNotes }),
  /** The review's frames, as data URLs. */
  namesReviewFrames: (id: string) =>
    invoke<{ file: string; url: string }[]>("names_review_frames", { id }),
  deleteMeeting: (id: string) => invoke<Deleted>("delete_meeting", { id }),
  /** Only once the user knows that nothing brings it back. */
  deleteMeetingPermanently: (id: string) => invoke<void>("delete_meeting_permanently", { id }),
  /** Returns the tag as saved, in the library's spelling if it has one. */
  addMeetingTag: (id: string, tag: string) => invoke<string>("add_meeting_tag", { id, tag }),
  removeMeetingTag: (id: string, tag: string) => invoke<void>("remove_meeting_tag", { id, tag }),
  /** Renames a tag everywhere (onto an existing tag: merges). Returns the new name. */
  renameTag: (from: string, to: string) => invoke<string>("rename_tag", { from, to }),
  /** Removes a tag from every meeting; returns how many had it. */
  deleteTag: (tag: string) => invoke<number>("delete_tag", { tag }),
  revealMeeting: (id: string) => invoke<void>("reveal_meeting", { id }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
  transcribe: (id: string) => invoke<void>("transcribe", { id }),
  /** Stops showing a failed or missing transcript as a problem. */
  skipTranscription: (id: string) => invoke<void>("skip_transcription", { id }),
  /** Writes notes; earlier ones of the same kind stay as versions. */
  summarize: (id: string, from: NotesFrom) => invoke<void>("summarize", { id, from }),
  /** Deletes the version written `at` that time, for good. */
  deleteNotes: (id: string, at: string) => invoke<void>("delete_notes", { id, at }),
  /** Makes the notes by these instructions the first ones of a template. */
  notesToTemplate: (id: string, instructions: string, template: string) =>
    invoke<void>("notes_to_template", { id, instructions, template }),
  /** Forgets instructions that gave no notes. */
  discardInstructions: (id: string) => invoke<void>("discard_instructions", { id }),
  importFiles: (paths: string[], moveFiles: boolean) =>
    invoke<number>("import_files", { paths, moveFiles }),
  search: (query: string, filter: LibraryFilter) =>
    invoke<SearchHit[]>("search", {
      query,
      tag: typeof filter === "object" ? filter.tag : null,
      source: filter === "recorded" || filter === "imported" ? filter : null,
    }),
  exportTranscript: (id: string, format: string, path: string) =>
    invoke<void>("export_transcript", { id, format, path }),
  retryFailedRecordings: () => invoke<void>("retry_failed_recordings"),
  /** Returns its id; an empty one asks for a new template. */
  saveTemplate: (t: { id: string; name: string; description: string; prompt: string }) =>
    invoke<string>("save_template", t),
  deleteTemplate: (id: string) => invoke<void>("delete_template", { id }),
  getLaunchAtLogin: () => invoke<boolean>("get_launch_at_login"),
  setLaunchAtLogin: (enabled: boolean) => invoke<void>("set_launch_at_login", { enabled }),
  usageSummary: (period: UsagePeriod) => invoke<UsageView>("usage_summary", { period }),
  setBudget: (budgetUsd: number | null, pause: boolean) =>
    invoke<void>("set_budget", { budgetUsd, pause }),
  waveform: (id: string) => invoke<Waveform>("waveform", { id }),
  agentClients: () => invoke<AgentClient[]>("agent_clients"),
  otherAgents: () => invoke<OtherAgent[]>("other_agents"),
  connectAgent: (id: AgentClientId) => invoke<AgentClient[]>("connect_agent", { id }),
  disconnectAgent: (id: AgentClientId) => invoke<AgentClient[]>("disconnect_agent", { id }),
  /** Opens the app's own install window (Claude's extension, Cursor's link). */
  openAgentInstaller: (id: AgentClientId) => invoke<void>("open_agent_installer", { id }),
  /** Writes Claude's extension file and returns its path. */
  agentExtensionFile: () => invoke<string>("agent_extension_file"),
  audioOnlyEstimate: (id: string) => invoke<AudioOnlyEstimate>("audio_only_estimate", { id }),
  keepAudioOnly: (id: string) => invoke<KeptAudio>("keep_audio_only", { id }),
  /** Tries the Trash again for videos that keeping audio only left. */
  trashLeftVideos: (ids: string[]) => invoke<RemovedVideos>("trash_left_videos", { ids }),
  /** Only after the user was told that nothing brings them back, and said yes. */
  deleteLeftVideosPermanently: (ids: string[]) =>
    invoke<RemovedVideos>("delete_left_videos_permanently", { ids }),
  storageSummary: (olderThanDays: number) =>
    invoke<StorageView>("storage_summary", { olderThanDays }),
  keepAudioOnlyOlderThan: (days: number) => invoke<number>("keep_audio_only_older_than", { days }),
  setAutoAudioOnly: (days: number | null, runNow: boolean) =>
    invoke<number>("set_auto_audio_only", { days, runNow }),
};

export interface NamingBacklog {
  meetings: number;
}

/** Loudness overview of a meeting's audio, for the player. */
export interface Waveform {
  duration_ms: number;
  /** 0..1, evenly spread over the duration. */
  peaks: number[];
}

/** What came of moving a meeting or its video to the Trash. Unless it is
 * `in_trash`, it is where it was, because the Trash can't take it. */
export type Deleted = "in_trash" | "no_trash" | "does_not_fit";
export type Refused = Exclude<Deleted, "in_trash">;

/** A video that its meeting no longer uses: keeping audio only could not move
 * it to the Trash. */
export interface LeftVideo {
  /** The meeting's id. */
  id: string;
  bytes: number;
}

/** What came of removing such videos. */
export interface RemovedVideos {
  removed: number;
  removed_bytes: number;
  /** Were not there any more. */
  gone: number;
  /** Still there: the Trash can't take them. */
  refused: { id: string; why: Refused }[];
  /** Still there for another reason; `error` is the first one. */
  failed: number;
  error: string | null;
}

export interface AudioOnlyEstimate {
  video_bytes: number;
  /** Expected size of the audio file. */
  audio_bytes: number;
}

export interface KeptAudio {
  video_bytes: number;
  audio_bytes: number;
  /** Unless it is `in_trash`, the video is still in the meeting's folder;
   * `null`: for the reason in `error`, which may pass. */
  video: Deleted | null;
  error: string | null;
}

export interface LibraryUsage {
  total_bytes: number;
  meetings: number;
  /** Space taken by video files, `left_videos` among them. */
  video_bytes: number;
  video_meetings: number;
  left_videos: LeftVideo[];
}

export interface StorageView {
  library: string | null;
  usage: LibraryUsage | null;
  older_count: number;
  older_bytes: number;
  auto_days: number | null;
  running: boolean;
}

/** Payload of the `import-progress` event; `null` when an import is over. */
export interface ImportProgress {
  file: string;
  /** Counted from 1. */
  number: number;
  total: number;
  /** The file is made playable first, which can take minutes. */
  converting: boolean;
}

/** Payload of the `audio-only-progress` event. */
export interface AudioOnlyProgress {
  done: number;
  total: number;
}

/** Payload of the `audio-only-done` event. */
export interface AudioOnlyDone {
  converted: number;
  failed: number;
  trashed_bytes: number;
  not_trashed: number;
  automatic: boolean;
}

/** URL the webview can load for a local file inside the library. */
export function fileUrl(path: string): string {
  return convertFileSrc(path);
}

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}
