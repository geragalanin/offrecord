// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MeetingTags } from "./Tags";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));

const library = ["Hiring", "Sales call"].map((name) => ({ name, count: 1, spellings: 1 }));
const changes = () => invoke.mock.calls.filter(([command]) => /_meeting_tag$/.test(command));

async function open(): Promise<HTMLInputElement> {
  fireEvent.click(screen.getByLabelText("Add tag"));
  return (await screen.findByLabelText("Tag")) as HTMLInputElement;
}
const enter = (field: HTMLInputElement) =>
  act(async () => void fireEvent.keyDown(field, { key: "Enter" }));

beforeEach(() => {
  invoke.mockReset().mockResolvedValue("");
  render(
    <MeetingTags
      meetingId="m"
      tags={["Hiring", "Sales call"]}
      library={library}
      onOpenTag={() => {}}
      onError={() => {}}
    />,
  );
});
afterEach(cleanup);

it("Enter in an empty field takes off nothing, also after the list was closed with text", async () => {
  let field = await open();
  await enter(field);
  fireEvent.change(field, { target: { value: "hir" } });
  fireEvent.keyDown(field, { key: "Escape" });
  await waitFor(() => expect(screen.queryByLabelText("Tag")).toBeNull());
  field = await open();
  expect(field.value).toBe("");
  await enter(field);
  expect(changes()).toEqual([]);
});

it("Enter creates the tag that was typed, not one that contains it", async () => {
  const field = await open();
  fireEvent.change(field, { target: { value: "Sales" } });
  await enter(field);
  expect(changes()).toEqual([["add_meeting_tag", { id: "m", tag: "Sales" }]]);
});
