// A quoted passage travels in the message as a tag ahead of what was typed, so
// the model can tell what came from its own reply from what the person wrote.
// The note under a quote is tagged as the person's, and anything outside the
// tags is the person's message. The bubble reads the same tags back and draws
// none of them.

export interface Quote {
  text: string;
  note: string;
}

const OPEN = '<quote source="assistant">';
const TAG = /<(\/?)(quote|user_note)\b/gi;
const ESCAPED = /&lt;(?=\/?(?:quote|user_note)\b)/gi;
const LEADING = /^\s*<quote source="assistant">([\s\S]*?)<\/quote>(?:\s*<user_note>([\s\S]*?)<\/user_note>)?/;

// A tag inside a passage or a note would close the real one early.
function escape(text: string): string {
  return text.replace(TAG, "&lt;$1$2");
}

function unescape(text: string): string {
  return text.replace(ESCAPED, "<");
}

/** The message as sent: each quote tagged, with its note under it, then the text. */
export function withQuotes(quotes: Quote[], text: string): string {
  const body = text.trim();
  if (quotes.length === 0) return body;
  const blocks = quotes.map((q) => {
    const note = q.note.trim();
    const quote = `${OPEN}${escape(q.text.trim())}</quote>`;
    return note ? `${quote}\n<user_note>${escape(note)}</user_note>` : quote;
  });
  return [...blocks, escape(body)].filter(Boolean).join("\n\n");
}

/** The quotes a message opens with, and what follows them. A message sent
    before the tags existed opened with blockquotes, which are read as well. */
export function splitQuotes(text: string): { quotes: Quote[]; body: string } {
  const quotes: Quote[] = [];
  let rest = text;
  for (let m = LEADING.exec(rest); m; m = LEADING.exec(rest)) {
    quotes.push({ text: unescape(m[1] ?? "").trim(), note: unescape(m[2] ?? "").trim() });
    rest = rest.slice(m[0].length);
  }
  if (quotes.length > 0) return { quotes, body: unescape(rest).trim() };
  const old = splitBlockquotes(text);
  return { quotes: old.quotes.map((q) => ({ text: q, note: "" })), body: old.body };
}

function splitBlockquotes(text: string): { quotes: string[]; body: string } {
  const lines = text.split("\n");
  const quotes: string[] = [];
  let current: string[] | null = null;
  let i = 0;
  for (; i < lines.length; i++) {
    const line = lines[i] ?? "";
    if (line.startsWith(">")) {
      current ??= [];
      current.push(line.replace(/^> ?/, ""));
      continue;
    }
    if (line.trim() === "" && (current || quotes.length > 0)) {
      if (current) quotes.push(current.join("\n").trim());
      current = null;
      continue;
    }
    break;
  }
  if (current) quotes.push(current.join("\n").trim());
  return { quotes: quotes.filter(Boolean), body: lines.slice(i).join("\n").trim() };
}
