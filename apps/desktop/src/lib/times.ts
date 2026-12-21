/** What a rehype plugin gets of a Markdown text: elements with text in them. */
export interface Node {
  type: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: Node[];
}

const TIME = /(\[\d{1,2}:\d{2}(?::\d{2})?\])/;
/** Text in these is as it is, or is a link already. */
const AS_IT_IS = new Set(["a", "code", "pre"]);

/**
 * Makes a `<time>` of every `[12:05]` in the notes, in whatever it is: a line,
 * a heading, bold text, a table. The page draws them as buttons.
 */
export function markTimes() {
  const mark = (node: Node) => {
    if (!node.children || AS_IT_IS.has(node.tagName ?? "")) return;
    node.children = node.children.flatMap((child) => {
      if (child.type !== "text") {
        mark(child);
        return [child];
      }
      return (child.value ?? "")
        .split(TIME)
        .filter((part) => part)
        .map((part) => {
          if (!TIME.test(part)) return { type: "text", value: part };
          const text = [{ type: "text", value: part.slice(1, -1) }];
          return { type: "element", tagName: "time", properties: {}, children: text };
        });
    });
  };
  return mark;
}
