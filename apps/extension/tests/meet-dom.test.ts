import { describe, expect, it } from "vitest";
import { readInCall, readMicMuted, readParticipants, readTitle } from "@/lib/meet-dom";

function page(html: string): Document {
  const doc = document.implementation.createHTMLDocument("Meet - Weekly sync");
  doc.title = "Meet - Weekly sync";
  doc.body.innerHTML = html;
  return doc;
}

describe("Meet DOM readers", () => {
  it("detects the call and the mute state from icon ligatures", () => {
    const doc = page(`
      <button data-is-muted="true" aria-label="Выключить камеру"><i>videocam_off</i></button>
      <button data-is-muted="false" aria-label="Выключить микрофон (⌘ + D)"><i>mic</i></button>
      <button aria-label="Покинуть видеовстречу"><i>call_end</i></button>`);
    expect(readInCall(doc)).toBe(true);
    expect(readMicMuted(doc)).toBe(false);
  });

  it("returns null when the mute state is unknown", () => {
    const doc = page(`<button><i>call_end</i></button>`);
    expect(readMicMuted(doc)).toBeNull();
    expect(readInCall(page("<div>lobby</div>"))).toBe(false);
  });

  it("reads participants and marks the user", () => {
    const doc = page(`
      <div data-participant-id="a" data-self-name="Anna Petrova"></div>
      <div data-participant-id="b"><span data-self-name="Georgy (You)"></span></div>
      <div data-participant-id="a" data-self-name="Anna Petrova"></div>`);
    expect(readParticipants(doc)).toEqual([
      { id: "a", name: "Anna Petrova", is_self: false },
      { id: "b", name: "Georgy", is_self: true },
    ]);
    expect(readTitle(doc)).toBe("Meet - Weekly sync");
  });
});
