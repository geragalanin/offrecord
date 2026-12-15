import type { CallParticipants, CallState, PlatformId } from "../messages";
import type { Box } from "../place";
import { hostMatches } from "./common";
import * as meet from "./meet";
import * as teams from "./teams";

/** A web call app whose page Offrecord can read. */
export interface CallPlatform {
  id: PlatformId;
  /** "Google Meet" */
  name: string;
  /** "Meet", used in short hints. */
  short: string;
  hosts: readonly string[];
  readState(doc?: Document, loc?: Location): CallState;
  readParticipants(doc?: Document): CallParticipants;
  /** Where the page's buttons are, so the pill doesn't cover one. */
  readControls?(doc?: Document): Box[];
}

export const PLATFORMS: readonly CallPlatform[] = [
  {
    id: "google-meet",
    name: "Google Meet",
    short: "Meet",
    hosts: meet.MEET_HOSTS,
    readState: meet.readState,
    readParticipants: meet.readParticipants,
    readControls: meet.readControls,
  },
  {
    id: "microsoft-teams",
    name: "Microsoft Teams",
    short: "Teams",
    hosts: teams.TEAMS_HOSTS,
    readState: teams.readState,
    readParticipants: teams.readParticipants,
  },
];

/** Content script match patterns for every supported call page. */
export const CALL_PAGE_MATCHES: string[] = PLATFORMS.flatMap((p) =>
  p.hosts.map((host) => `https://${host}/*`),
);

export function platformForUrl(url: string | undefined): CallPlatform | null {
  return PLATFORMS.find((p) => hostMatches(url, p.hosts)) ?? null;
}
