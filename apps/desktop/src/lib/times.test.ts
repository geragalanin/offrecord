import { expect, it } from "vitest";
import { markTimes, type Node } from "./times";

const text = (value: string): Node => ({ type: "text", value });
const element = (tagName: string, ...children: Node[]): Node => ({
  type: "element",
  tagName,
  children,
});
/** The tree as HTML, which is easier to read. */
const html = (node: Node): string => {
  const inside = (node.children ?? []).map(html).join("");
  if (node.type === "text") return node.value ?? "";
  return node.tagName ? `<${node.tagName}>${inside}</${node.tagName}>` : inside;
};
const marked = (...children: Node[]) => {
  const root = { type: "root", children };
  markTimes()(root);
  return html(root);
};

it("marks times wherever they are in the notes", () => {
  expect(marked(element("p", text("Agreed [00:09], again [1:02:05].")))).toBe(
    "<p>Agreed <time>00:09</time>, again <time>1:02:05</time>.</p>",
  );
  expect(marked(element("li", element("strong", text("Introduction [02:45]:")), text(" Hi")))).toBe(
    "<li><strong>Introduction <time>02:45</time>:</strong> Hi</li>",
  );
  expect(marked(element("h2", text("[12:05]")), element("td", text("[00:01]")))).toBe(
    "<h2><time>12:05</time></h2><td><time>00:01</time></td>",
  );
});

it("leaves links, code and everything else alone", () => {
  const same = [
    element("a", text("[00:09]")),
    element("pre", element("code", text("[00:09]"))),
    element("p", text("[9] and [a:bc] and 00:09")),
  ];
  expect(marked(...structuredClone(same))).toBe(same.map(html).join(""));
});
