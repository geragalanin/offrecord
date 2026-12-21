import { useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  ArrowRight,
  Check,
  ChevronDown,
  ExternalLink,
  FolderOpen,
  KeyRound,
  Plus,
  ScanFace,
  Trash2,
} from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import {
  Badge,
  Button,
  CopyButton,
  clsx,
  Dialog,
  Field,
  Input,
  Notice,
  type Option,
  Segmented,
  Select,
  Switch,
  Textarea,
} from "../components/ui";
import { mcpConfig, setupPrompt } from "../lib/agents";
import {
  type AgentClient,
  type AgentClientId,
  type AppInfo,
  api,
  type ChainItem,
  type ConfigPatch,
  errorText,
  type ProviderView,
  type Template,
  type Theme,
} from "../lib/api";
import { keys, useNamingBacklog } from "../lib/data";
import { either, formatAgo, formatDateTime, LANGUAGES } from "../lib/format";
import { isEnter } from "../lib/keys";
import { aboutTemplate } from "../lib/notes";
import type { Router, SettingsSection } from "../lib/route";
import { RELEASES_URL, type UpdateStatus, updatesApi, useUpdateStatus } from "../lib/updates";
import { CallsSettings } from "./CallsSettings";
import { StorageSettings } from "./StorageSettings";

const SECTIONS: { id: SettingsSection; label: string }[] = [
  { id: "general", label: "General" },
  { id: "storage", label: "Storage" },
  { id: "keys", label: "API keys" },
  { id: "transcription", label: "Transcription" },
  { id: "notes", label: "AI notes" },
  { id: "templates", label: "Templates" },
  { id: "calls", label: "Calls" },
  { id: "extension", label: "Chrome extension" },
  { id: "agents", label: "Agents (MCP)" },
  { id: "about", label: "About" },
];

const CUSTOM = "__custom__";

/** After a change here. The pages of meetings say what theirs would be made with. */
function useRefresh() {
  const client = useQueryClient();
  return async () => {
    const changed = [keys.app, ["meeting"]];
    await Promise.all(changed.map((queryKey) => client.invalidateQueries({ queryKey })));
  };
}

function Section({
  title,
  description,
  children,
}: {
  title: string;
  description?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="max-w-2xl">
      <h1 className="text-xl font-semibold tracking-tight">{title}</h1>
      {description ? <p className="mt-1 text-[13px] text-fg-muted">{description}</p> : null}
      <div className="mt-6">{children}</div>
    </div>
  );
}

function Chain({ items, error }: { items: ChainItem[]; error: string | null }) {
  if (error) return <Notice tone="danger">{error}</Notice>;
  return (
    <div className="flex flex-wrap items-center gap-1.5 text-[13px]">
      <span className="text-fg-muted">Order:</span>
      {items.map((c, i) => (
        <span key={c.provider} className="inline-flex items-center gap-1.5">
          {i > 0 ? <ArrowRight className="h-3 w-3 text-fg-subtle" /> : null}
          <Badge className={i === 0 ? "border-border-strong text-fg" : undefined}>
            {c.name} · {c.model}
          </Badge>
        </span>
      ))}
    </div>
  );
}

// ---------- general ----------

function LibraryFolder({ info }: { info: AppInfo }) {
  const refresh = useRefresh();
  const [pending, setPending] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [left, setLeft] = useState<string | null>(null);
  const current = info.config.library_dir;

  const choose = async () => {
    const picked = await open({ directory: true, title: "Choose the library folder" });
    if (typeof picked === "string") {
      setError(null);
      setPending(picked);
    }
  };
  const apply = async (change: "use" | "move") => {
    if (!pending) return;
    setBusy(true);
    setError(null);
    setLeft(null);
    try {
      const count = await api.setLibrary(pending, change);
      if (count) {
        setLeft(
          `${count === 1 ? "1 recording" : `${count} recordings`} changed during the move or could not be deleted. The newest version is still in ${current}.`,
        );
      }
      setPending(null);
      await refresh();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const warnLocation =
    pending &&
    /\/(Documents|Desktop|Library\/Mobile Documents|Dropbox|Google Drive|OneDrive)(\/|$)/i.test(
      pending,
    );

  return (
    <>
      <Field
        label="Library folder"
        hint={<span className="selectable break-all">{current ?? "Not set"}</span>}
      >
        {current ? (
          <Button size="icon" onClick={() => void api.revealPath(current)} title="Show in Finder">
            <FolderOpen className="h-3.5 w-3.5" />
          </Button>
        ) : null}
        <Button onClick={() => void choose()} disabled={info.recording}>
          Change…
        </Button>
      </Field>
      {info.recording ? (
        <Notice className="mb-2">
          You can change the folder after the current recording ends.
        </Notice>
      ) : null}
      {left ? <Notice className="selectable mb-2 wrap-anywhere">{left}</Notice> : null}
      <Dialog
        open={pending !== null}
        // Stays until a move is done: nothing would stop it, and an error
        // would show in a closed dialog.
        onOpenChange={(o) => !o && !busy && setPending(null)}
        title="Change the library folder"
        description={<span className="selectable break-all">{pending}</span>}
        footer={
          <>
            <Button disabled={busy} onClick={() => setPending(null)}>
              Cancel
            </Button>
            {current ? (
              <Button loading={busy} onClick={() => void apply("use")}>
                Start a new library
              </Button>
            ) : null}
            <Button
              variant="primary"
              loading={busy}
              onClick={() => void apply(current ? "move" : "use")}
            >
              {current ? "Move my recordings" : "Use this folder"}
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-2 text-[13px] text-fg-muted">
          {current ? (
            <>
              <p>
                <b className="text-fg">Move my recordings</b> moves every meeting from the current
                folder into the new one.
              </p>
              <p>
                <b className="text-fg">Start a new library</b> leaves the current folder as it is.
                If the new folder already holds Offrecord meetings, they appear in the app.
              </p>
            </>
          ) : null}
          {warnLocation ? (
            <Notice>
              Folders in Documents, Desktop or cloud drives can be synced or protected by macOS.
              Large video files sync slowly; a folder like ~/Offrecord avoids that.
            </Notice>
          ) : null}
          {busy && current ? (
            <Notice>Moving to another disk can take a while. Keep Offrecord open.</Notice>
          ) : null}
          {error ? <Notice tone="danger">{error}</Notice> : null}
        </div>
      </Dialog>
    </>
  );
}

function LaunchAtLogin() {
  const [enabled, setEnabled] = useState<boolean | null>(null);
  useEffect(() => {
    void api.getLaunchAtLogin().then(setEnabled);
  }, []);
  return (
    <Field
      label="Open at login"
      hint="Offrecord runs in the menu bar: closing the window keeps it finishing and processing recordings. Quit from the menu bar icon."
    >
      <Switch
        checked={enabled ?? false}
        disabled={enabled === null}
        label="Open at login"
        onChange={async (v) => {
          setEnabled(v);
          await api.setLaunchAtLogin(v).catch(() => setEnabled(!v));
        }}
      />
    </Field>
  );
}

function General({ info, patch }: { info: AppInfo; patch: (p: ConfigPatch) => void }) {
  const c = info.config;
  return (
    <Section title="General">
      <LibraryFolder info={info} />
      <Field label="Appearance">
        <Segmented<Theme>
          value={c.theme}
          onChange={(theme) => patch({ theme })}
          options={[
            { value: "system", label: "System" },
            { value: "light", label: "Light" },
            { value: "dark", label: "Dark" },
          ]}
        />
      </Field>
      <LaunchAtLogin />
      <Field
        label="Transcribe new recordings automatically"
        hint="Uses your speech-to-text provider after each call or import."
      >
        <Switch
          checked={c.auto_transcribe}
          onChange={(v) => patch({ auto_transcribe: v })}
          label="Auto-transcribe"
        />
      </Field>
      <Field label="Write notes automatically" hint="After a meeting is transcribed.">
        <Switch
          checked={c.auto_summarize}
          onChange={(v) => patch({ auto_summarize: v })}
          label="Auto notes"
        />
      </Field>
      <Field
        label="Name speakers from the video"
        hint="After a video meeting is transcribed, and before its notes are written, a few frames go to your AI notes provider to read who is talking. Speakers it shows as one person are merged, and one it shows as several is split."
      >
        <Switch
          checked={c.name_speakers_from_video}
          onChange={(v) => patch({ name_speakers_from_video: v })}
          label="Name speakers from the video"
        />
      </Field>
      <NameOlderMeetings info={info} />
    </Section>
  );
}

const meetings = (n: number) => (n === 1 ? "1 meeting" : `${n} meetings`);

/**
 * Names the speakers of video meetings transcribed before naming from the
 * video existed (or while it was off, or when it failed), all at once.
 */
function NameOlderMeetings({ info }: { info: AppInfo }) {
  const { data } = useNamingBacklog();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const n = data?.meetings ?? 0;
  if (!n && !result) return null;

  const start = async () => {
    setBusy(true);
    setError(null);
    try {
      const queued = await api.nameSpeakersInLibrary();
      setResult(
        queued
          ? `Reading names in ${meetings(queued)}, one at a time. Those with new names wait for your review under Names to review in the sidebar.`
          : "Nothing to read: these meetings are being processed.",
      );
      setConfirm(false);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <Field
        label="Older video meetings"
        hint={
          n
            ? `${meetings(n)} with video ${n === 1 ? "has" : "have"} no speaker names from the video yet.`
            : "None left to name."
        }
      >
        <Button disabled={!n || !!info.llm_error} onClick={() => setConfirm(true)}>
          <ScanFace className="h-3.5 w-3.5" />
          Name speakers…
        </Button>
      </Field>
      {info.llm_error && n ? <Notice tone="danger">{info.llm_error}</Notice> : null}
      {result ? <Notice>{result}</Notice> : null}
      <Dialog
        open={confirm}
        onOpenChange={setConfirm}
        title={`Name speakers in ${meetings(n)}?`}
        description="A few frames of each video go to your AI notes provider, one meeting at a time, in the background. Nothing changes until you review each meeting's names and apply them."
        footer={
          <>
            <Button onClick={() => setConfirm(false)}>Cancel</Button>
            <Button variant="primary" loading={busy} onClick={() => void start()}>
              Read names
            </Button>
          </>
        }
      >
        {error ? <Notice tone="danger">{error}</Notice> : null}
      </Dialog>
    </>
  );
}

// ---------- keys ----------

function KeyDialog({ provider, onClose }: { provider: ProviderView | null; onClose: () => void }) {
  const refresh = useRefresh();
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The dialog stays in the page between providers: a key typed for one must
  // not be offered to the next.
  // biome-ignore lint/correctness/useExhaustiveDependencies: on every change of the provider
  useEffect(() => {
    setKey("");
    setError(null);
  }, [provider?.id]);
  const saveKey = async () => {
    if (!provider) return;
    setBusy(true);
    setError(null);
    try {
      await api.setApiKey(provider.id, key);
      setKey("");
      await refresh();
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog
      open={provider !== null}
      onOpenChange={(o) => {
        if (!o) {
          setKey("");
          onClose();
        }
      }}
      title={`${provider?.name ?? ""} API key`}
      description="Stored in your system keychain. It is only sent to this provider."
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!key.trim()}
            onClick={() => void saveKey()}
          >
            Save key
          </Button>
        </>
      }
    >
      <Input
        autoFocus
        type="password"
        value={key}
        onChange={(e) => setKey(e.target.value)}
        onKeyDown={(e) => isEnter(e) && key.trim() && void saveKey()}
        placeholder="Paste your key"
      />
      {provider?.key_url ? (
        <button
          type="button"
          onClick={() => void openUrl(provider.key_url)}
          className="mt-2 inline-flex items-center gap-1 text-[12px] text-fg-muted hover:text-fg"
        >
          Get a key <ExternalLink className="h-3 w-3" />
        </button>
      ) : null}
      {error ? (
        <Notice tone="danger" className="mt-3">
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

export function ApiKeys({ info }: { info: AppInfo }) {
  const refresh = useRefresh();
  const [editing, setEditing] = useState<ProviderView | null>(null);
  const keyed = info.providers.filter((p) => p.needs_key);
  return (
    <>
      <div className="flex flex-col">
        {keyed.map((p) => (
          <Field
            key={p.id}
            label={p.name}
            hint={
              p.stt_models.length && p.llm_models.length
                ? "Transcription and notes"
                : p.stt_models.length
                  ? "Transcription"
                  : "Notes"
            }
          >
            {p.has_key ? (
              <>
                <span className="inline-flex items-center gap-1 text-[12px] text-success">
                  <Check className="h-3.5 w-3.5" /> Added
                </span>
                <Button size="sm" onClick={() => setEditing(p)}>
                  Replace
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`Remove ${p.name} key`}
                  onClick={async () => {
                    await api.deleteApiKey(p.id);
                    await refresh();
                  }}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </>
            ) : (
              <Button size="sm" onClick={() => setEditing(p)}>
                <KeyRound className="h-3.5 w-3.5" /> Add key
              </Button>
            )}
          </Field>
        ))}
      </div>
      <KeyDialog provider={editing} onClose={() => setEditing(null)} />
    </>
  );
}

// ---------- provider pickers ----------

function ModelPicker({
  models,
  value,
  onChange,
}: {
  models: string[];
  value: string | null;
  onChange: (v: string | null) => void;
}) {
  const custom = value != null && !models.includes(value);
  const [draft, setDraft] = useState(custom ? (value ?? "") : "");
  const [showCustom, setShowCustom] = useState(custom);
  const options: Option[] = [
    { value: "", label: models[0] ? `Default (${models[0]})` : "Default" },
    ...models.slice(1).map((m) => ({ value: m, label: m })),
    { value: CUSTOM, label: "Other model…" },
  ];
  return (
    <div className="flex items-center gap-2">
      <Select
        ariaLabel="Model"
        // The default may also have been chosen by name, when it was not the default.
        value={showCustom ? CUSTOM : value === models[0] ? "" : (value ?? "")}
        onChange={(v) => {
          if (v === CUSTOM) setShowCustom(true);
          else {
            setShowCustom(false);
            onChange(v || null);
          }
        }}
        options={options}
        // Beside the field, only as wide as "Other model…": both have to fit
        // the smallest window, and ids like "anthropic/claude-sonnet-5.5" are long.
        className={showCustom ? "w-40" : "w-56"}
      />
      {showCustom ? (
        <Input
          value={draft}
          placeholder="model id"
          onChange={(e) => setDraft(e.target.value)}
          onBlur={() => onChange(draft.trim() || null)}
          onKeyDown={(e) => isEnter(e) && onChange(draft.trim() || null)}
          className="w-60"
        />
      ) : null}
    </div>
  );
}

function providerOptions(info: AppInfo, kind: "stt" | "llm"): Option[] {
  const list = info.providers.filter(
    (p) =>
      (kind === "stt" ? p.stt_models.length : true) &&
      (kind === "llm" ? p.llm_models.length || !p.needs_key : true),
  );
  return [
    { value: "", label: "Auto", hint: "Best provider you have a key for" },
    ...list.map((p) => ({
      value: p.id,
      label: p.name,
      hint: p.has_key ? undefined : "Add a key first",
      disabled: !p.has_key,
    })),
  ];
}

function Transcription({ info, patch }: { info: AppInfo; patch: (p: ConfigPatch) => void }) {
  const t = info.config.transcription;
  const chosen = info.providers.find((p) => p.id === t.provider);
  const first = info.stt_chain[0];
  const able = info.providers.filter((p) => p.labels_speakers && p.id !== first?.provider);
  const ready = able.filter((p) => p.has_key);
  const byVideo = info.config.name_speakers_from_video && !info.llm_error;
  return (
    <Section
      title="Transcription"
      description="Speech to text. Audio is sent only to the providers below, in this order, with your keys."
    >
      <div className="mb-4">
        <Chain items={info.stt_chain} error={info.stt_error} />
      </div>
      <Field
        label="Provider"
        hint="Auto picks OpenRouter (ElevenLabs Scribe v2), then xAI, then OpenAI, from the keys you added. OpenAI comes last because it doesn't tell voices apart."
      >
        <Select
          ariaLabel="Transcription provider"
          value={t.provider ?? ""}
          onChange={(v) => patch({ transcription_provider: v || null })}
          options={providerOptions(info, "stt")}
          className="w-56"
        />
      </Field>
      {chosen ? (
        <Field label="Model">
          <ModelPicker
            key={chosen.id}
            models={chosen.stt_models}
            value={t.model}
            onChange={(v) => patch({ transcription_model: v })}
          />
        </Field>
      ) : null}
      <Field label="Language" hint="Auto-detect handles meetings that switch languages.">
        <Select
          ariaLabel="Language"
          value={t.language ?? ""}
          onChange={(v) => patch({ transcription_language: v || null })}
          options={[
            { value: "", label: "Auto-detect" },
            ...LANGUAGES.map(([value, label]) => ({ value, label })),
          ]}
          className="w-56"
        />
      </Field>
      <Field
        label="Use another provider if this one fails"
        hint="For example when a key is out of balance or the service is down."
      >
        <Switch
          checked={t.fallback}
          onChange={(v) => patch({ transcription_fallback: v })}
          label="Fallback"
        />
      </Field>
      {first && !first.labels_speakers ? (
        <Notice className="mt-4">
          {first.name} writes down what is said but doesn't tell voices apart.{" "}
          {byVideo
            ? "Offrecord finds your own lines by the microphone and names others where the video clearly shows who talks. The rest of them are “Others”, and imported files get times but no speakers. For separate speakers, "
            : "Offrecord finds your own lines by the microphone. Several people on the call are all “Others”, and imported files get times but no speakers. For separate speakers, "}
          {ready.length
            ? `choose ${either(ready.map((p) => p.name))} above`
            : `add a key for ${either(able.map((p) => p.name))}`}
          .
        </Notice>
      ) : null}
    </Section>
  );
}

function Notes({ info, patch }: { info: AppInfo; patch: (p: ConfigPatch) => void }) {
  const s = info.config.summary;
  const chosen = info.providers.find((p) => p.id === s.provider);
  const local = chosen && !chosen.needs_key;
  const [baseUrl, setBaseUrl] = useState(s.base_url ?? "");
  return (
    <Section
      title="AI notes"
      description="Summaries, decisions and action items written from the transcript."
    >
      <div className="mb-4">
        <Chain items={info.llm_chain} error={info.llm_error} />
      </div>
      <Field
        label="Provider"
        hint="Auto picks Claude, then OpenAI, Grok, Gemini, OpenRouter. Choose one to pick its model, for example Claude Opus."
      >
        <Select
          ariaLabel="Notes provider"
          value={s.provider ?? ""}
          onChange={(v) => patch({ summary_provider: v || null })}
          options={providerOptions(info, "llm")}
          className="w-56"
        />
      </Field>
      {chosen ? (
        <Field label="Model">
          <ModelPicker
            key={chosen.id}
            models={chosen.llm_models}
            value={s.model}
            onChange={(v) => patch({ summary_model: v })}
          />
        </Field>
      ) : null}
      {local ? (
        <Field label="Server address" hint="OpenAI-compatible endpoint of your local model server.">
          <Input
            value={baseUrl}
            placeholder={
              chosen?.id === "ollama" ? "http://127.0.0.1:11434/v1" : "http://127.0.0.1:1234/v1"
            }
            onChange={(e) => setBaseUrl(e.target.value)}
            onBlur={() => patch({ summary_base_url: baseUrl.trim() || null })}
            className="w-64"
          />
        </Field>
      ) : null}
      <Field label="Default template">
        <Select
          ariaLabel="Default template"
          value={s.template}
          onChange={(v) => patch({ summary_template: v })}
          options={info.templates.map((t) => ({ value: t.id, label: t.name }))}
          className="w-56"
        />
      </Field>
      <Field label="Notes language">
        <Select
          ariaLabel="Notes language"
          value={s.language ?? ""}
          onChange={(v) => patch({ summary_language: v || null })}
          options={[
            { value: "", label: "Same as the meeting" },
            ...LANGUAGES.map(([value, label]) => ({ value, label })),
          ]}
          className="w-56"
        />
      </Field>
      <Field label="Use another provider if this one fails">
        <Switch
          checked={s.fallback}
          onChange={(v) => patch({ summary_fallback: v })}
          label="Fallback"
        />
      </Field>
    </Section>
  );
}

// ---------- templates ----------

/** What the editor has of a template. */
type Edited = Pick<Template, "id" | "name" | "description" | "prompt">;
/** Without an id the backend makes one up that no template has. */
const NEW_TEMPLATE: Edited = { id: "", name: "", description: "", prompt: "" };
/**
 * What was typed into the editor and not saved, by the template's id. It stays
 * when the editor is closed by accident.
 */
const edits = new Map<string, Edited>();

function Templates({ info }: { info: AppInfo }) {
  const refresh = useRefresh();
  const [editing, setEditing] = useState<Edited | null>(null);
  const [deleting, setDeleting] = useState<Template | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const edit = ({ id, name, description, prompt }: Edited) => {
    setError(null);
    setEditing(edits.get(id) ?? { id, name, description, prompt });
  };
  const change = (part: Partial<Edited>) => {
    if (!editing) return;
    const next = { ...editing, ...part };
    edits.set(next.id, next);
    setEditing(next);
  };
  /** Closes the editor for good: it was saved, or the user wants none of it. */
  const finish = () => {
    if (editing) edits.delete(editing.id);
    setEditing(null);
  };
  const saveTemplate = async () => {
    if (!editing || busy) return;
    setBusy(true);
    setError(null);
    try {
      await api.saveTemplate(editing);
      finish();
      await refresh();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Section
      title="Templates"
      description="What the AI notes should contain. Change a built-in template or write your own."
    >
      <div className="mb-4">
        <Button onClick={() => edit(NEW_TEMPLATE)}>
          <Plus className="h-3.5 w-3.5" /> New template
        </Button>
      </div>
      {info.templates.map((t) => (
        <Field key={t.id} label={t.name} hint={aboutTemplate(t)}>
          {t.builtin ? <Badge>Built-in</Badge> : t.customized ? <Badge>Customized</Badge> : null}
          <Button size="sm" onClick={() => edit(t)}>
            {t.builtin ? "Customize" : "Edit"}
          </Button>
          {!t.builtin ? (
            <Button
              size="sm"
              variant="ghost"
              aria-label={`Delete ${t.name}`}
              onClick={() => setDeleting(t)}
            >
              <Trash2 className="h-3.5 w-3.5" />
            </Button>
          ) : null}
        </Field>
      ))}
      <Dialog
        open={editing !== null}
        onOpenChange={(open) => {
          if (!open && !busy) setEditing(null);
        }}
        title={editing?.id ? "Edit template" : "New template"}
        width="max-w-xl"
        footer={
          <>
            <Button onClick={finish} disabled={busy}>
              Cancel
            </Button>
            <Button variant="primary" loading={busy} onClick={() => void saveTemplate()}>
              Save
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-3">
          <Input
            placeholder="Name"
            value={editing?.name ?? ""}
            onChange={(e) => change({ name: e.target.value })}
          />
          <Input
            placeholder="Short description"
            value={editing?.description ?? ""}
            onChange={(e) => change({ description: e.target.value })}
          />
          <Textarea
            rows={10}
            placeholder="What the notes should contain, which sections, what to focus on…"
            value={editing?.prompt ?? ""}
            onChange={(e) => change({ prompt: e.target.value })}
          />
          {error ? <Notice tone="danger">{error}</Notice> : null}
        </div>
      </Dialog>
      <DeleteTemplateDialog
        template={deleting}
        isDefault={deleting?.id === info.config.summary.template}
        onClose={() => setDeleting(null)}
      />
    </Section>
  );
}

function DeleteTemplateDialog({
  template,
  isDefault,
  onClose,
}: {
  /** `null` while it is closed. */
  template: Template | null;
  /** New meetings get notes from it. */
  isDefault: boolean;
  onClose: () => void;
}) {
  const refresh = useRefresh();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (template) setError(null);
  }, [template]);

  const run = async () => {
    if (!template) return;
    setBusy(true);
    setError(null);
    try {
      await api.deleteTemplate(template.id);
      edits.delete(template.id);
      await refresh();
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={template !== null}
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
      title={
        template?.customized
          ? `Delete your version of “${template.name}”?`
          : `Delete the template “${template?.name}”?`
      }
      description={[
        template?.customized
          ? "The built-in template comes back in its place."
          : "Its instructions will be deleted for good.",
        isDefault && !template?.customized ? "New meetings get general notes then." : "",
        "Notes that are already written stay in their meetings.",
      ]
        .filter(Boolean)
        .join(" ")}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button variant="danger" loading={busy} onClick={() => void run()}>
            Delete
          </Button>
        </>
      }
    >
      {error ? <Notice tone="danger">{error}</Notice> : null}
    </Dialog>
  );
}

// ---------- extension ----------

function Step({ n, title, children }: { n: number; title: string; children?: ReactNode }) {
  return (
    <li className="flex gap-3 border-b border-border py-4 last:border-b-0">
      <span className="tabular flex h-6 w-6 shrink-0 items-center justify-center rounded-full border border-border text-[12px] font-medium">
        {n}
      </span>
      <div className="min-w-0 flex-1 text-[13px]">
        <div className="font-medium">{title}</div>
        {children ? <div className="mt-1 text-fg-muted">{children}</div> : null}
      </div>
    </li>
  );
}

export function ExtensionGuide({ info }: { info: AppInfo }) {
  return (
    <ol>
      <Step n={1} title="Open Chrome's extensions page">
        <div className="flex items-center gap-2">
          Paste <code className="selectable rounded bg-subtle px-1">chrome://extensions</code> into
          the address bar.
          <CopyButton text="chrome://extensions" />
        </div>
      </Step>
      <Step n={2} title="Turn on Developer mode">
        The switch is in the top-right corner of that page. Leave it on: without it, Chrome switches
        the extension off when it updates.
      </Step>
      <Step n={3} title="Drag the Offrecord extension folder onto that page">
        {info.extension_dir ? (
          <>
            Show in Finder opens it inside the app. Or click “Load unpacked”, press ⌘⇧G, paste the
            path, press Return and click Select: that window doesn't look inside apps on its own.
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <Button size="sm" onClick={() => void api.revealPath(info.extension_dir as string)}>
                <FolderOpen className="h-3.5 w-3.5" /> Show in Finder
              </Button>
              <CopyButton text={info.extension_dir} label="Copy path" />
            </div>
            <code className="selectable mt-2 block truncate text-[12px] text-fg-subtle">
              {info.extension_dir}
            </code>
          </>
        ) : (
          <span>The extension folder was not found in this build.</span>
        )}
      </Step>
      <Step n={4} title="Pin Offrecord and allow the microphone">
        Pin it from the puzzle icon in Chrome's toolbar. A setup page opens after installing; allow
        the microphone there so your own voice is recorded.
      </Step>
      <Step n={5} title="Record a call">
        In a Google Meet or Microsoft Teams call in Chrome, click the Offrecord icon and press Start
        recording, or press ⌥⇧R to start at once. After that, the Record button on the call page
        starts recordings too. Any other tab can be recorded with the icon or the shortcut.
      </Step>
    </ol>
  );
}

function Extension({ info }: { info: AppInfo }) {
  return (
    <Section
      title="Chrome extension"
      description="The extension records the call tab and your microphone and hands everything to this app. No bot joins your calls."
    >
      <div className="mb-4 flex flex-wrap items-center gap-2">
        <Badge className={clsx(info.host_installed && "text-success")}>
          {info.host_installed ? "Connected to Chrome" : "Helper not installed"}
        </Badge>
        <span className="selectable text-[12px] text-fg-subtle">
          Extension ID {info.extension_id}
        </span>
      </div>
      <ExtensionGuide info={info} />
    </Section>
  );
}

// ---------- agents ----------

/** What to do next in each app: before connecting, and once connected. */
const AGENT_HINTS: Record<AgentClientId, { idle: string; connected: string }> = {
  // Without the extension, through Claude's settings file.
  claude_desktop: {
    idle: "Adds Offrecord to the Claude app's settings.",
    connected: "Quit Claude completely and open it again to load it.",
  },
  claude_code: {
    idle: "Run the copied command in Terminal. It works in every project and in the Claude app's Code tab.",
    connected: "Works in every project.",
  },
  codex: {
    idle: "Adds Offrecord to the ChatGPT desktop app, the Codex CLI and the IDE extension.",
    connected: "Restart the ChatGPT app or Codex if it's open.",
  },
  cursor: {
    idle: "Adds Offrecord to Cursor's agent.",
    connected: "Restart Cursor if it's open.",
  },
};

/** `claude mcp add` refuses a name that exists, so an update removes it first. */
function claudeCodeCommand(path: string, update: boolean) {
  const add = `claude mcp add --scope user offrecord -- "${path}"`;
  return update ? `claude mcp remove --scope user offrecord\n${add}` : add;
}

function CodeBlock({ code }: { code: string }) {
  return (
    <div className="mt-1.5 flex items-start gap-2">
      <pre className="selectable min-w-0 flex-1 overflow-x-auto rounded-md border border-border bg-bg px-2.5 py-2 font-mono text-[11px] leading-relaxed text-fg">
        {code}
      </pre>
      <CopyButton text={code} />
    </div>
  );
}

/**
 * How to add the server without Offrecord: when the app isn't found, its
 * config can't be read or changed, or a connected app doesn't show it.
 * Each way goes through the app's own settings, command or link, so it
 * keeps working if the app moves its config file.
 */
function ManualSteps({
  client,
  path,
  onShowExtension,
  onAddToConfig,
  onOpenInstaller,
}: {
  client: AgentClient;
  path: string;
  onShowExtension: () => void;
  onAddToConfig: () => void;
  onOpenInstaller: () => void;
}) {
  const { id } = client;
  const entry = `"offrecord": {\n  "command": ${JSON.stringify(path)}\n}`;
  if (client.installer) {
    return (
      <Steps
        steps={[
          "In Claude, open Settings → Desktop app → Extensions and click Manage.",
          <div key="file" className="flex flex-wrap items-center gap-2">
            <span>Drag the extension file onto that page and click Install.</span>
            <Button size="sm" onClick={onShowExtension}>
              <FolderOpen className="h-3.5 w-3.5" /> Show file
            </Button>
          </div>,
        ]}
        other={
          client.extension ? (
            "To remove Offrecord from Claude, uninstall it on the same page."
          ) : client.in_config ? null : client.error ? (
            <>
              Or add this inside <code>"mcpServers"</code> in{" "}
              <code>claude_desktop_config.json</code>, then quit Claude completely and open it
              again. Offrecord can't do it for you: {client.error}
              <CodeBlock code={entry} />
            </>
          ) : (
            <div className="flex flex-wrap items-center gap-2">
              <span>
                Or add Offrecord to Claude's settings file, then quit Claude completely and open it
                again. It works the same, without the icon.
              </span>
              <Button size="sm" onClick={onAddToConfig}>
                Add to the file
              </Button>
            </div>
          )
        }
      />
    );
  }
  // Numbered steps, then another way to do the same.
  const [steps, other]: [ReactNode[], ReactNode] =
    id === "claude_desktop"
      ? [
          [
            <>
              In Claude, open Settings → Desktop app → Extensions and click Edit config. Open{" "}
              <code>claude_desktop_config.json</code> in a text editor.
            </>,
            <>
              Add this inside <code>"mcpServers"</code>, with a comma between it and any server
              already there:
              <CodeBlock code={entry} />
            </>,
            "Save the file, quit Claude completely and open it again.",
          ],
          null,
        ]
      : id === "codex"
        ? [
            [
              "In the ChatGPT app, open Settings → Plugins → MCPs, click Add and choose Add MCP server.",
              <>
                Enter the name <code>offrecord</code>, choose STDIO and paste this into Command to
                launch, then click Save:
                <CodeBlock code={path} />
              </>,
              "Restart the ChatGPT app. Codex in Terminal and in your editor gets it too.",
            ],
            <>
              Or run this in Terminal:
              <CodeBlock code={`codex mcp add offrecord -- "${path}"`} />
            </>,
          ]
        : [
            [
              <div key="link" className="flex flex-wrap items-center gap-2">
                <Button size="sm" onClick={onOpenInstaller}>
                  <ExternalLink className="h-3.5 w-3.5" /> Add in Cursor
                </Button>
                <span>Cursor shows the server and asks to install it.</span>
              </div>,
            ],
            <>
              Or add this inside <code>"mcpServers"</code> in <code>~/.cursor/mcp.json</code> and
              restart Cursor:
              <CodeBlock code={entry} />
            </>,
          ];
  return <Steps steps={steps} other={other} />;
}

/** Numbered steps and, under a line, another way to do the same. */
function Steps({ steps, other }: { steps: ReactNode[]; other: ReactNode }) {
  return (
    <div className="mt-3 rounded-lg border border-border bg-subtle p-3 text-[12px] text-fg-muted">
      <ol className="flex flex-col gap-3">
        {steps.map((step, i) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: a fixed list of steps
          <li key={i} className="flex gap-2.5">
            {steps.length > 1 ? (
              <span className="tabular flex h-5 w-5 shrink-0 items-center justify-center rounded-full border border-border text-[11px] font-medium text-fg">
                {i + 1}
              </span>
            ) : null}
            <div className="min-w-0 flex-1 pt-0.5">{step}</div>
          </li>
        ))}
      </ol>
      {other ? <div className="mt-3 border-t border-border pt-3">{other}</div> : null}
    </div>
  );
}

/** Opens and closes the steps under a row. */
function StepsToggle({
  open,
  onToggle,
  children,
}: {
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className="mt-1 inline-flex items-center gap-1 text-[12px] text-fg-subtle hover:text-fg"
      aria-expanded={open}
      onClick={onToggle}
    >
      {children}
      <ChevronDown className={clsx("h-3.5 w-3.5", open && "rotate-180")} />
    </button>
  );
}

const CONNECT_FAILED = "Couldn't connect automatically.";

function AgentRow({
  client,
  path,
  installed,
  now,
  onChange,
  onRefresh,
}: {
  client: AgentClient;
  path: string;
  installed: boolean;
  /** When the list was read: "just now" has to age when nothing else changed. */
  now: number;
  onChange: (clients: AgentClient[]) => void;
  onRefresh: () => unknown;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [manual, setManual] = useState(false);
  // The app's install window is open; the user confirms there.
  const [waiting, setWaiting] = useState(false);
  // Apps read their settings at start, so a removed entry works until then.
  const [removed, setRemoved] = useState(false);
  /** Runs an action, shows its failure and says whether it worked. */
  const run = async (failure: string, action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setRemoved(false);
    try {
      await action();
      return true;
    } catch (e) {
      setWaiting(false);
      setError(`${failure} ${errorText(e)}`);
      return false;
    } finally {
      setBusy(false);
    }
  };
  const connected = client.connection === "connected";
  const outdated = client.connection === "outdated";
  useEffect(() => {
    if (!waiting) return;
    const timer = setInterval(onRefresh, 2000);
    return () => clearInterval(timer);
  }, [waiting, onRefresh]);
  // Connected by whatever way: an earlier failure and the steps are history.
  useEffect(() => {
    if (!connected) return;
    setWaiting(false);
    setManual(false);
    setError(null);
  }, [connected]);
  const addToConfig = async () => onChange(await api.connectAgent(client.id));
  // An entry in Claude's settings file is updated there: the extension next
  // to it would list Offrecord twice.
  const opensInstaller = client.installer && (client.extension || !client.in_config);
  const connect = async () => {
    const done = await run(CONNECT_FAILED, async () => {
      if (opensInstaller) {
        await api.openAgentInstaller(client.id);
        setWaiting(true);
      } else {
        await addToConfig();
      }
    });
    // Show the way by hand at once.
    if (!done) setManual(true);
  };
  const disconnect = () =>
    run("Couldn't remove it.", async () => {
      onChange(await api.disconnectAgent(client.id));
      setRemoved(true);
    });
  const reveal = (path: () => Promise<string>) =>
    void run("Couldn't show the file.", async () => api.revealPath(await path()));
  const command = claudeCodeCommand(path, outdated);
  // An installer doesn't need the config file, readable or not.
  const unreadable = client.installer ? null : client.error;
  const problem = error ?? (unreadable ? `${CONNECT_FAILED} ${unreadable}` : null);
  const notFound = client.can_connect && !client.found;
  const twice = connected && client.extension && client.in_config;
  const off = connected && client.off;
  const showManual = client.can_connect && (manual || unreadable != null);
  // Proof the app loads Offrecord; until then, say what restart it needs.
  const seen =
    client.last_seen_ms != null ? `Last loaded ${formatAgo(client.last_seen_ms, now)}.` : null;
  const hint = problem ? (
    <span className="text-danger">{problem}</span>
  ) : notFound ? (
    "Not found on this computer."
  ) : waiting ? (
    "Click Install in the Claude window."
  ) : removed ? (
    client.id === "claude_desktop" ? (
      `${client.extension ? "Old entry removed" : "Removed"}. Quit Claude completely and open it again to finish.`
    ) : (
      "Removed. Restart the app if it's open."
    )
  ) : off ? (
    client.extension ? (
      "Turned off in Claude. Turn it on in Settings → Desktop app → Extensions."
    ) : (
      "Turned off in the app's MCP settings."
    )
  ) : twice ? (
    "Claude lists Offrecord twice: the extension and an older entry in its settings file."
  ) : outdated ? (
    client.can_connect ? (
      "Set up for another copy of Offrecord. Update to use this one."
    ) : (
      "Set up for another copy of Offrecord. Run the copied commands in Terminal."
    )
  ) : connected ? (
    (seen ?? (client.extension ? "Ready to use in Claude." : AGENT_HINTS[client.id].connected))
  ) : client.installer ? (
    "Opens Claude, which asks to install the Offrecord extension."
  ) : (
    AGENT_HINTS[client.id].idle
  );
  return (
    <div className="border-b border-border py-4 last:border-b-0">
      <div className="flex items-start justify-between gap-8">
        <div className="min-w-0">
          <div className="text-[13px] font-medium">{client.name}</div>
          <div className="mt-0.5 text-[12px] text-fg-muted">{hint}</div>
          {seen && !connected ? (
            <div className="mt-0.5 text-[12px] text-fg-subtle">{seen}</div>
          ) : null}
          {!client.can_connect && !connected ? (
            <code className="selectable mt-1 block truncate font-mono text-[11px] text-fg-subtle">
              {command.split("\n").at(-1)}
            </code>
          ) : null}
          {client.can_connect && unreadable == null ? (
            <StepsToggle open={manual} onToggle={() => setManual(!manual)}>
              {connected
                ? "Not showing up? Set it up by hand"
                : waiting
                  ? "Nothing opened? Set it up by hand"
                  : "Set it up by hand"}
            </StepsToggle>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {connected ? (
            <>
              {off ? (
                <span className="text-[12px] text-fg-muted">Turned off</span>
              ) : (
                <span className="inline-flex items-center gap-1 text-[12px] text-success">
                  <Check className="h-3.5 w-3.5" /> Connected
                </span>
              )}
              {off && !client.extension ? (
                <Button size="sm" loading={busy} onClick={() => void connect()}>
                  Turn on
                </Button>
              ) : null}
              {twice ? (
                <Button size="sm" loading={busy} onClick={() => void disconnect()}>
                  Remove old entry
                </Button>
              ) : client.can_connect && client.in_config ? (
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`Remove Offrecord from ${client.name}`}
                  title="Remove"
                  loading={busy}
                  onClick={() => void disconnect()}
                >
                  {busy ? null : <Trash2 className="h-3.5 w-3.5" />}
                </Button>
              ) : null}
            </>
          ) : unreadable ? (
            <Button size="sm" onClick={() => reveal(async () => client.config_path)}>
              <FolderOpen className="h-3.5 w-3.5" /> Show file
            </Button>
          ) : notFound ? null : client.can_connect ? (
            <Button size="sm" disabled={!installed} loading={busy} onClick={() => void connect()}>
              {error ? "Try again" : waiting ? "Open again" : outdated ? "Update" : "Connect"}
            </Button>
          ) : (
            <CopyButton text={command} label="Copy command" disabled={!installed} />
          )}
        </div>
      </div>
      {showManual ? (
        <ManualSteps
          client={client}
          path={path}
          onShowExtension={() => reveal(api.agentExtensionFile)}
          onAddToConfig={() => void run(CONNECT_FAILED, addToConfig)}
          onOpenInstaller={() => void run(CONNECT_FAILED, () => api.openAgentInstaller(client.id))}
        />
      ) : null}
    </div>
  );
}

/**
 * Any app without a row of its own. We don't know where it keeps MCP servers,
 * but its agent does, so the main way is a prompt that asks it to.
 */
function OtherApps({ path, installed }: { path: string; installed: boolean }) {
  const [manual, setManual] = useState(false);
  const loaded = useQuery({ queryKey: keys.otherAgents, queryFn: api.otherAgents });
  return (
    <div className="border-b border-border py-4 last:border-b-0">
      <div className="flex items-start justify-between gap-8">
        <div className="min-w-0">
          <div className="text-[13px] font-medium">Other apps</div>
          <div className="mt-0.5 text-[12px] text-fg-muted">
            Paste the copied prompt into the app's chat. Its agent sets up Offrecord for you.
          </div>
          {loaded.data?.map((app) => (
            <div key={app.name} className="mt-0.5 break-words text-[12px] text-fg-subtle">
              Last loaded by {app.name} {formatAgo(app.last_seen_ms, loaded.dataUpdatedAt)}.
            </div>
          ))}
          <StepsToggle open={manual} onToggle={() => setManual(!manual)}>
            Set it up by hand
          </StepsToggle>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <CopyButton text={setupPrompt(path)} label="Copy prompt" disabled={!installed} />
        </div>
      </div>
      {manual ? (
        <Steps
          steps={[
            <>
              Add this to the app's MCP settings, then restart the app:
              <CodeBlock code={mcpConfig(path, 2)} />
            </>,
          ]}
          other={
            <>
              If the app has a form instead, enter the name <code>offrecord</code>, choose STDIO and
              paste this as the command:
              <CodeBlock code={path} />
            </>
          }
        />
      ) : null}
    </div>
  );
}

function Agents({ info }: { info: AppInfo }) {
  const path = info.mcp_path ?? "~/Library/Application Support/Offrecord/bin/offrecord-mcp";
  const queryClient = useQueryClient();
  const clients = useQuery({ queryKey: keys.agents, queryFn: api.agentClients });
  const { refetch } = clients;
  // Shows what changed in other apps once the user is back: a command run in
  // Terminal, a prompt an agent followed.
  useEffect(() => {
    const onFocus = () => void queryClient.invalidateQueries({ queryKey: keys.agents });
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [queryClient]);
  return (
    <Section
      title="Agents (MCP)"
      description="Let Claude, ChatGPT, Codex, Cursor and other AI apps search, read and tag your meetings. The server runs on this computer, works while Offrecord is closed, and changes nothing but tags."
    >
      {!info.mcp_path ? (
        <Notice className="mb-4">
          The MCP server is installed the first time the app runs from a full build.
        </Notice>
      ) : null}
      {clients.error ? (
        <Notice tone="danger" className="mb-4">
          {errorText(clients.error)}
        </Notice>
      ) : null}
      <div className="mb-6 flex flex-col">
        {clients.data?.map((c) => (
          <AgentRow
            key={c.id}
            client={c}
            path={path}
            installed={info.mcp_path != null}
            now={clients.dataUpdatedAt}
            onChange={(list) => queryClient.setQueryData(keys.agents, list)}
            onRefresh={refetch}
          />
        ))}
        <OtherApps path={path} installed={info.mcp_path != null} />
      </div>
      <p className="text-[13px] text-fg-muted">
        Tools: list_recordings, list_tags, search_transcripts, get_recording, get_transcript,
        get_recording_files, add_tags, remove_tags.
      </p>
    </Section>
  );
}

function updateHint(status: UpdateStatus, info: AppInfo): ReactNode {
  switch (status.state) {
    case "checking":
      return "Checking GitHub…";
    case "downloading":
      return status.percent == null
        ? `Downloading version ${status.version}…`
        : `Downloading version ${status.version}… ${status.percent}%`;
    case "ready":
      if (info.recording) {
        return `Version ${status.version} is ready. Restart after the recording ends.`;
      }
      return info.config.check_for_updates && info.config.install_updates && status.unattended
        ? `Version ${status.version} is ready. It installs itself when Offrecord is idle.`
        : `Version ${status.version} is ready.`;
    case "installing":
      return `Installing version ${status.version}…`;
    case "failed":
      return <span className="text-danger">{status.error}</span>;
    default:
      return status.checked_at_ms
        ? `Up to date. Checked ${formatDateTime(new Date(status.checked_at_ms).toISOString())}.`
        : "Not checked yet.";
  }
}

function Updates({ info, patch }: { info: AppInfo; patch: (p: ConfigPatch) => void }) {
  const status = useUpdateStatus();
  const [error, setError] = useState<string | null>(null);
  if (!status) return null;
  if (!status.enabled) {
    return (
      <Field
        label="Updates"
        hint="This copy was built from source, so it does not update itself. New versions are on GitHub."
      >
        <Button size="sm" onClick={() => void openUrl(RELEASES_URL)}>
          Releases <ExternalLink className="h-3 w-3" />
        </Button>
      </Field>
    );
  }
  const run = (action: () => Promise<unknown>) => {
    setError(null);
    action().catch((e) => setError(errorText(e)));
  };
  const busy = status.state === "downloading" || status.state === "installing";
  return (
    <>
      <Field
        label="Updates"
        hint={error ? <span className="text-danger">{error}</span> : updateHint(status, info)}
      >
        {status.state === "ready" || status.state === "installing" ? (
          <Button
            size="sm"
            variant="primary"
            loading={status.state === "installing"}
            disabled={info.recording}
            onClick={() => run(updatesApi.install)}
          >
            Restart to update
          </Button>
        ) : (
          <Button
            size="sm"
            loading={status.state === "checking"}
            disabled={busy}
            onClick={() => run(updatesApi.check)}
          >
            Check for updates
          </Button>
        )}
      </Field>
      <Field
        label="Check for updates automatically"
        hint="At launch and once a day, Offrecord asks GitHub whether a new version is out. Nothing about you or your recordings is sent."
      >
        <Switch
          checked={info.config.check_for_updates}
          onChange={(v) => patch({ check_for_updates: v })}
          label="Check for updates automatically"
        />
      </Field>
      <Field
        label="Install updates automatically"
        hint={
          status.unattended
            ? "Offrecord restarts to update when it is idle: never during a call, while it records or processes a meeting, or while its window is open."
            : "Offrecord can't install updates by itself here (it would need your password, or a folder it can write to), so it waits for you to restart it."
        }
      >
        <Switch
          checked={info.config.install_updates && status.unattended}
          disabled={!info.config.check_for_updates || !status.unattended}
          onChange={(v) => patch({ install_updates: v })}
          label="Install updates automatically"
        />
      </Field>
    </>
  );
}

function About({ info, patch }: { info: AppInfo; patch: (p: ConfigPatch) => void }) {
  return (
    <Section title="About">
      <Field label="Offrecord" hint="Local-first meeting recorder. MIT licensed.">
        <span className="tabular text-[13px] text-fg-muted">v{info.version}</span>
      </Field>
      <Updates info={info} patch={patch} />
      <Field
        label="Privacy"
        hint="Recordings, transcripts and notes stay in your library folder. Audio goes only to the transcription provider you chose, and transcripts only to your notes provider."
      >
        <span />
      </Field>
      <Field label="Source code">
        <Button size="sm" onClick={() => void openUrl("https://github.com/geragalanin/offrecord")}>
          GitHub <ExternalLink className="h-3 w-3" />
        </Button>
      </Field>
      <Field
        label="FFmpeg"
        hint="Offrecord reads and writes audio and video with FFmpeg, which is free software. On macOS and Windows it comes with Offrecord under the LGPL 2.1, and its source code with every release."
      >
        <Button size="sm" onClick={() => void openUrl("https://ffmpeg.org")}>
          ffmpeg.org <ExternalLink className="h-3 w-3" />
        </Button>
      </Field>
    </Section>
  );
}

export function SettingsView({
  router,
  info,
  section,
}: {
  router: Router;
  info: AppInfo;
  section: SettingsSection;
}) {
  const refresh = useRefresh();
  const [error, setError] = useState<string | null>(null);
  const patch = (p: ConfigPatch) => {
    setError(null);
    api
      .updateConfig(p)
      .then(() => refresh())
      .catch((e) => setError(errorText(e)));
  };
  const body = {
    general: <General info={info} patch={patch} />,
    storage: <StorageSettings />,
    keys: (
      <Section
        title="API keys"
        description="Every provider works on its own. With several keys, Auto uses the best one and falls back to the others."
      >
        <ApiKeys info={info} />
      </Section>
    ),
    transcription: <Transcription info={info} patch={patch} />,
    notes: <Notes info={info} patch={patch} />,
    templates: <Templates info={info} />,
    calls: <CallsSettings />,
    extension: <Extension info={info} />,
    agents: <Agents info={info} />,
    about: <About info={info} patch={patch} />,
  }[section];

  return (
    <div className="flex h-full flex-col">
      <header className="drag-region h-12 shrink-0 border-b border-border" />
      <div className="flex flex-1 overflow-hidden">
        <nav className="w-48 shrink-0 overflow-y-auto border-r border-border p-2">
          {SECTIONS.map((s) => (
            <button
              key={s.id}
              type="button"
              onClick={() => router.replace({ view: "settings", section: s.id })}
              className={clsx(
                "flex h-8 w-full items-center rounded-md px-2.5 text-left text-[13px]",
                section === s.id
                  ? "bg-muted font-medium text-fg"
                  : "text-fg-muted hover:bg-subtle hover:text-fg",
              )}
            >
              {s.label}
            </button>
          ))}
        </nav>
        <div className="flex-1 overflow-y-auto px-8 py-6">
          {error ? (
            <Notice tone="danger" className="mb-4 max-w-2xl">
              {error}
            </Notice>
          ) : null}
          {body}
        </div>
      </div>
    </div>
  );
}
