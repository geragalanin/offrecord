/** What is in the dialog for custom notes: the words, and the template they are to become. */
export interface Draft {
  text: string;
  keep: boolean;
  name: string;
  /** The id of that template, when it was saved and writing failed after that. */
  saved: string;
}

/**
 * What was typed and not sent, by meeting and by the words it started with (none
 * for new notes). It stays when the dialog is closed by accident, or for a look
 * at the transcript. What was sent is with the meeting (`stages.unwritten`).
 */
const drafts = new Map<string, Draft>();

const keyOf = (meeting: string, base: string) => JSON.stringify([meeting, base]);

export const openDraft = (meeting: string, base: string): Draft =>
  drafts.get(keyOf(meeting, base)) ?? { text: base, keep: false, name: "", saved: "" };

export function keepDraft(meeting: string, base: string, draft: Draft) {
  const isChanged = draft.text !== base || draft.keep || !!draft.name;
  // An emptied field is no text to go on with.
  if (isChanged && draft.text.trim()) drafts.set(keyOf(meeting, base), draft);
  else dropDraft(meeting, base);
}

export function dropDraft(meeting: string, base: string) {
  drafts.delete(keyOf(meeting, base));
}
