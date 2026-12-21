import { ArrowLeft } from "lucide-react";
import type { ReactNode } from "react";
import { Button, PillTabs } from "./ui";

export type MeetingTab = "notes" | "transcript";

/**
 * The layout of a recording's page. The same while the recording is on its way
 * into the library and once it is there, so the page fills in without jumping.
 */
export function MeetingFrame({
  onBack,
  actions,
  title,
  facts,
  tags,
  notices,
  player,
  tab,
  onTab,
  children,
}: {
  onBack: () => void;
  /** Buttons at the top right. */
  actions?: ReactNode;
  title: ReactNode;
  /** The line under the title: when, how long, where. */
  facts: ReactNode;
  tags?: ReactNode;
  notices?: ReactNode;
  /** The left column. */
  player: ReactNode;
  tab: MeetingTab;
  onTab: (tab: MeetingTab) => void;
  /** What the chosen tab shows. */
  children: ReactNode;
}) {
  return (
    <div className="flex h-full flex-col">
      <header className="drag-region flex h-12 shrink-0 items-center gap-2 border-b border-border px-4">
        <Button variant="ghost" size="icon" onClick={onBack} aria-label="Back">
          <ArrowLeft className="h-4 w-4" />
        </Button>
        <div className="flex-1" />
        {actions}
      </header>

      {/* A wide window keeps the player in place: each column scrolls on its own.
          A narrow one stacks them and scrolls the page. */}
      <div className="min-h-0 flex-1 overflow-y-auto lg:overflow-hidden">
        <div className="mx-auto max-w-[1400px] px-6 py-6 lg:flex lg:h-full lg:flex-col lg:pb-0">
          <div className="mb-5 shrink-0">
            {title}
            {/* As high as with the tags, which a recording gets once it is saved. */}
            <div className="mt-1.5 flex min-h-6 flex-wrap items-center gap-1.5">
              {/* One line with the tags, twice as far apart. */}
              <div className="contents text-[13px] text-fg-muted *:mr-1.5">{facts}</div>
              {tags}
            </div>
          </div>

          {notices}

          <div className="grid gap-8 lg:min-h-0 lg:flex-1 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.05fr)] lg:grid-rows-[minmax(0,1fr)]">
            {player}
            <div className="flex min-w-0 flex-col">
              <div className="mb-3 shrink-0">
                <PillTabs
                  value={tab}
                  onChange={onTab}
                  tabs={[
                    { value: "notes", label: "Notes" },
                    { value: "transcript", label: "Transcript" },
                  ]}
                />
              </div>
              {/* A scroller cuts off what is outside of it, so the 4 px that the
                  focus ring of a button at the edge takes are inside. */}
              <div
                data-scroll-column
                className="lg:-mx-1 lg:min-h-0 lg:flex-1 lg:overflow-y-auto lg:px-1 lg:pb-6"
              >
                <div className="pt-1">{children}</div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
