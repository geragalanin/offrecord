import { useQuery } from "@tanstack/react-query";
import { AudioLines, Maximize2, Minimize2, Pause, Play, Volume2, VolumeX } from "lucide-react";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, fileUrl, type MeetingDetail } from "../lib/api";
import { formatClock } from "../lib/format";
import { Button, clsx } from "./ui";

/** Who is speaking when, for the seek bar's readout and the waveform colors. */
export interface Span {
  start_ms: number;
  end_ms: number;
  color: string;
  name: string;
}

type MediaRef = React.RefObject<HTMLMediaElement | null>;
/** `plain` sits on the app surface (audio), `overlay` on top of video. */
type Tone = "plain" | "overlay";

/** Playback speeds, in the order the speed button cycles through them. */
const RATES = [1, 1.25, 1.5, 1.75, 2, 0.75];
const RATE_KEY = "offrecord.playbackRate";
const SKIP_S = 10;
/** Video controls hide after this long without mouse movement while playing. */
const IDLE_MS = 2500;
const BAR_W = 2;
const BAR_GAP = 1;
const WAVE_H = 44;

function savedRate(): number {
  const r = Number(localStorage.getItem(RATE_KEY));
  return RATES.includes(r) ? r : 1;
}

function rateLabel(r: number): string {
  return `${r}×`;
}

/** The span that covers `ms`, or null (spans are sorted by start). */
function spanAt(spans: Span[], ms: number): Span | null {
  let lo = 0;
  let hi = spans.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const s = spans[mid];
    if (!s) break;
    if (ms < s.start_ms) hi = mid - 1;
    else if (ms >= s.end_ms) lo = mid + 1;
    else return s;
  }
  return null;
}

function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  // Menus and lists choose with Space too, and a dialog covers the player.
  if (target.closest("[role=menu], [role=listbox], [role=dialog]")) return true;
  const tag = target.tagName;
  if (tag === "INPUT") return (target as HTMLInputElement).type !== "range";
  return target.isContentEditable || tag === "TEXTAREA" || tag === "SELECT" || tag === "BUTTON";
}

// ---------- shared playback state ----------

function useMediaControls(mediaRef: MediaRef, onTime: (ms: number) => void, fallbackMs: number) {
  const [playing, setPlaying] = useState(false);
  const [started, setStarted] = useState(false);
  const [time, setTime] = useState(0);
  const [mediaDuration, setMediaDuration] = useState<number | null>(null);
  const [rate, setRate] = useState(savedRate);
  const [muted, setMuted] = useState(false);
  const [broken, setBroken] = useState(false);
  const duration = mediaDuration ?? fallbackMs / 1000;

  const toggle = useCallback(() => {
    const el = mediaRef.current;
    if (!el) return;
    if (el.paused) void el.play().catch(() => {});
    else el.pause();
  }, [mediaRef]);

  const seekTo = useCallback(
    (seconds: number) => {
      const el = mediaRef.current;
      if (!el) return;
      const t = Math.min(Math.max(0, seconds), duration || el.duration || 0);
      el.currentTime = t;
      setTime(t);
      onTime(t * 1000);
    },
    [mediaRef, duration, onTime],
  );

  const cycleRate = () => {
    const next = RATES[(RATES.indexOf(rate) + 1) % RATES.length] ?? 1;
    setRate(next);
    localStorage.setItem(RATE_KEY, String(next));
    if (mediaRef.current) mediaRef.current.playbackRate = next;
  };

  const toggleMute = () => {
    const el = mediaRef.current;
    if (el) el.muted = !el.muted;
  };

  // Smooth progress while playing (timeupdate fires only a few times a second).
  useEffect(() => {
    if (!playing) return;
    let frame = 0;
    const tick = () => {
      const el = mediaRef.current;
      if (el) setTime(el.currentTime);
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [playing, mediaRef]);

  // Space plays and pauses unless the user is typing or on a control.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.code !== "Space" || e.metaKey || e.ctrlKey || e.altKey || isTyping(e.target)) return;
      e.preventDefault();
      toggle();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [toggle]);

  const events = {
    onTimeUpdate: (e: React.SyntheticEvent<HTMLMediaElement>) => {
      const t = e.currentTarget.currentTime;
      setTime(t);
      onTime(t * 1000);
    },
    onLoadedMetadata: (e: React.SyntheticEvent<HTMLMediaElement>) => {
      const el = e.currentTarget;
      if (Number.isFinite(el.duration) && el.duration > 0) setMediaDuration(el.duration);
      el.playbackRate = rate;
    },
    onPlay: () => {
      setPlaying(true);
      setStarted(true);
    },
    onPause: () => setPlaying(false),
    onEnded: () => setPlaying(false),
    onVolumeChange: (e: React.SyntheticEvent<HTMLMediaElement>) => setMuted(e.currentTarget.muted),
    onError: () => setBroken(true),
  };

  return {
    playing,
    started,
    time,
    duration,
    rate,
    muted,
    broken,
    toggle,
    seekTo,
    cycleRate,
    toggleMute,
    events,
  };
}

type Controls = ReturnType<typeof useMediaControls>;

// ---------- small controls ----------

const toneClass: Record<Tone, string> = {
  plain: "text-fg-muted hover:bg-subtle hover:text-fg",
  overlay: "text-white/85 hover:bg-white/15 hover:text-white",
};

function ControlButton({
  label,
  onClick,
  tone,
  children,
  className,
}: {
  label: string;
  onClick: () => void;
  tone: Tone;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className={clsx(
        "tabular inline-flex h-8 min-w-8 items-center justify-center rounded-md px-1.5 text-[12px] font-medium transition-colors",
        toneClass[tone],
        className,
      )}
    >
      {children}
    </button>
  );
}

function TimeLabel({ c, tone }: { c: Controls; tone: Tone }) {
  return (
    <span
      className={clsx(
        "tabular mx-1.5 text-[12px]",
        tone === "overlay" ? "text-white/85" : "text-fg-muted",
      )}
    >
      {formatClock(c.time * 1000)} / {formatClock(c.duration * 1000)}
    </span>
  );
}

function SkipButtons({ c, tone }: { c: Controls; tone: Tone }) {
  return (
    <>
      <ControlButton
        label={`Back ${SKIP_S} seconds`}
        tone={tone}
        onClick={() => c.seekTo(c.time - SKIP_S)}
      >
        −{SKIP_S}s
      </ControlButton>
      <ControlButton
        label={`Forward ${SKIP_S} seconds`}
        tone={tone}
        onClick={() => c.seekTo(c.time + SKIP_S)}
      >
        +{SKIP_S}s
      </ControlButton>
    </>
  );
}

function SpeedAndSound({ c, tone }: { c: Controls; tone: Tone }) {
  return (
    <>
      <ControlButton
        label={`Playback speed ${rateLabel(c.rate)}`}
        tone={tone}
        onClick={c.cycleRate}
        className="min-w-10"
      >
        {rateLabel(c.rate)}
      </ControlButton>
      <ControlButton label={c.muted ? "Unmute" : "Mute"} tone={tone} onClick={c.toggleMute}>
        {c.muted ? <VolumeX className="h-4 w-4" /> : <Volume2 className="h-4 w-4" />}
      </ControlButton>
    </>
  );
}

/** Hover readout: time, and who is speaking then. */
function readout(ms: number, spans: Span[]): string {
  const span = spanAt(spans, ms);
  return span ? `${formatClock(ms)} · ${span.name}` : formatClock(ms);
}

/**
 * Where the readout goes over the bar. It shifts by its own width as the mouse
 * moves along, so it ends where the bar does, however long the name is.
 */
function readoutAt(ratio: number): React.CSSProperties {
  const at = `${ratio * 100}%`;
  return { left: at, transform: `translateX(-${at})` };
}

/**
 * Invisible range input on top of a custom seek bar: it gives clicking,
 * dragging, keyboard control and accessibility for free.
 */
function SeekInput({ c, onHover }: { c: Controls; onHover: (ratio: number | null) => void }) {
  return (
    <input
      type="range"
      min={0}
      max={c.duration || 0}
      step={0.1}
      value={Math.min(c.time, c.duration || 0)}
      onChange={(e) => c.seekTo(Number(e.target.value))}
      onMouseMove={(e) => {
        const r = e.currentTarget.getBoundingClientRect();
        onHover(r.width > 0 ? Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)) : null);
      }}
      onMouseLeave={() => onHover(null)}
      aria-label="Seek"
      aria-valuetext={`${formatClock(c.time * 1000)} of ${formatClock(c.duration * 1000)}`}
      className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
    />
  );
}

/** In place of the controls when the web view can't open the file. */
function DoesNotPlay({ id }: { id: string }) {
  return (
    <div className="flex flex-col items-center gap-3 text-[13px]">
      This file doesn't play here.
      <Button size="sm" onClick={() => void api.revealMeeting(id)}>
        Show files
      </Button>
    </div>
  );
}

// ---------- video ----------

function VideoPlayer({
  detail,
  src,
  mediaRef,
  onTime,
  spans,
}: {
  detail: MeetingDetail;
  src: string;
  mediaRef: MediaRef;
  onTime: (ms: number) => void;
  spans: Span[];
}) {
  const c = useMediaControls(mediaRef, onTime, detail.meeting.duration_ms ?? 0);
  const boxRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [active, setActive] = useState(true);
  const [overPanel, setOverPanel] = useState(false);
  const [hover, setHover] = useState<number | null>(null);

  // Show the controls on mouse movement or keyboard focus; hide them again
  // after a moment of stillness while the video plays.
  const hideTimer = useRef(0);
  const scheduleHide = useCallback(() => {
    window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => setActive(false), IDLE_MS);
  }, []);

  useEffect(() => {
    const box = boxRef.current;
    if (!box) return;
    const poke = () => {
      setActive(true);
      scheduleHide();
    };
    const leave = () => {
      window.clearTimeout(hideTimer.current);
      setActive(false);
    };
    box.addEventListener("mousemove", poke);
    box.addEventListener("focusin", poke);
    box.addEventListener("mouseleave", leave);
    return () => {
      window.clearTimeout(hideTimer.current);
      box.removeEventListener("mousemove", poke);
      box.removeEventListener("focusin", poke);
      box.removeEventListener("mouseleave", leave);
    };
  }, [scheduleHide]);

  // Starting playback hides the controls after a moment, too.
  useEffect(() => {
    if (c.playing) scheduleHide();
  }, [c.playing, scheduleHide]);

  // The controls stay while the pointer rests on them.
  useEffect(() => {
    const panel = panelRef.current;
    if (!panel) return;
    const enter = () => setOverPanel(true);
    const leave = () => setOverPanel(false);
    panel.addEventListener("mouseenter", enter);
    panel.addEventListener("mouseleave", leave);
    return () => {
      panel.removeEventListener("mouseenter", enter);
      panel.removeEventListener("mouseleave", leave);
    };
  }, []);

  useEffect(() => {
    const onChange = () => setFullscreen(document.fullscreenElement === boxRef.current);
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, []);

  const toggleFullscreen = () => {
    if (document.fullscreenElement) void document.exitFullscreen();
    else void boxRef.current?.requestFullscreen().catch(() => {});
  };

  const poster = detail.meeting.thumbnail
    ? fileUrl(`${detail.dir}/${detail.meeting.thumbnail}`)
    : undefined;
  const shown = !c.playing || active || overPanel || hover != null;
  const pct = `${(c.duration > 0 ? Math.min(1, c.time / c.duration) : 0) * 100}%`;

  return (
    <div
      ref={boxRef}
      className={clsx(
        "relative overflow-hidden bg-black",
        fullscreen ? "h-full w-full" : "aspect-video w-full rounded-xl border border-border",
        !shown && "cursor-none",
      )}
    >
      <video
        ref={mediaRef as React.RefObject<HTMLVideoElement>}
        src={src}
        poster={poster}
        preload="metadata"
        playsInline
        onClick={c.toggle}
        onDoubleClick={toggleFullscreen}
        className="h-full w-full object-contain"
        {...c.events}
      >
        <track kind="captions" />
      </video>

      {c.broken ? (
        <div className="absolute inset-0 flex items-center justify-center bg-black/70 text-white">
          <DoesNotPlay id={detail.meeting.id} />
        </div>
      ) : null}

      {!c.started && !c.broken ? (
        <button
          type="button"
          aria-label="Play"
          onClick={c.toggle}
          className="absolute top-1/2 left-1/2 flex h-14 w-14 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-black/55 text-white transition-colors hover:bg-black/70"
        >
          <Play className="ml-0.5 h-6 w-6 fill-current" />
        </button>
      ) : null}

      <div
        ref={panelRef}
        className={clsx(
          "absolute inset-x-3 bottom-3 rounded-lg bg-black/60 px-2 pt-1 pb-1 text-white transition-opacity duration-200",
          c.broken ? "hidden" : shown ? "opacity-100" : "pointer-events-none opacity-0",
        )}
      >
        <div className="group/seek relative mx-1 h-4">
          <div className="absolute inset-x-0 top-1/2 h-1 -translate-y-1/2 overflow-hidden rounded-full bg-white/25 transition-[height] group-hover/seek:h-1.5">
            <div className="h-full bg-white" style={{ width: pct }} />
          </div>
          <div
            className="pointer-events-none absolute top-1/2 h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white opacity-0 transition-opacity group-hover/seek:opacity-100"
            style={{ left: pct }}
          />
          {hover != null ? (
            <div
              className="tabular pointer-events-none absolute bottom-5 max-w-full truncate rounded-md bg-black/80 px-1.5 py-0.5 text-[11px] text-white"
              style={readoutAt(hover)}
            >
              {readout(hover * c.duration * 1000, spans)}
            </div>
          ) : null}
          <SeekInput c={c} onHover={setHover} />
        </div>
        <div className="flex items-center">
          <ControlButton label={c.playing ? "Pause" : "Play"} tone="overlay" onClick={c.toggle}>
            {c.playing ? (
              <Pause className="h-4 w-4 fill-current" />
            ) : (
              <Play className="h-4 w-4 fill-current" />
            )}
          </ControlButton>
          <SkipButtons c={c} tone="overlay" />
          <TimeLabel c={c} tone="overlay" />
          <div className="flex-1" />
          <SpeedAndSound c={c} tone="overlay" />
          <ControlButton
            label={fullscreen ? "Exit full screen" : "Full screen"}
            tone="overlay"
            onClick={toggleFullscreen}
          >
            {fullscreen ? <Minimize2 className="h-4 w-4" /> : <Maximize2 className="h-4 w-4" />}
          </ControlButton>
        </div>
      </div>
    </div>
  );
}

// ---------- audio ----------

/** Merges stored peaks into `count` bars (loudest wins). */
function resample(peaks: number[], count: number): number[] {
  if (!peaks.length || count <= 0) return [];
  const n = Math.min(count, peaks.length);
  const out: number[] = [];
  for (let i = 0; i < n; i++) {
    const a = Math.floor((i * peaks.length) / n);
    const b = Math.max(a + 1, Math.floor(((i + 1) * peaks.length) / n));
    let max = 0;
    for (let j = a; j < b; j++) max = Math.max(max, peaks[j] ?? 0);
    out.push(max);
  }
  return out;
}

/** Bars of the waveform, colored by speaker; neutral bars use the text color. */
const Bars = memo(function Bars({
  peaks,
  spans,
  durationMs,
  width,
}: {
  peaks: number[];
  spans: Span[];
  durationMs: number;
  width: number;
}) {
  const count = Math.floor((width + BAR_GAP) / (BAR_W + BAR_GAP));
  const bars = resample(peaks, count);
  const step = bars.length ? width / bars.length : 0;
  return (
    <svg width={width} height={WAVE_H} aria-hidden="true" className="block">
      {bars.map((v, i) => {
        const h = Math.max(2, Math.round(v * WAVE_H));
        const ms = ((i + 0.5) / bars.length) * durationMs;
        const color = spans.length ? spanAt(spans, ms)?.color : undefined;
        return (
          <rect
            // biome-ignore lint/suspicious/noArrayIndexKey: bars are positional
            key={i}
            x={i * step + (step - BAR_W) / 2}
            y={(WAVE_H - h) / 2}
            width={BAR_W}
            height={h}
            rx={1}
            fill={color ?? "currentColor"}
          />
        );
      })}
    </svg>
  );
});

function AudioPlayer({
  detail,
  src,
  mediaRef,
  onTime,
  spans,
}: {
  detail: MeetingDetail;
  src: string;
  mediaRef: MediaRef;
  onTime: (ms: number) => void;
  spans: Span[];
}) {
  const { data: wave } = useQuery({
    queryKey: ["waveform", detail.meeting.id, detail.media_path],
    queryFn: () => api.waveform(detail.meeting.id),
    staleTime: Number.POSITIVE_INFINITY,
    retry: false,
  });
  const c = useMediaControls(
    mediaRef,
    onTime,
    detail.meeting.duration_ms ?? wave?.duration_ms ?? 0,
  );
  const observer = useRef<ResizeObserver | null>(null);
  const [width, setWidth] = useState(0);
  const [hover, setHover] = useState<number | null>(null);

  // Fit the waveform to its width.
  const waveRef = useCallback((el: HTMLDivElement | null) => {
    observer.current?.disconnect();
    observer.current = null;
    if (!el) return;
    const ro = new ResizeObserver(([entry]) => {
      if (entry) setWidth(Math.floor(entry.contentRect.width));
    });
    ro.observe(el);
    observer.current = ro;
  }, []);

  const durationMs = c.duration * 1000;
  const progress = c.duration > 0 ? Math.min(1, c.time / c.duration) : 0;

  if (c.broken) {
    return (
      <div className="rounded-xl border border-border bg-subtle p-4 text-fg-muted">
        <DoesNotPlay id={detail.meeting.id} />
      </div>
    );
  }
  return (
    <div className="rounded-xl border border-border bg-bg px-4 pt-3 pb-2">
      <audio
        ref={mediaRef as React.RefObject<HTMLAudioElement>}
        src={src}
        preload="metadata"
        {...c.events}
      >
        <track kind="captions" />
      </audio>
      <div className="flex items-center gap-3">
        <button
          type="button"
          aria-label={c.playing ? "Pause" : "Play"}
          onClick={c.toggle}
          className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full bg-primary text-primary-fg transition-opacity hover:opacity-90"
        >
          {c.playing ? (
            <Pause className="h-4 w-4 fill-current" />
          ) : (
            <Play className="ml-0.5 h-4 w-4 fill-current" />
          )}
        </button>
        <div ref={waveRef} className="relative min-w-0 flex-1" style={{ height: WAVE_H }}>
          {wave && width > 0 ? (
            <>
              <div className="absolute inset-0 text-fg opacity-30">
                <Bars peaks={wave.peaks} spans={spans} durationMs={durationMs} width={width} />
              </div>
              <div
                className="absolute inset-y-0 left-0 overflow-hidden text-fg"
                style={{ width: `${progress * 100}%` }}
              >
                <Bars peaks={wave.peaks} spans={spans} durationMs={durationMs} width={width} />
              </div>
            </>
          ) : (
            <div className="absolute inset-x-0 top-1/2 h-1 -translate-y-1/2 overflow-hidden rounded-full bg-muted">
              <div className="h-full bg-fg" style={{ width: `${progress * 100}%` }} />
            </div>
          )}
          {hover != null ? (
            <>
              <div
                className="pointer-events-none absolute inset-y-0 w-px bg-fg/50"
                style={{ left: `${hover * 100}%` }}
              />
              <div
                className="tabular pointer-events-none absolute -top-7 z-10 max-w-full truncate rounded-md border border-border bg-bg px-1.5 py-0.5 text-[11px] text-fg"
                style={readoutAt(hover)}
              >
                {readout(hover * durationMs, spans)}
              </div>
            </>
          ) : null}
          <SeekInput c={c} onHover={setHover} />
        </div>
      </div>
      <div className="mt-1.5 flex items-center pl-[46px]">
        <TimeLabel c={c} tone="plain" />
        <SkipButtons c={c} tone="plain" />
        <div className="flex-1" />
        <SpeedAndSound c={c} tone="plain" />
      </div>
    </div>
  );
}

// ---------- entry ----------

/**
 * Player for a meeting: video with controls on top of the picture, or audio
 * with a waveform colored by speaker that doubles as the seek bar.
 */
export function MediaPlayer({
  detail,
  mediaRef,
  onTime,
  spans,
}: {
  detail: MeetingDetail;
  mediaRef: MediaRef;
  onTime: (ms: number) => void;
  spans: Span[];
}) {
  const kind = detail.meeting.media?.kind ?? "video";
  if (!detail.media_path) {
    return kind === "audio" ? (
      <div className="flex items-center gap-2 rounded-xl border border-border bg-subtle p-4 text-[13px] text-fg-muted">
        <AudioLines className="h-4 w-4" />
        Audio file not found
      </div>
    ) : (
      <div className="flex aspect-video items-center justify-center rounded-xl border border-border bg-subtle text-[13px] text-fg-muted">
        Video file not found
      </div>
    );
  }
  const src = fileUrl(detail.media_path);
  const props = { detail, src, mediaRef, onTime, spans };
  // Keyed by file, so switching to the audio of the same meeting starts fresh.
  return kind === "audio" ? (
    <AudioPlayer key={src} {...props} />
  ) : (
    <VideoPlayer key={src} {...props} />
  );
}

/** Builds the speaker spans from transcript speakers. */
export function useSpans(
  speakers: { name: string; color: string; segments: { start_ms: number; end_ms: number }[] }[],
): Span[] {
  return useMemo(
    () =>
      speakers
        .flatMap((s) =>
          s.segments.map((seg) => ({
            start_ms: seg.start_ms,
            end_ms: seg.end_ms,
            color: s.color,
            name: s.name,
          })),
        )
        .sort((a, b) => a.start_ms - b.start_ms),
    [speakers],
  );
}
