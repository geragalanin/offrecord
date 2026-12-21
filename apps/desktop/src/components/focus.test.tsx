// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Button, Dialog, Input, Menu, Select } from "./ui";

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  Object.assign(Element.prototype, { scrollIntoView() {}, hasPointerCapture: () => false });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

/** Several turns of the event loop: what is waited for may take a few, however slow each is. */
const settle = () =>
  act(async () => {
    for (let i = 0; i < 6; i++) await new Promise((resolve) => setTimeout(resolve, 4));
  });
const focused = () => document.activeElement?.getAttribute("aria-label");
async function press(el: Element, key: string) {
  (el as HTMLElement).focus();
  fireEvent.keyDown(el, { key });
  await settle();
}

function Page({ from }: { from: "menu" | "list" | "button" }) {
  const [isOpen, setIsOpen] = useState(false);
  const [isGone, setIsGone] = useState(false);
  const other = useRef<HTMLButtonElement | null>(null);
  const options = [
    { value: "a", label: "A kind", state: "2 versions", hint: "What it is" },
    { value: "new", label: "New…", action: true },
  ];
  return (
    <>
      {from === "menu" ? (
        <Menu.Root>
          <Menu.Trigger asChild>
            <Button aria-label="More">…</Button>
          </Menu.Trigger>
          <Menu.Content>
            <Menu.Item onSelect={() => setIsOpen(true)}>Rename</Menu.Item>
          </Menu.Content>
        </Menu.Root>
      ) : null}
      {from === "list" ? (
        <Select ariaLabel="Kind" value="a" onChange={() => setIsOpen(true)} options={options} />
      ) : null}
      {from === "button" && !isGone ? (
        <Button aria-label="Delete" onClick={() => setIsOpen(true)}>
          Delete
        </Button>
      ) : null}
      <Button aria-label="Other" ref={other}>
        Other
      </Button>
      <Dialog open={isOpen} onOpenChange={setIsOpen} title="Rename it" returnTo={other}>
        <Input autoFocus aria-label="Name" />
        <Button onClick={() => setIsGone(true)}>Go</Button>
      </Dialog>
    </>
  );
}

it("goes to the field of a dialog from a menu, and back to the menu's button", async () => {
  render(<Page from="menu" />);
  await press(screen.getByLabelText("More"), "Enter");
  await press(screen.getByRole("menuitem"), "Enter");
  expect(focused()).toBe("Name");
  await press(document.activeElement as Element, "Escape");
  expect(focused()).toBe("More");
});

it("goes to the field of a dialog from a list, and back to the list", async () => {
  render(<Page from="list" />);
  await press(screen.getByLabelText("Kind"), "Enter");
  await press(screen.getAllByRole("option")[1] as Element, "Enter");
  expect(focused()).toBe("Name");
  await press(document.activeElement as Element, "Escape");
  expect(focused()).toBe("Kind");
});

it("goes elsewhere when the button that opened the dialog is gone", async () => {
  render(<Page from="button" />);
  screen.getByLabelText("Delete").focus();
  fireEvent.click(screen.getByLabelText("Delete"));
  await settle();
  fireEvent.click(screen.getByText("Go"));
  await press(screen.getByLabelText("Name"), "Escape");
  expect(focused()).toBe("Other");
});

it("reads out how an option of a list stands", async () => {
  render(<Page from="list" />);
  await press(screen.getByLabelText("Kind"), "Enter");
  const described = screen.getAllByRole("option").map((o) =>
    (o.getAttribute("aria-describedby") ?? "")
      .split(" ")
      .map((id) => document.getElementById(id)?.textContent ?? "")
      .join(", "),
  );
  expect(described).toEqual(["2 versions, What it is", ""]);
});
