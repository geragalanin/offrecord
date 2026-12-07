import { convertFileSrc, invoke } from "@tauri-apps/api/core";

// Types mirror the Rust commands in src-tauri/src/commands.rs and
// crates/offrecord-core (snake_case, as serialized by serde).

export type Theme = "system" | "light" | "dark";
export type StageStatus = "pending" | "running" | "done" | "failed" | "skipped";

export interface Config {
  library_dir: string | null;
  theme: Theme;
  auto_transcribe: boolean;
  auto_summarize: boolean;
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
}

export interface ChainItem {
  provider: string;
  name: string;
  model: string;
}

export interface Template {
  id: string;
  name: string;
  description: string;
  prompt: string;
  builtin: boolean;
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
  failed_recordings: string[];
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
  summarize: StageStatus;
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

export interface Speaker {
  name: string;
  is_me?: boolean;
}

export interface Meeting {
  id: string;
  title: string;
  title_is_custom?: boolean;
  source: "recorded" | "imported";
  platform?: string;
  meeting_url?: string;
  started_at: string;
  ended_at?: string;
  duration_ms?: number;
  media?: { kind: "video" | "audio"; file: string; width?: number; height?: number };
  tracks?: { mic: string; remote: string };
  thumbnail?: string;
  language?: string;
  participants?: { name: string; id?: string; is_self?: boolean }[];
  speakers?: Record<string, Speaker>;
  stages: { finalize: Stage; transcribe: Stage; summarize: Stage };
  recording?: { interrupted?: boolean; mic_captured?: boolean };
  import?: { original_path: string; imported_at: string; mode: string };
  transcription?: ProviderInfo;
  summary?: ProviderInfo;
}

export interface Segment {
  start_ms: number;
  end_ms: number;
  speaker?: string;
  text: string;
}

export interface Transcript {
  language?: string;
  provider: string;
  model: string;
  segments: Segment[];
}

export interface ActionItem {
  task: string;
  owner: string;
  due: string;
  timestamp: string;
}

export interface Notes {
  title: string;
  overview: string;
  notes_markdown: string;
  action_items: ActionItem[];
}

export interface MeetingDetail {
  meeting: Meeting;
  dir: string;
  media_path: string | null;
  transcript: Transcript | null;
  notes: Notes | null;
  summary_markdown: string | null;
  busy: boolean;
  estimated_cost_usd: number | null;
  stt_provider: string | null;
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
}>;

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  updateConfig: (patch: ConfigPatch) => invoke<Config>("update_config", { patch }),
  setApiKey: (provider: string, key: string) => invoke<void>("set_api_key", { provider, key }),
  deleteApiKey: (provider: string) => invoke<void>("delete_api_key", { provider }),
  setLibrary: (path: string, change: "use" | "move") =>
    invoke<Config>("set_library", { path, change }),
  listMeetings: (source?: string) =>
    invoke<MeetingCard[]>("list_meetings", { source: source ?? null }),
  getMeeting: (id: string) => invoke<MeetingDetail>("get_meeting", { id }),
  renameMeeting: (id: string, title: string) => invoke<void>("rename_meeting", { id, title }),
  renameSpeaker: (id: string, speaker: string, name: string) =>
    invoke<void>("rename_speaker", { id, speaker, name }),
  deleteMeeting: (id: string) => invoke<void>("delete_meeting", { id }),
  revealMeeting: (id: string) => invoke<void>("reveal_meeting", { id }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
  transcribe: (id: string) => invoke<void>("transcribe", { id }),
  summarize: (id: string, template?: string) =>
    invoke<void>("summarize", { id, template: template ?? null }),
  importFiles: (paths: string[], moveFiles: boolean) =>
    invoke<number>("import_files", { paths, moveFiles }),
  search: (query: string) => invoke<SearchHit[]>("search", { query }),
  exportTranscript: (id: string, format: string, path: string) =>
    invoke<void>("export_transcript", { id, format, path }),
  retryFailedRecordings: () => invoke<void>("retry_failed_recordings"),
  saveTemplate: (t: { id: string; name: string; description: string; prompt: string }) =>
    invoke<void>("save_template", t),
  deleteTemplate: (id: string) => invoke<void>("delete_template", { id }),
  getLaunchAtLogin: () => invoke<boolean>("get_launch_at_login"),
  setLaunchAtLogin: (enabled: boolean) => invoke<void>("set_launch_at_login", { enabled }),
};

/** URL the webview can load for a local file inside the library. */
export function fileUrl(path: string): string {
  return convertFileSrc(path);
}

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}
