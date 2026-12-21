import { clsx, Notice, Spinner } from "./ui";

/** A loader with a caption over a recording's picture. */
export function Working({ label, onImage = false }: { label: string; onImage?: boolean }) {
  return (
    <div
      className={clsx(
        "absolute inset-0 flex flex-col items-center justify-center gap-2",
        onImage ? "bg-black/55 text-white" : "bg-subtle text-fg-muted",
      )}
    >
      <Spinner className="h-5 w-5" />
      <span className="text-[12px] font-medium">{label}</span>
    </div>
  );
}

/** In place of the picture while the call is being recorded. */
export function Live() {
  return (
    <div className="absolute inset-0 flex flex-col items-center justify-center gap-2 text-fg">
      <span className="relative flex h-2.5 w-2.5">
        <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-danger opacity-60" />
        <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-danger" />
      </span>
      <span className="text-[12px] font-medium">Recording</span>
    </div>
  );
}

/** Recordings wait in staging until there is one. */
export function NoFfmpeg({ className }: { className?: string }) {
  return (
    <Notice tone="danger" className={className}>
      ffmpeg was not found, so recordings can't be processed. Install Offrecord again (on Linux,
      install ffmpeg with your package manager), then restart Offrecord.
    </Notice>
  );
}
