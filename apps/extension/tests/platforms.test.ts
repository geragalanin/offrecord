import { describe, expect, it } from "vitest";
import { CALL_PAGE_MATCHES, platformForUrl } from "@/lib/platforms";
import { displayName, plainName } from "@/lib/platforms/common";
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
    expect(plainName("  Max   (EU) ")).toBe("Max (EU)");
    expect(plainName("mic_off")).toBeNull();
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

  it("takes the title from the page", () => {
    expect(meet.readTitle(page(""))).toBe("Meet - Weekly sync");
  });
});

describe("Meet participants", () => {
  // The structure of Meet's page in December 2026, cut down to what tells
  // people apart; the names are made up.
  const icon = (name: string) => `<i class="google-symbols notranslate">${name}</i>`;
  const control = (name: string, label: string) =>
    `<button aria-label="${label}"><span aria-hidden="true">${icon(name)}</span></button>
     <div role="tooltip">${label}</div>`;
  const box = (device: number, controls: string, label: string) => {
    const id = `spaces/aBcDeF/devices/${device}`;
    return `
      <div data-participant-id="${id}" data-requested-participant-id="${id}" data-tile-media-id="${id}">
        <div>${controls}</div>
        ${label}
        <i class="google-material-icons notranslate">devices</i>
        <div aria-hidden="true"><span class="notranslate"></span></div>
      </div>`;
  };
  const label = (name: string, before = "") => `
    <div>${before}<span><span class="notranslate">${name}</span></span>
      <div role="tooltip">${name}</div></div>`;
  const tile = (device: number, name: string) =>
    box(
      device,
      control("keep_outline", `Pin ${name} to your main screen`) +
        control("mic_off", "You can't unmute someone else") +
        control("more_vert", `More options for ${name}`),
      label(name),
    );
  const ownTile = (device: number, name: string) =>
    box(
      device,
      control("frame_person", "Изменить кадрирование") +
        control("visual_effects", "Фон и эффекты") +
        control("more_vert", `Другие параметры для пользователя ${name}`),
      label(name),
    );
  /** A shared screen fills the stage without a name, or is a tile among others. */
  const screenInFront = (device: number, controls = ["keep_off", "zoom_in", "open_in_full"]) =>
    box(device, controls.map((name) => control(name, name)).join(""), "");
  const screenTile = (device: number, name: string) =>
    box(
      device,
      control("keep_outline", "Pin") + control("volume_off", "You can't unmute someone else"),
      label(
        `${name} (Presentation)`,
        `<span aria-hidden="true"><i class="google-material-icons notranslate">present_to_all</i></span>`,
      ),
    );
  const row = (device: number, name: string, after = "") => `
    <div role="listitem" aria-label="${name}" data-participant-id="spaces/aBcDeF/devices/${device}">
      <div><span>${name}</span>${after}</div>
      <button disabled aria-label="You can't unmute someone else">
        <span class="notranslate"><i class="google-material-icons notranslate">devices</i></span>
      </button>
      ${control("more_vert", "More actions")}
    </div>`;
  const peopleButton = (count: number) => `
    <div role="button" aria-haspopup="dialog"><span>People</span>
      <div><div>${count}</div><div><span data-avatar-count="${Math.min(count, 3)}"></span></div></div>
    </div>`;
  const id = (device: number) => `spaces/aBcDeF/devices/${device}`;

  const vera = { id: id(1), name: "Vera Sokolova", is_self: true };
  const anna = { id: id(2), name: "Anna Petrova", is_self: false };
  const boris = { id: id(3), name: "Boris Ivanov", is_self: false };

  it("reads everyone in a grid and tells the user apart in any language", () => {
    const doc = page(
      peopleButton(3) + tile(2, anna.name) + tile(3, boris.name) + ownTile(1, vera.name),
    );
    expect(meet.readParticipants(doc)).toEqual({ participants: [anna, boris, vera], others: 2 });
  });

  it("gives Meet's count when a layout with one person in front hides the rest", () => {
    const doc = page(peopleButton(3) + tile(2, anna.name) + ownTile(1, vera.name));
    expect(meet.readParticipants(doc)).toEqual({ participants: [anna, vera], others: 2 });
    const pinned = box(2, control("keep_off", "Unpin") + control("mic_off", "Mute"), label("Anna"));
    expect(meet.readParticipants(page(peopleButton(3) + pinned))).toEqual({
      participants: [{ ...anna, name: "Anna" }],
      others: 2,
    });
  });

  it("fills the list from the People panel once it was opened", () => {
    const panel = (self: string) =>
      row(1, vera.name, `<span>${self}</span><div>Meeting host</div>`) +
      row(2, anna.name) +
      row(3, "Max (EU)");
    const all = { participants: [vera, anna, { ...boris, name: "Max (EU)" }], others: 2 };
    for (const you of ["(You)", "(Ich)", "(Ви)", "（あなた）"]) {
      expect(meet.readParticipants(page(peopleButton(3) + panel(you)))).toEqual(all);
    }
    // In any other language the user's own tile tells which row is theirs.
    const doc = page(peopleButton(3) + ownTile(1, vera.name) + panel("(Mi)"));
    expect(meet.readParticipants(doc)).toEqual(all);
  });

  it("does not take a shared screen for a person", () => {
    // Meet counts the screen too.
    const people = peopleButton(3) + tile(2, anna.name) + ownTile(1, vera.name);
    const both = { participants: [anna, vera], others: 1 };
    const read = (html: string) => meet.readParticipants(page(people + html));
    expect(read(screenInFront(4))).toEqual(both);
    expect(read(screenInFront(4, ["open_in_full"]))).toEqual(both);
    expect(read(screenInFront(4, ["keep_off"]))).toEqual(both);
    expect(read(screenTile(4, anna.name))).toEqual(both);
    // The People panel lists the screen under the name of whoever shares it.
    expect(read(screenInFront(4) + row(4, anna.name))).toEqual(both);
  });

  it("counts a tile too small for a name as a person", () => {
    const tiny = (device: number) => box(device, control("more_vert", "More options"), "");
    const doc = page(peopleButton(3) + tiny(1) + tiny(2));
    const nameless = (device: number) => ({ id: id(device), name: "", is_self: false });
    expect(meet.readParticipants(doc)).toEqual({
      participants: [nameless(1), nameless(2)],
      others: 2,
    });
    const screen = screenInFront(4, ["more_vert", "zoom_in", "open_in_new", "open_in_full"]);
    const shared = page(peopleButton(4) + tiny(1) + screen);
    expect(meet.readParticipants(shared)).toEqual({ participants: [nameless(1)], others: 2 });
  });

  it("reads the user's name from their minimized tile", () => {
    const bar = `<div><i class="google-material-icons notranslate">devices</i>
      <span><span class="notranslate">${vera.name}</span></span>
      <span>${control("open_in_full", "Expand")}</span></div>`;
    const user = { ...vera, id: "minimized" };
    const main = (html: string) => page(`${peopleButton(2)}<main><div>${html}</div></main>`);
    expect(meet.readParticipants(main(`<div>${tile(2, anna.name)}</div>${bar}`))).toEqual({
      participants: [anna, user],
      others: 1,
    });
    // The same button on a tile makes it fill the window.
    const inFront = box(2, control("open_in_full", "Enter Full Screen"), label(anna.name));
    for (const stage of [inFront, screenInFront(4) + tile(2, anna.name)]) {
      expect(meet.readParticipants(main(stage)).participants).toEqual([anna]);
    }
  });

  it("finds the tiles in the picture-in-picture window", () => {
    const doc = page(peopleButton(3));
    // For a moment they are neither here nor there.
    expect(meet.readParticipants(doc)).toEqual({ participants: [] });
    const own = box(1, control("frame_person", "Reframe"), label(vera.name));
    const pip = page(screenInFront(4, ["keep_off"]) + tile(2, anna.name) + own);
    Object.defineProperty(doc, "defaultView", {
      value: { documentPictureInPicture: { window: { document: pip } } },
    });
    expect(meet.readParticipants(doc)).toEqual({ participants: [anna, vera], others: 1 });
  });

  it("says when nobody else is there, and when it can't tell", () => {
    expect(meet.readParticipants(page(peopleButton(1)))).toEqual({ participants: [], others: 0 });
    expect(meet.readParticipants(page(peopleButton(1) + ownTile(1, vera.name)))).toEqual({
      participants: [vera],
      others: 0,
    });
    const people = tile(2, anna.name) + ownTile(1, vera.name);
    expect(meet.readParticipants(page(people))).toEqual({ participants: [anna, vera] });
    // A person dialed in, whose number is no name.
    const phone = page(peopleButton(3) + people + tile(3, "+44 •••• ••12"));
    expect(meet.readParticipants(phone)).toEqual({
      participants: [anna, vera, { ...boris, name: "" }],
      others: 2,
    });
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
    expect(teams.readParticipants(doc)).toEqual({
      participants: [
        { id: "p1", name: "Anna Petrova", is_self: false },
        { id: "Boris Ivanov", name: "Boris Ivanov", is_self: false },
        { id: "Georgy", name: "Georgy", is_self: true },
      ],
    });
  });

  it("reports its platform", () => {
    const loc = new URL("https://teams.microsoft.com/v2/") as unknown as Location;
    const state = teams.readState(page(`<button id="hangup-button"></button>`), loc);
    expect(state).toMatchObject({ platform: "microsoft-teams", inCall: true, muted: null });
  });
});
