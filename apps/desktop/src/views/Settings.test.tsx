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
        info={{ templates } as unknown as AppInfo}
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
});
