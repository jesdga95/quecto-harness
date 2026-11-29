// Passages picked from a reply, waiting in the composer for the next message.
// The popover over the transcript adds them and the composer sends them. A
// passage may carry a note, the person's reply to that passage alone.

import type { Quote } from "../quote";

export const quoted = $state<{ items: Quote[]; added: number }>({ items: [], added: 0 });

export function addQuote(text: string, note = ""): void {
  const clean = text.trim();
  if (!clean) return;
  quoted.items = [...quoted.items, { text: clean, note: note.trim() }];
  quoted.added++;
}

export function removeQuote(index: number): void {
  quoted.items = quoted.items.filter((_, i) => i !== index);
}

export function takeQuotes(): Quote[] {
  const items = quoted.items;
  quoted.items = [];
  return items;
}
