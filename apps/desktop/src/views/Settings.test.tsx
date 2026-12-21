// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppInfo, Template } from "../lib/api";
import type { Router } from "../lib/route";
import { SettingsView } from "./Settings";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

const template = (id: string, name: string, over: Partial<Template> = {}): Template => ({
  id,
  name,
  description: `About ${name}`,
  prompt: "…",
  builtin: false,
  customized: false,
  ...over,
});

beforeEach(() => {
  invoke.mockReset().mockResolvedValue(undefined);
  const templates = [
    template("general-notes", "General notes", { customized: true }),
    template("key-takeaways", "Key takeaways", { builtin: true }),
    template("email-1a2b3c", "Email"),
  ];
  render(
    <QueryClientProvider client={new QueryClient()}>
      <SettingsView
        router={{} as Router}
        info={
          { templates, config: { summary: { template: "email-1a2b3c" } } } as unknown as AppInfo
        }
        section="templates"
      />
    </QueryClientProvider>,
  );
});
afterEach(cleanup);

const deleted = () => invoke.mock.calls.filter(([command]) => command === "delete_template");

it("asks before it deletes a template", async () => {
  fireEvent.click(screen.getByLabelText("Delete Email"));
  const dialog = await screen.findByRole("dialog");
  expect(dialog.textContent).toContain("Delete the template “Email”?");
  expect(dialog.textContent).toContain("New meetings get general notes then.");
  expect(dialog.textContent).toContain("Notes that are already written stay in their meetings.");
  fireEvent.click(screen.getByText("Cancel"));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(deleted()).toEqual([]);

  fireEvent.click(screen.getByLabelText("Delete Email"));
  fireEvent.click(await screen.findByRole("button", { name: "Delete" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(deleted()).toEqual([["delete_template", { id: "email-1a2b3c" }]]);
});

it("says that a built-in template comes back in place of the user's version", async () => {
  expect(screen.queryByLabelText("Delete Key takeaways")).toBeNull();
  fireEvent.click(screen.getByLabelText("Delete General notes"));
  const dialog = await screen.findByRole("dialog");
  expect(dialog.textContent).toContain("Delete your version of “General notes”?");
  expect(dialog.textContent).toContain("The built-in template comes back in its place.");
  expect(dialog.textContent).not.toContain("New meetings");
});

const saved = () => invoke.mock.calls.filter(([command]) => command === "save_template");
const prompt = () => screen.getByPlaceholderText(/What the notes should contain/);
const isClosed = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
async function edit(button: HTMLElement) {
  fireEvent.click(button);
  await screen.findByRole("dialog");
}

it("keeps what was typed into the editor when it is closed by accident", async () => {
  await edit(screen.getByText("New template"));
  fireEvent.change(prompt(), { target: { value: "A long and careful prompt" } });
  fireEvent.keyDown(prompt(), { key: "Escape" });
  await isClosed();
  // Of this one only.
  await edit(screen.getByText("Customize"));
  expect(prompt()).toHaveProperty("value", "…");
  fireEvent.click(screen.getByText("Cancel"));
  await isClosed();
  await edit(screen.getByText("New template"));
  expect(prompt()).toHaveProperty("value", "A long and careful prompt");
  fireEvent.click(screen.getByText("Cancel"));
  await isClosed();
  await edit(screen.getByText("New template"));
  expect(prompt()).toHaveProperty("value", "");
  fireEvent.click(screen.getByText("Cancel"));
});

it("saves a template once, and forgets an error of the last time", async () => {
  invoke.mockRejectedValueOnce("Name and instructions are required.");
  await edit(screen.getByText("New template"));
  fireEvent.click(screen.getByText("Save"));
  expect(await screen.findByText("Name and instructions are required.")).toBeTruthy();
  fireEvent.click(screen.getByText("Cancel"));
  await isClosed();
  await edit(screen.getByText("New template"));
  expect(screen.queryByText("Name and instructions are required.")).toBeNull();

  invoke.mockReset().mockImplementation(() => new Promise((resolve) => setTimeout(resolve, 20)));
  fireEvent.change(prompt(), { target: { value: "Write an email." } });
  fireEvent.click(screen.getByText("Save"));
  fireEvent.click(screen.getByText("Save"));
  await isClosed();
  expect(saved()).toEqual([
    ["save_template", { id: "", name: "", description: "", prompt: "Write an email." }],
  ]);
});
