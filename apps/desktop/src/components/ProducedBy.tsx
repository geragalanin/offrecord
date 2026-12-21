import type { AppInfo, ProviderInfo } from "../lib/api";
import { formatDateTime } from "../lib/format";

export function providerName(info: AppInfo, id: string): string {
  return info.providers.find((p) => p.id === id)?.name ?? id;
}

/** Which service and model made something, and what had failed before. */
export function ProducedBy({
  info,
  p,
  what,
  dated,
}: {
  info: AppInfo;
  p?: ProviderInfo;
  what: string;
  /** Says when, too. */
  dated?: boolean;
}) {
  // A file that Offrecord didn't write has no provider.
  if (!p?.provider) return null;
  return (
    <div className="text-[12px] text-fg-subtle">
      {what} by {providerName(info, p.provider)} · {p.model}
      {dated ? ` · ${formatDateTime(p.at)}` : null}
      {p.failed?.length ? (
        <span title={p.failed.map((f) => `${f.provider}: ${f.error}`).join("\n")}>
          {" "}
          (after {p.failed.map((f) => providerName(info, f.provider)).join(", ")} failed)
        </span>
      ) : null}
    </div>
  );
}
