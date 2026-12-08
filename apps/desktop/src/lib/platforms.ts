/** Display names of the `platform` ids recorders write into meeting.json. */
const NAMES: Record<string, string> = {
  "google-meet": "Google Meet",
  "microsoft-teams": "Microsoft Teams",
  zoom: "Zoom",
  webex: "Webex",
  slack: "Slack",
};

export function platformName(platform: string | null | undefined): string | null {
  if (!platform) return null;
  return NAMES[platform] ?? platform;
}
