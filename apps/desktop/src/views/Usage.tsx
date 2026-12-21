import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Pencil } from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import { Button, Dialog, Input, Notice, Segmented, Spinner, Switch } from "../components/ui";
import { type AppInfo, api, errorText, type UsagePeriod, type UsageView } from "../lib/api";
import { keys } from "../lib/data";
import { formatCount, formatHours, formatUsd } from "../lib/format";
import type { Router } from "../lib/route";

const PERIODS: { value: UsagePeriod; label: string }[] = [
  { value: "last7_days", label: "7 days" },
  { value: "last30_days", label: "30 days" },
  { value: "this_month", label: "This month" },
  { value: "this_year", label: "This year" },
  { value: "all", label: "All time" },
];

function Tile({ label, value, sub }: { label: string; value: string; sub?: string }) {
  return (
    <div className="rounded-xl border border-border p-4">
      <div className="text-[12px] text-fg-muted">{label}</div>
      <div className="tabular mt-1 text-2xl font-semibold tracking-tight">{value}</div>
      {sub ? <div className="tabular mt-0.5 text-[12px] text-fg-subtle">{sub}</div> : null}
    </div>
  );
}

interface Bucket {
  key: string;
  label: string;
  usd: number;
}

const pad = (n: number) => String(n).padStart(2, "0");
const dayKey = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** Days for short periods (zero days included), months for long ones. */
function buckets(view: UsageView, period: UsagePeriod): Bucket[] {
  const byDay = new Map(view.summary.by_day.map((d) => [d.date, d.usd]));
  const today = new Date();
  if (period === "last7_days" || period === "last30_days" || period === "this_month") {
    const days = period === "last7_days" ? 7 : period === "last30_days" ? 30 : today.getDate();
    return Array.from({ length: days }, (_, i) => {
      const d = new Date(today.getFullYear(), today.getMonth(), today.getDate() - (days - 1 - i));
      const key = dayKey(d);
      return {
        key,
        label: d.toLocaleDateString(undefined, { month: "short", day: "numeric" }),
        usd: byDay.get(key) ?? 0,
      };
    });
  }
  const byMonth = new Map<string, number>();
  for (const [date, usd] of byDay) {
    const month = date.slice(0, 7);
    byMonth.set(month, (byMonth.get(month) ?? 0) + usd);
  }
  let first: Date;
  if (period === "this_year") first = new Date(today.getFullYear(), 0, 1);
  else {
    const earliest = [...byMonth.keys()].sort()[0];
    first = earliest
      ? new Date(`${earliest}-01T00:00:00`)
      : new Date(today.getFullYear(), today.getMonth(), 1);
  }
  const out: Bucket[] = [];
  for (let d = new Date(first); d <= today; d = new Date(d.getFullYear(), d.getMonth() + 1, 1)) {
    const key = `${d.getFullYear()}-${pad(d.getMonth() + 1)}`;
    out.push({
      key,
      label: d.toLocaleDateString(undefined, { month: "short", year: "2-digit" }),
      usd: byMonth.get(key) ?? 0,
    });
  }
  return out;
}

/** Single-series column chart: one neutral ink, 4px rounded tops, hover readout. */
function SpendChart({ data, title }: { data: Bucket[]; title: string }) {
  const [hover, setHover] = useState<number | null>(null);
  const max = Math.max(...data.map((d) => d.usd), 0);
  const peak = data.findIndex((d) => d.usd === max && max > 0);
  const H = 140;
  const active = hover != null ? data[hover] : null;
  return (
    <figure className="rounded-xl border border-border p-4">
      <figcaption className="mb-3 flex items-baseline justify-between text-[13px]">
        <span className="font-medium">{title}</span>
        <span className="tabular text-fg-muted">
          {active ? `${active.label} · ${formatUsd(active.usd)}` : `Peak ${formatUsd(max)}`}
        </span>
      </figcaption>
      {max === 0 ? (
        <div className="flex h-[140px] items-center justify-center text-[13px] text-fg-subtle">
          No spending in this period
        </div>
      ) : (
        <div
          className="relative flex h-[140px] items-end gap-[2px] border-b border-border"
          role="img"
          aria-label={`${title}: ${data.map((d) => `${d.label} ${formatUsd(d.usd)}`).join(", ")}`}
          onPointerLeave={() => setHover(null)}
        >
          {data.map((d, i) => {
            const h = d.usd > 0 ? Math.max(2, (d.usd / max) * (H - 18)) : 0;
            return (
              <button
                key={d.key}
                type="button"
                aria-label={`${d.label}: ${formatUsd(d.usd)}`}
                onPointerEnter={() => setHover(i)}
                onFocus={() => setHover(i)}
                onBlur={() => setHover(null)}
                className="relative flex h-full min-w-0 flex-1 items-end justify-center outline-none"
              >
                {i === peak && hover == null ? (
                  <span
                    className="tabular absolute text-[11px] text-fg-muted"
                    style={{ bottom: h + 3 }}
                  >
                    {formatUsd(d.usd)}
                  </span>
                ) : null}
                <span
                  className="block w-full max-w-6 rounded-t-[4px] transition-colors"
                  style={{
                    height: h,
                    background: hover === i ? "var(--fg)" : "var(--fg-subtle)",
                  }}
                />
              </button>
            );
          })}
        </div>
      )}
      {data.length ? (
        <div className="tabular mt-1.5 flex justify-between text-[11px] text-fg-subtle">
          <span>{data[0]?.label}</span>
          <span>{data[data.length - 1]?.label}</span>
        </div>
      ) : null}
    </figure>
  );
}

function BudgetDialog({
  open,
  onClose,
  view,
}: {
  open: boolean;
  onClose: () => void;
  view: UsageView;
}) {
  const client = useQueryClient();
  const [value, setValue] = useState(view.budget_usd ? String(view.budget_usd) : "");
  const [pause, setPause] = useState(view.pause_when_over_budget);
  const [error, setError] = useState<string | null>(null);
  const save = async (budget: number | null) => {
    try {
      await api.setBudget(budget, pause);
      await client.invalidateQueries({ queryKey: ["usage"] });
      // Whether the budget is spent now.
      await client.invalidateQueries({ queryKey: keys.app });
      onClose();
    } catch (e) {
      setError(errorText(e));
    }
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title="Monthly budget"
      description="Offrecord estimates spending from list prices; your providers' invoices are the final word."
      footer={
        <>
          {view.budget_usd ? (
            <Button className="mr-auto" onClick={() => void save(null)}>
              Remove budget
            </Button>
          ) : null}
          <Button onClick={onClose}>Cancel</Button>
          <Button
            variant="primary"
            onClick={() => {
              const n = Number.parseFloat(value.replace(",", "."));
              if (!(n > 0)) setError("Enter an amount in US dollars.");
              else void save(n);
            }}
          >
            Save
          </Button>
        </>
      }
    >
      <div className="flex items-center gap-2">
        <span className="text-fg-muted">$</span>
        <Input
          autoFocus
          inputMode="decimal"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          placeholder="10"
          className="w-32"
        />
        <span className="text-[13px] text-fg-muted">per month</span>
      </div>
      <div className="mt-4 flex items-center justify-between gap-4 text-[13px]">
        <span>Pause automatic transcription and notes when it's reached</span>
        <Switch checked={pause} onChange={setPause} label="Pause when over budget" />
      </div>
      {error ? (
        <Notice tone="danger" className="mt-3">
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

function Table({ head, children }: { head: ReactNode[]; children: ReactNode }) {
  return (
    <div className="overflow-hidden rounded-xl border border-border">
      <table className="w-full text-[13px]">
        <thead className="bg-subtle text-left text-[12px] text-fg-muted">
          <tr>
            {head.map((h, i) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: static header
              <th key={i} className={`px-3 py-2 font-medium ${i > 0 ? "text-right" : ""}`}>
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="divide-y divide-border">{children}</tbody>
      </table>
    </div>
  );
}

export function UsagePage({ router, info }: { router: Router; info: AppInfo }) {
  const [period, setPeriod] = useState<UsagePeriod>("last30_days");
  const [editingBudget, setEditingBudget] = useState(false);
  const { data: view, error } = useQuery({
    queryKey: ["usage", period],
    queryFn: () => api.usageSummary(period),
  });
  const chart = useMemo(() => (view ? buckets(view, period) : []), [view, period]);
  const providerName = (id: string) => info.providers.find((p) => p.id === id)?.name ?? id;
  const s = view?.summary;
  const monthly = period === "this_year" || period === "all";

  return (
    <div className="flex h-full flex-col">
      <header className="drag-region h-12 shrink-0 border-b border-border" />
      <div className="flex-1 overflow-y-auto px-6 py-6">
        <div className="mx-auto max-w-4xl">
          <div className="mb-6 flex flex-wrap items-center justify-between gap-3">
            <h1 className="text-xl font-semibold tracking-tight">Usage and costs</h1>
            <Segmented value={period} onChange={setPeriod} options={PERIODS} />
          </div>
          {error ? <Notice tone="danger">{errorText(error)}</Notice> : null}
          {!view || !s ? (
            <Spinner />
          ) : (
            <div className="flex flex-col gap-6">
              <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
                <Tile label="Spent" value={formatUsd(s.total_usd)} sub={`${s.meetings} meetings`} />
                <Tile
                  label="Transcription"
                  value={formatUsd(s.transcription_usd)}
                  sub={`${formatHours(s.audio_ms)} of audio`}
                />
                <Tile
                  label="AI notes"
                  value={formatUsd(s.notes_usd)}
                  sub={`${formatCount(s.tokens)} tokens`}
                />
                <Tile
                  label="This month"
                  value={formatUsd(s.this_month_usd)}
                  sub={
                    view.budget_usd ? `of ${formatUsd(view.budget_usd)} budget` : "No budget set"
                  }
                />
              </div>

              <div className="rounded-xl border border-border p-4">
                <div className="flex items-center justify-between gap-4 text-[13px]">
                  <div>
                    <div className="font-medium">Monthly budget</div>
                    <div className="text-fg-muted">
                      {view.budget_usd
                        ? `${formatUsd(s.this_month_usd)} of ${formatUsd(view.budget_usd)} this month${
                            view.pause_when_over_budget
                              ? " · automatic processing pauses when it's reached"
                              : ""
                          }`
                        : "Set a monthly limit to keep spending in check."}
                    </div>
                  </div>
                  <Button size="sm" onClick={() => setEditingBudget(true)}>
                    <Pencil className="h-3.5 w-3.5" />
                    {view.budget_usd ? "Edit" : "Set budget"}
                  </Button>
                </div>
                {view.budget_usd ? (
                  <div
                    className="mt-3 h-2 overflow-hidden rounded-full bg-muted"
                    aria-hidden="true"
                  >
                    <div
                      className="h-full rounded-full"
                      style={{
                        width: `${Math.min(100, (s.this_month_usd / view.budget_usd) * 100)}%`,
                        background:
                          s.this_month_usd >= view.budget_usd ? "var(--record)" : "var(--fg)",
                      }}
                    />
                  </div>
                ) : null}
              </div>

              <SpendChart
                data={chart}
                title={monthly ? "Spending per month" : "Spending per day"}
              />

              <section>
                <h2 className="mb-3 text-[13px] font-semibold text-fg-muted">By provider</h2>
                {s.by_provider.length ? (
                  <Table head={["Provider", "Transcription", "Notes", "Total"]}>
                    {s.by_provider.map((p) => (
                      <tr key={p.provider}>
                        <td className="px-3 py-2">
                          <div className="font-medium">{providerName(p.provider)}</div>
                          <div className="tabular text-[12px] text-fg-subtle">
                            {p.requests} requests
                            {p.audio_ms ? ` · ${formatHours(p.audio_ms)} audio` : ""}
                            {p.tokens ? ` · ${formatCount(p.tokens)} tokens` : ""}
                          </div>
                        </td>
                        <td className="tabular px-3 py-2 text-right">
                          {formatUsd(p.transcription_usd)}
                        </td>
                        <td className="tabular px-3 py-2 text-right">{formatUsd(p.notes_usd)}</td>
                        <td className="tabular px-3 py-2 text-right font-medium">
                          {formatUsd(p.transcription_usd + p.notes_usd)}
                        </td>
                      </tr>
                    ))}
                  </Table>
                ) : (
                  <div className="text-[13px] text-fg-muted">Nothing processed in this period.</div>
                )}
              </section>

              <section>
                <h2 className="mb-3 text-[13px] font-semibold text-fg-muted">By meeting</h2>
                {s.by_meeting.length ? (
                  <Table head={["Meeting", "Transcription", "Notes", "Total"]}>
                    {s.by_meeting.slice(0, 100).map((m) => (
                      <tr
                        key={m.meeting_id}
                        className="cursor-default hover:bg-subtle"
                        onClick={() => router.go({ view: "meeting", id: m.meeting_id })}
                      >
                        <td className="px-3 py-2">
                          <div className="font-medium">{m.title || "Untitled"}</div>
                          {m.last_at ? (
                            <div className="text-[12px] text-fg-subtle">
                              {new Date(m.last_at).toLocaleDateString(undefined, {
                                month: "short",
                                day: "numeric",
                                year: "numeric",
                              })}
                            </div>
                          ) : null}
                        </td>
                        <td className="tabular px-3 py-2 text-right">
                          {formatUsd(m.transcription_usd)}
                        </td>
                        <td className="tabular px-3 py-2 text-right">{formatUsd(m.notes_usd)}</td>
                        <td className="tabular px-3 py-2 text-right font-medium">
                          {formatUsd(m.transcription_usd + m.notes_usd)}
                        </td>
                      </tr>
                    ))}
                  </Table>
                ) : (
                  <div className="text-[13px] text-fg-muted">Nothing processed in this period.</div>
                )}
              </section>

              <p className="text-[12px] text-fg-subtle">
                Estimates from the audio length and tokens of each request at list prices (checked{" "}
                {view.prices_as_of}). OpenRouter reports exact costs, and so does xAI for notes and
                names. Local models are free. Your providers' invoices are the final word.
                {s.unpriced_requests
                  ? ` ${s.unpriced_requests} requests used models without a known price and are not counted.`
                  : ""}
              </p>
            </div>
          )}
        </div>
      </div>
      {view && editingBudget ? (
        <BudgetDialog open onClose={() => setEditingBudget(false)} view={view} />
      ) : null}
    </div>
  );
}
