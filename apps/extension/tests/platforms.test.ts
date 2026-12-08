import { describe, expect, it } from "vitest";
import { CALL_PAGE_MATCHES, platformForUrl } from "@/lib/platforms";
import { displayName } from "@/lib/platforms/common";
import * as meet from "@/lib/platforms/meet";
import * as teams from "@/lib/platforms/teams";

function page(html: string, title = "Meet - Weekly sync"): Document {
  const doc = document.implementation.createHTMLDocument(title);
  doc.title = title;
  doc.body.innerHTML = html;
  return doc;
}

describe("platform registry", () => {
  it("matches call pages by host", () => {
    expect(platformForUrl("https://meet.google.com/abc-defg-hij")?.id).toBe("google-meet");
    expect(platformForUrl("https://teams.microsoft.com/v2/")?.id).toBe("microsoft-teams");
    expect(platformForUrl("https://teams.live.com/meet/123")?.id).toBe("microsoft-teams");
    expect(platformForUrl("https://teams.cloud.microsoft/")?.id).toBe("microsoft-teams");
    expect(platformForUrl("https://evil.example/teams.microsoft.com")).toBeNull();
    expect(platformForUrl("http://meet.google.com/")).toBeNull();
    expect(platformForUrl(undefined)).toBeNull();
    expect(CALL_PAGE_MATCHES).toContain("https://teams.microsoft.com/*");
  });

  it("accepts names and rejects placeholders and machine tokens", () => {
    expect(displayName("Anna Petrova (You)")).toBe("Anna Petrova");
    expect(displayName("Jean-Luc Picard")).toBe("Jean-Luc Picard");
    expect(displayName("voice-level-stream-outline")).toBeNull();
    expect(displayName("videoTile")).toBeNull();
    expect(displayName("Unknown user")).toBeNull();
    expect(displayName("10:42 AM")).toBeNull();
    expect(displayName("")).toBeNull();
  });
});

describe("Meet page", () => {
  it("detects the call and the mute state from icon ligatures", () => {
    const doc = page(`
      <button data-is-muted="true" aria-label="Выключить камеру"><i>videocam_off</i></button>
      <button data-is-muted="false" aria-label="Выключить микрофон (⌘ + D)"><i>mic</i></button>
      <button aria-label="Покинуть видеовстречу"><i>call_end</i></button>`);
    expect(meet.readInCall(doc)).toBe(true);
    expect(meet.readMicMuted(doc)).toBe(false);
  });

  it("returns null when the mute state is unknown", () => {
    const doc = page(`<button><i>call_end</i></button>`);
    expect(meet.readMicMuted(doc)).toBeNull();
    expect(meet.readInCall(page("<div>lobby</div>"))).toBe(false);
  });

  it("reads participants and marks the user", () => {
    const doc = page(`
      <div data-participant-id="a" data-self-name="Anna Petrova"></div>
      <div data-participant-id="b"><span data-self-name="Georgy (You)"></span></div>
      <div data-participant-id="a" data-self-name="Anna Petrova"></div>`);
    expect(meet.readParticipants(doc)).toEqual([
      { id: "a", name: "Anna Petrova", is_self: false },
      { id: "b", name: "Georgy", is_self: true },
    ]);
    expect(meet.readTitle(doc)).toBe("Meet - Weekly sync");
  });
});

describe("Teams page", () => {
  it("is in a call only while the hang-up button is shown", () => {
    expect(teams.readInCall(page(`<button id="hangup-button" aria-label="Leave"></button>`))).toBe(
      true,
    );
    expect(teams.readInCall(page(`<button data-tid="hangup-main-btn"></button>`))).toBe(true);
    expect(teams.readInCall(page(`<button data-tid="prejoin-join-button">Join now</button>`))).toBe(
      false,
    );
  });

  it("reads the mute state from data-state, then from the label", () => {
    const state = (html: string) => teams.readMicMuted(page(html));
    expect(state(`<button id="microphone-button" data-state="mic-off"></button>`)).toBe(true);
    expect(state(`<button id="microphone-button" data-state="mic"></button>`)).toBe(false);
    expect(
      state(`<button data-tid="toggle-mute" aria-label="Unmute mic (Ctrl+Shift+M)"></button>`),
    ).toBe(true);
    expect(
      state(`<button data-tid="toggle-mute" aria-label="Mute mic (Ctrl+Shift+M)"></button>`),
    ).toBe(false);
    expect(state(`<button id="microphone-button" aria-label="Выключить микрофон"></button>`)).toBe(
      false,
    );
    expect(state(`<button id="microphone-button" aria-label="Mic"></button>`)).toBeNull();
    // The pre-join switch is not the call toolbar button.
    expect(state(`<input data-tid="toggle-mute" role="switch" />`)).toBeNull();
  });

  it("takes the meeting name from the page title", () => {
    expect(teams.readTitle(page("", "Weekly sync | Microsoft Teams"))).toBe("Weekly sync");
    expect(teams.readTitle(page("", "(3) Chat | Design review | Microsoft Teams"))).toBe(
      "Design review",
    );
    expect(teams.readTitle(page("", "Calendar | Microsoft Teams"))).toBeNull();
  });

  it("reads participant names from tiles and skips machine ids", () => {
    const doc = page(`
      <div data-participant-id="p1"><div data-stream-type="Video" data-tid="Anna Petrova"></div></div>
      <div data-stream-type="Video" data-tid="video-stream-2" aria-label="Boris Ivanov, video on"></div>
      <div data-tid="participant-tile-3"><span data-tid="participant-display-name">Georgy (You)</span></div>
      <div data-stream-type="Video" data-tid="voice-level-stream-outline"></div>`);
    expect(teams.readParticipants(doc)).toEqual([
      { id: "p1", name: "Anna Petrova", is_self: false },
      { id: "Boris Ivanov", name: "Boris Ivanov", is_self: false },
      { id: "Georgy", name: "Georgy", is_self: true },
    ]);
  });

  it("reports its platform", () => {
    const loc = new URL("https://teams.microsoft.com/v2/") as unknown as Location;
    const state = teams.readState(page(`<button id="hangup-button"></button>`), loc);
    expect(state).toMatchObject({ platform: "microsoft-teams", inCall: true, muted: null });
  });
});
