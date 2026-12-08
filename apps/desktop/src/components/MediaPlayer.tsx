import { useQuery } from "@tanstack/react-query";
import { AudioLines, Maximize2, Minimize2, Pause, Play, Volume2, VolumeX } from "lucide-react";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, fileUrl, type MeetingDetail } from "../lib/api";
import { formatClock } from "../lib/format";
import { clsx } from "./ui";

/** Who is speaking when, for coloring the waveform. */
export interface Span {
  start_ms: number;
  end_ms: number;
  color: string;
  name: string;
}

/** Playback speeds, in the order the speed button cycles through them. */
const RATES = [1, 1.25, 1.5, 1.75, 2, 0.75];
const RATE_KEY = "offrecord.playbackRate";
const SKIP_S = 10;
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

function IconButton({
  label,
  onClick,
  children,
  className,
}: {
  label: string;
  onClick: () => void;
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
        "inline-flex h-8 min-w-8 items-center justify-center rounded-md px-1.5 text-[12px] font-medium text-fg-muted transition-colors hover:bg-subtle hover:text-fg",
        className,
      )}
    >
      {children}
    </button>
  );
}

function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT") return (target as HTMLInputElement).type !== "range";
  return target.isContentEditable || tag === "TEXTAREA" || tag === "SELECT" || tag === "BUTTON";
}

/**
 * Player for a meeting's video or audio: the media, a waveform colored by
 * speaker that doubles as the seek bar, and flat controls.
 */
export function MediaPlayer({
  detail,
  mediaRef,
  onTime,
  spans,
}: {
  detail: MeetingDetail;
  mediaRef: React.RefObject<HTMLMediaElement | null>;
  onTime: (ms: number) => void;
  spans: Span[];
}) {
  const kind = detail.meeting.media?.kind ?? "video";
  const boxRef = useRef<HTMLDivElement>(null);
  const observer = useRef<ResizeObserver | null>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [mediaDuration, setMediaDuration] = useState<number | null>(null);
  const [rate, setRate] = useState(savedRate);
  const [muted, setMuted] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [width, setWidth] = useState(0);
  const [hoverX, setHoverX] = useState<number | null>(null);

  const { data: wave } = useQuery({
    queryKey: ["waveform", detail.meeting.id, detail.media_path],
    queryFn: () => api.waveform(detail.meeting.id),
    enabled: detail.media_path != null,
    staleTime: Number.POSITIVE_INFINITY,
    retry: false,
  });

  const duration = mediaDuration ?? (detail.meeting.duration_ms ?? wave?.duration_ms ?? 0) / 1000;
  const durationMs = duration * 1000;

  const media = useCallback(() => mediaRef.current, [mediaRef]);

  const toggle = useCallback(() => {
    const el = media();
    if (!el) return;
    if (el.paused) void el.play().catch(() => {});
    else el.pause();
  }, [media]);

  const seekTo = useCallback(
    (seconds: number) => {
      const el = media();
      if (!el) return;
      const t = Math.min(Math.max(0, seconds), duration || el.duration || 0);
      el.currentTime = t;
      setTime(t);
      onTime(t * 1000);
    },
    [media, duration, onTime],
  );

  const changeRate = (r: number) => {
    setRate(r);
    localStorage.setItem(RATE_KEY, String(r));
    const el = media();
    if (el) el.playbackRate = r;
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

  // Fit the waveform to its width (a callback ref, so it also works when the
  // player first rendered without a media file).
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

  useEffect(() => {
    const onChange = () =>
      setFullscreen(
        document.fullscreenElement != null && document.fullscreenElement === boxRef.current,
      );
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, []);

  const toggleFullscreen = () => {
    if (document.fullscreenElement) void document.exitFullscreen();
    else void boxRef.current?.requestFullscreen().catch(() => {});
  };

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
  const poster = detail.meeting.thumbnail
    ? fileUrl(`${detail.dir}/${detail.meeting.thumbnail}`)
    : undefined;
  const progress = duration > 0 ? Math.min(1, time / duration) : 0;
  const hoverMs = hoverX != null && width > 0 ? (hoverX / width) * durationMs : null;
  const hoverSpan = hoverMs != null ? spanAt(spans, hoverMs) : null;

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
    onPlay: () => setPlaying(true),
    onPause: () => setPlaying(false),
    onEnded: () => setPlaying(false),
    onVolumeChange: (e: React.SyntheticEvent<HTMLMediaElement>) => setMuted(e.currentTarget.muted),
  };

  return (
    <div
      ref={boxRef}
      className={clsx(
        "border-border bg-bg",
        fullscreen ? "flex h-full w-full flex-col" : "rounded-xl border",
      )}
    >
      {kind === "video" ? (
        <div
          className={clsx(
            "relative overflow-hidden bg-black",
            fullscreen ? "min-h-0 flex-1" : "aspect-video w-full rounded-t-[11px]",
          )}
        >
          <video
            ref={mediaRef as React.RefObject<HTMLVideoElement>}
            src={src}
            poster={poster}
            preload="metadata"
            playsInline
            onClick={toggle}
            onDoubleClick={toggleFullscreen}
            className="h-full w-full object-contain"
            {...events}
          >
            <track kind="captions" />
          </video>
          {!playing ? (
            <button
              type="button"
              aria-label="Play"
              onClick={toggle}
              className="absolute top-1/2 left-1/2 flex h-14 w-14 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-black/55 text-white transition-colors hover:bg-black/70"
            >
              <Play className="ml-0.5 h-6 w-6 fill-current" />
            </button>
          ) : null}
        </div>
      ) : (
        <audio
          ref={mediaRef as React.RefObject<HTMLAudioElement>}
          src={src}
          preload="metadata"
          {...events}
        >
          <track kind="captions" />
        </audio>
      )}

      <div className={clsx("px-4 pt-3 pb-2", kind === "video" && "border-t border-border")}>
        <div className="flex items-center gap-3">
          <button
            type="button"
            aria-label={playing ? "Pause" : "Play"}
            onClick={toggle}
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full bg-primary text-primary-fg transition-opacity hover:opacity-90"
          >
            {playing ? (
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
            {hoverX != null && hoverMs != null ? (
              <>
                <div
                  className="pointer-events-none absolute inset-y-0 w-px bg-fg/50"
                  style={{ left: hoverX }}
                />
                <div
                  className="tabular pointer-events-none absolute -top-7 z-10 -translate-x-1/2 whitespace-nowrap rounded-md border border-border bg-bg px-1.5 py-0.5 text-[11px] text-fg"
                  style={{ left: Math.min(Math.max(hoverX, 40), width - 40) }}
                >
                  {formatClock(hoverMs)}
                  {hoverSpan ? ` · ${hoverSpan.name}` : ""}
                </div>
              </>
            ) : null}
            <input
              type="range"
              min={0}
              max={duration || 0}
              step={0.1}
              value={Math.min(time, duration || 0)}
              onChange={(e) => seekTo(Number(e.target.value))}
              onMouseMove={(e) =>
                setHoverX(e.clientX - e.currentTarget.getBoundingClientRect().left)
              }
              onMouseLeave={() => setHoverX(null)}
              aria-label="Seek"
              aria-valuetext={`${formatClock(time * 1000)} of ${formatClock(durationMs)}`}
              className="absolute inset-0 h-full w-full cursor-pointer opacity-0"
            />
          </div>
        </div>

        <div className="mt-1.5 flex items-center gap-1 pl-[52px]">
          <span className="tabular mr-2 text-[12px] text-fg-muted">
            {formatClock(time * 1000)} / {formatClock(durationMs)}
          </span>
          <IconButton label={`Back ${SKIP_S} seconds`} onClick={() => seekTo(time - SKIP_S)}>
            −{SKIP_S}s
          </IconButton>
          <IconButton label={`Forward ${SKIP_S} seconds`} onClick={() => seekTo(time + SKIP_S)}>
            +{SKIP_S}s
          </IconButton>
          <div className="flex-1" />
          <button
            type="button"
            aria-label={`Playback speed ${rateLabel(rate)}`}
            title="Playback speed"
            onClick={() => changeRate(RATES[(RATES.indexOf(rate) + 1) % RATES.length] ?? 1)}
            className="tabular inline-flex h-8 min-w-10 items-center justify-center rounded-md px-1.5 text-[12px] font-medium text-fg-muted transition-colors hover:bg-subtle hover:text-fg"
          >
            {rateLabel(rate)}
          </button>
          <IconButton
            label={muted ? "Unmute" : "Mute"}
            onClick={() => {
              const el = media();
              if (el) el.muted = !el.muted;
            }}
          >
            {muted ? <VolumeX className="h-4 w-4" /> : <Volume2 className="h-4 w-4" />}
          </IconButton>
          {kind === "video" ? (
            <IconButton
              label={fullscreen ? "Exit full screen" : "Full screen"}
              onClick={toggleFullscreen}
            >
              {fullscreen ? <Minimize2 className="h-4 w-4" /> : <Maximize2 className="h-4 w-4" />}
            </IconButton>
          ) : null}
        </div>
      </div>
    </div>
  );
}

/** Builds the speaker spans for the waveform from transcript speakers. */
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
