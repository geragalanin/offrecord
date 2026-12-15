import { cleanup, render } from "@testing-library/react";
import type { ReactElement } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { Badge, Button, Input, Notice, Select, Spinner, Textarea } from "./ui";

afterEach(cleanup);

/** The classes of the element a component draws. */
const classesOf = (ui: ReactElement) => [
  ...(render(ui).container.firstElementChild as Element).classList,
];

type Draw = (className?: string) => ReactElement;
const input: Draw = (c) => <Input className={c} />;
const textarea: Draw = (c) => <Textarea className={c} />;
const select: Draw = (c) => <Select value="" onChange={() => {}} options={[]} className={c} />;
const button: Draw = (c) => <Button className={c} />;
const spinner: Draw = (c) => <Spinner className={c} />;
const badge: Draw = (c) => <Badge className={c}>Auto</Badge>;
const notice: Draw = (c) => <Notice className={c}>Saved</Notice>;

describe("a class the caller passes", () => {
  // Tailwind's stylesheet has `.h-7` before `.h-8`: with both left on the
  // element, the default would win.
  it.each([
    ["Input", input, "h-7 w-44 px-1.5", "h-8 w-full px-2.5"],
    ["Textarea", textarea, "w-44 py-1", "w-full py-2"],
    ["Select", select, "h-7 px-1.5", "h-8 px-2.5"],
    ["Button", button, "h-7 px-2", "h-8 px-3"],
    ["Spinner", spinner, "h-3 w-3", "h-3.5 w-3.5"],
    ["Badge", badge, "border-border-strong text-fg", "border-border text-fg-muted"],
    ["Notice", notice, "px-2 py-1", "px-3 py-2"],
  ])("replaces the default it competes with in %s", (_, draw, passed, defaults) => {
    expect(classesOf(draw())).toEqual(expect.arrayContaining(defaults.split(" ")));
    const classes = classesOf(draw(passed));
    expect(classes).toEqual(expect.arrayContaining(passed.split(" ")));
    for (const c of defaults.split(" ")) expect(classes).not.toContain(c);
  });

  it("leaves the defaults it doesn't compete with", () => {
    // Room for an icon on the left only; a margin competes with nothing.
    expect(classesOf(input("mt-1.5 pl-8"))).toEqual([...classesOf(input()), "mt-1.5", "pl-8"]);
  });
});

it("gives a field and a select beside it the same height", () => {
  const height = (ui: ReactElement) => classesOf(ui).filter((c) => /^h-/.test(c));
  expect(height(input())).toEqual(height(select()));
  expect(height(input("h-7"))).toEqual(height(select("h-7")));
});
