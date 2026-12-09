// Which words in a reply name a file, and how a file is drawn: its glyph and
// what the panel can show of it. A name is recognised by a fixed list of
// extensions rather than by asking the harness, so a reply renders without a
// request and a method call such as os.path.join is never taken for a file.

import fileSrc from "phosphor-svelte/lib/FileIcon?raw";
import fileCodeSrc from "phosphor-svelte/lib/FileCodeIcon?raw";
import fileImageSrc from "phosphor-svelte/lib/FileImageIcon?raw";
import fileTextSrc from "phosphor-svelte/lib/FileTextIcon?raw";
import { escapeHtml } from "./highlight";

export type Glyph = "image" | "code" | "text" | "file";

/** What the panel draws: a drawing, a page run in its frame, an image,
    rendered markdown, or the source. */
export type Preview = "svg" | "page" | "image" | "markdown" | "source";

const IMAGE = new Set(["svg", "png", "jpg", "jpeg", "gif", "webp", "avif", "ico", "bmp"]);
const TEXT = new Set(["md", "markdown", "mdx", "txt", "rst", "log", "csv", "tsv", "adoc"]);
const CODE = new Set([
  "py", "go", "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "c", "h", "cc", "cpp", "hpp", "cs",
  "java", "kt", "kts", "swift", "rb", "php", "lua", "sh", "bash", "zsh", "fish", "ps1", "sql",
  "html", "htm", "css", "scss", "sass", "less", "svelte", "vue", "astro", "json", "jsonc", "jsonl",
  "yaml", "yml", "toml", "ini", "cfg", "conf", "xml", "env", "mod", "sum", "lock", "gradle", "mk",
  "tf", "hcl", "proto", "graphql", "gql", "r", "jl", "dart", "ex", "exs", "erl", "hs", "ml",
  "scala", "clj", "zig", "nim", "pl", "ipynb", "dockerfile", "nix", "wgsl", "glsl",
]);
const BARE = new Set([
  "Makefile", "Dockerfile", "LICENSE", "README", "Gemfile", "Rakefile", "Procfile", "Justfile",
]);

function extOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

/** What a piece of inline code or a link names: the file, and the line its
    :line or :line:col suffix asks for, 0 when it names none. The column is
    dropped, since the panel marks a line and nothing narrower. */
export interface FileRef {
  path: string;
  line: number;
}

export function fileTarget(raw: string): FileRef | null {
  let text = raw.trim();
  if (text.startsWith("file://")) {
    try {
      text = decodeURI(text.slice(7));
    } catch {
      return null;
    }
  }
  if (text.length === 0 || text.length > 300 || /\s/.test(text)) return null;
  if (text.includes("://") || text.startsWith("-") || text.startsWith("~")) return null;
  const suffix = /:(\d+)(:\d+)?$/.exec(text);
  text = suffix ? text.slice(0, suffix.index) : text;
  if (text.endsWith("/")) return null;
  const segments = text.replace(/^\.\//, "").split("/");
  if (segments.some((s) => !/^[\w.@+-]+$/.test(s) && s !== "")) return null;
  const name = segments.at(-1) ?? "";
  const known = BARE.has(name) || IMAGE.has(extOf(name)) || TEXT.has(extOf(name)) || CODE.has(extOf(name));
  if (!known) return null;
  const line = Number(suffix?.[1] ?? 0);
  return { path: text, line: Number.isSafeInteger(line) ? line : 0 };
}

export function glyphOf(path: string): Glyph {
  const name = path.split("/").pop() ?? path;
  const ext = extOf(name);
  if (IMAGE.has(ext)) return "image";
  if (TEXT.has(ext)) return "text";
  if (CODE.has(ext) || BARE.has(name)) return "code";
  return "file";
}

export function previewOf(path: string): Preview {
  const ext = extOf(path.split("/").pop() ?? path);
  if (ext === "svg") return "svg";
  if (ext === "html" || ext === "htm") return "page";
  if (ext === "md" || ext === "markdown" || ext === "mdx") return "markdown";
  if (IMAGE.has(ext)) return "image";
  return "source";
}

/** A phosphor glyph at its regular weight, lifted out of the generated
    component so a glyph drawn into markup matches the components exactly. */
export function regular(source: string, className = "md-file-icon"): string {
  const match = /weight === "regular"\}\s*([\s\S]*?)\s*\{:else/.exec(source);
  const paths = match?.[1] ?? "";
  return `<svg class="${className}" viewBox="0 0 256 256" fill="currentColor" aria-hidden="true">${paths}</svg>`;
}

const ICONS: Record<Glyph, string> = {
  image: regular(fileImageSrc),
  code: regular(fileCodeSrc),
  text: regular(fileTextSrc),
  file: regular(fileSrc),
};

/** A file link as markup, for a renderer that emits strings. label is shown
    as it was written, the ref is what a click opens. */
export function fileLinkHtml(ref: FileRef, label: string, code: boolean): string {
  // Named in code, the label is the path, and the file name is what reads.
  const name = escapeHtml(code ? (label.replace(/:\d+(:\d+)?$/, "").split("/").pop() ?? label) : label);
  const text = code ? `<code>${name}</code>` : `<span>${name}</span>`;
  const line = ref.line > 0 ? ` data-line="${ref.line}"` : "";
  const title = escapeHtml(ref.line > 0 ? `${ref.path}:${ref.line}` : ref.path);
  return (
    `<button type="button" class="md-file${code ? " is-code" : ""}" data-file="${escapeHtml(ref.path)}"${line} title="${title}">` +
    `${ICONS[glyphOf(ref.path)]}${text}</button>`
  );
}

/** A run of a typed message: plain text, or a file quoted with @. */
export type Part = { text: string } | { ref: FileRef; label: string };

/** Splits a message at the files quoted in it with @, as the composer writes
    them. An @ counts only at the start or after a space, so an address is left
    alone, and punctuation closing a sentence stays outside the name. */
export function mentions(text: string): Part[] {
  const parts: Part[] = [];
  const quoted = /(^|\s)@(\S+)/g;
  let last = 0;
  for (let m = quoted.exec(text); m; m = quoted.exec(text)) {
    const start = m.index + m[1].length;
    const trail = /[.,;:!?)\]}'"]+$/.exec(m[2])?.[0] ?? "";
    const name = m[2].slice(0, m[2].length - trail.length);
    const ref = fileTarget(name);
    if (!ref) continue;
    if (start > last) parts.push({ text: text.slice(last, start) });
    parts.push({ ref, label: name });
    last = start + 1 + name.length;
  }
  if (last < text.length) parts.push({ text: text.slice(last) });
  return parts;
}

/** A path as the project names it: relative to its root, which is how the
    harness answers for a file and so how two spellings of one are matched. */
/** The file a link names, given the paths the session wrote. A written path
    is taken as it is; otherwise the one written path that ends in it. With
    none or more than one, the link keeps the path it was given. */
export function writtenMatch(path: string, written: string[]): string {
  if (written.includes(path)) return path;
  const ends = written.filter((w) => w.endsWith("/" + path));
  return ends.length === 1 ? ends[0]! : path;
}

export function inProject(raw: string, root: string): string {
  let p = raw.trim();
  if (root && p.startsWith(root.replace(/\/$/, "") + "/")) p = p.slice(root.replace(/\/$/, "").length + 1);
  return p.replace(/^(\.\/)+/, "");
}
