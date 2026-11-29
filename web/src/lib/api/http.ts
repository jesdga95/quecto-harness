import type {
  Agent,
  AgentPatch,
  UnreadableSession,
  RecoveryItem,
  DeletionPreview,
  TrashFailure,
  Answer,
  Attached,
  AttachedKind,
  Breakdown,
  Config,
  Effort,
  Git,
  GitActionBody,
  GitActionResult,
  GitBranch,
  GitBranches,
  GitCommit,
  GitCommitFile,
  GitFile,
  GitHunk,
  GitOp,
  GitState,
  EventHandler,
  HarnessApi,
  HarnessEvent,
  Model,
  ModelStatus,
  PermMode,
  PermissionDecision,
  Probe,
  Process,
  Project,
  Sent,
  Protocol,
  SearchConfig,
  SearchPatch,
  SearchProbe,
  McpServer,
  McpServerRecord,
  McpProbe,
  ServerMode,
  Session,
  SessionFeed,
  SessionFeedHandler,
  State,
  Steer,
  Todo,
  Transcript,
  TranscriptItem,
  TurnCost,
  Toolset,
  ToolsetDebug,
  ProjectFile,
  ProjectDir,
  RequestCost,
  TurnStatus,
  Usage,
  WorkMode,
} from "./types";
import { toPlan } from "../plan";
import { applyEvent } from "../transcript";

const BASE = "/api";

// Every failed call arrives as this. Status 0 means the request never reached
// the harness at all; 401 means the session cookie is gone and nothing will
// work until the printed URL is opened again.
export class ApiError extends Error {
  status: number;

  /** body is the whole error reply, for routes that report more than a message. */
  constructor(message: string, status: number, readonly code?: string, readonly body?: Record<string, unknown>) {
    super(message);
    this.name = "ApiError";
    this.status = status;
  }
}

/** A project removal that stopped after it had deleted some of its sessions. */
export class ProjectRemovalError extends ApiError {
  constructor(from: ApiError, readonly deleted: number, readonly retained: TrashFailure[]) {
    super(from.message, from.status, from.code, from.body);
    this.name = "ProjectRemovalError";
  }
}

function retainedFolders(raw: unknown): TrashFailure[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((f) => {
    if (typeof f?.path !== "string" || !f.path || typeof f.reason !== "string") return [];
    const out: TrashFailure = { path: f.path, reason: f.reason };
    for (const key of ["kept", "waiting", "foreign", "file"] as const) if (f[key] === true) out[key] = true;
    for (const key of ["record", "trash"] as const) if (typeof f[key] === "string" && f[key]) out[key] = f[key];
    return [out];
  });
}

// Server payloads. Every field is optional because a response is a guess
// until it has been read, and a missing field must not become a zero value
// that the interface then presents as fact.

interface WireModel {
  id?: string;
  status?: string;
  modalities?: string[];
  ctx_hint?: number;
  ctx_source?: string;
}

interface WireConfig {
  agent?: string;
  permissions?: string;
  toolset?: string;
  compact_at?: number;
  max_tool_calls?: number;
  subagent_wait?: boolean;
  shell?: string;
  command_timeout_s?: number;
  background_after_s?: number;
  output_limit_bytes?: number;
  listen?: string;
}

interface WireAgent {
  id?: string;
  name?: string;
  enabled?: boolean;
  calls?: string[];
  url?: string;
  key?: string;
  protocol?: string;
  model?: string;
  effort?: string;
  preserve_reasoning?: boolean;
  temperature?: number | null;
  top_p?: number | null;
  top_k?: number | null;
  repeat_penalty?: number | null;
  max_tokens?: number | null;
  max_context?: number | null;
  seed?: number | null;
  concurrency?: number;
  description?: string;
  instructions?: string;
}

/** What every agent write answers with: the list as it now stands, which one
    answers, and the record that was written. */
interface WireAgents {
  agents?: WireAgent[];
  agent?: string;
  saved?: WireAgent;
}

interface WireProbe {
  mode?: string;
  models?: WireModel[];
  detect_error?: string;
  detect_kind?: string;
  models_error?: string;
  models_kind?: string;
}

interface WireSearchAccount {
  name?: string;
  url?: string;
  key?: string;
}

interface WireSearch {
  provider?: string;
  paused?: boolean;
  max_hits?: number;
  max_chars?: number;
  timeout_s?: number;
  providers?: WireSearchAccount[];
  known?: string[];
  ready?: boolean;
}

interface WireState {
  mode?: string;
  agents?: WireAgent[];
  config?: WireConfig;
  search?: WireSearch;
  projects?: string[];
  models?: WireModel[];
  detect_error?: string;
  detect_kind?: string;
  models_kind?: string;
  models_error?: string;
  removes_folders?: boolean;
}

interface WireSummary {
  id?: string;
  project?: string;
  model?: string;
  title?: string;
  updated?: string;
  parent?: string;
  scratch?: boolean;
  kept?: string;
}

interface WireToolCall {
  id?: string;
  index?: number;
  function?: { name?: string; arguments?: string };
}

interface WirePermission {
  id?: string;
  tool?: string;
  command?: string;
  path?: string;
  prefix?: string;
  args?: string;
  description?: string;
  occupied?: boolean;
  agent?: string;
  decision?: string;
  reason?: string;
  content?: string;
}

interface WireEntry {
  seq?: number;
  kind?: string;
  content?: string;
  reasoning?: string;
  tool_calls?: WireToolCall[];
  tool_call_id?: string;
  tool_name?: string;
  exit_code?: number | null;
  truncated?: boolean;
  permission?: WirePermission | null;
  attachments?: WireAttachment[] | null;
  edited?: boolean;
  from?: string;
  visible?: boolean;
  at?: string;
  meta?: Record<string, unknown> | null;
}

interface WireAttachment {
  path?: string;
  kind?: string;
  bytes?: number;
  file?: string;
  content?: string;
  refused?: string;
}

interface WireSteer {
  id?: string;
  text?: string;
  from?: string;
  attachments?: WireAttachment[];
}

// A message either became an entry or joined the queue, and the two answers
// carry different things.
type WireSent =
  | { queued: true; steers?: WireSteer[] }
  | { queued: false; seq: number; attachments?: WireAttachment[] };

interface WireSnapshot {
  id?: string;
  project?: string;
  scratch?: boolean;
  model?: string;
  title?: string;
  updated?: string;
  n_ctx?: number;
  fill?: number;
  entries?: WireEntry[];
  todos?: { text?: string; status?: string }[] | null;
  pending?: WirePermission[];
  question?: { id?: string; call_id?: string; index?: number } | null;
  state?: string;
  parent?: string;
  launcher_gone?: boolean;
  children?: { id?: string; title?: string; agent?: string; state?: string; fill?: number }[] | null;
  steers?: WireSteer[] | null;
  mode?: string;
  effort?: string;
  toolset?: string;
  draft?: unknown;
  last_seq?: number;
  reply?: {
    content?: string;
    reasoning?: string;
    tool_calls?: { index?: number; id?: string; name?: string; arguments?: string }[] | null;
    since?: string;
    answer_now?: boolean;
  } | null;
  compactable?: boolean;
  breakdown?: { system?: number; rules?: number; tools?: number; messages?: number } | null;
}

interface WireEvent {
  steers?: WireSteer[];
  type?: string;
  project?: string;
  seq?: number;
  state?: string;
  text?: string;
  available?: boolean;
  index?: number;
  id?: string;
  name?: string;
  arguments?: string;
  tool?: string;
  command?: string;
  path?: string;
  prefix?: string;
  description?: string;
  occupied?: boolean;
  args?: string;
  output?: string;
  exit_code?: number | null;
  timeout_s?: number | null;
  truncated?: boolean;
  pid?: number;
  status?: string;
  call?: string;
  tail?: string[] | null;
  lines?: string[] | null;
  bytes?: number;
  started_at?: number;
  ended_at?: number;
  spill?: string;
  decision?: string;
  reason?: string;
  ask?: string;
  from?: string;
  agent?: string;
  session?: string;
  call_id?: string;
  content?: string;
  attachments?: WireAttachment[];
  meta?: Record<string, unknown> | null;
  prompt_tokens?: number;
  completion_tokens?: number;
  cached_tokens?: number;
  n_ctx?: number;
  compactable?: boolean;
  before?: number;
  after?: number;
  entry?: number;
  steer?: boolean;
  summary?: string;
  title?: string;
  todos?: { text?: string; status?: string }[] | null;
  message?: string;
  breakdown?: { system?: number; rules?: number; tools?: number; messages?: number } | null;
  tokens?: number;
  ms?: number;
  tok_per_s?: number;
  requests?: number;
  mode?: string;
  kickoff?: boolean;
  plan?: unknown;
  fill?: number;
}

// transport

async function call<T>(path: string, method = "GET", body?: unknown): Promise<T> {
  const init: RequestInit = { method, credentials: "same-origin" };
  if (body !== undefined) {
    init.body = JSON.stringify(body);
    init.headers = { "content-type": "application/json" };
  }

  let res: Response;
  try {
    res = await fetch(BASE + path, init);
  } catch {
    throw new ApiError("The harness is not reachable", 0);
  }

  if (!res.ok) throw await failure(res);
  const text = await res.text();
  if (!text) return {} as T;
  try {
    return JSON.parse(text) as T;
  } catch {
    throw new ApiError("The harness sent a reply that is not JSON", res.status);
  }
}

async function failure(res: Response): Promise<ApiError> {
  if (res.status === 401) return new ApiError("Not authorized: run quecto-harness open", res.status);
  // A dev proxy in front of a harness that is not listening answers for it,
  // so a gateway status means the same thing as a refused connection.
  if (res.status >= 502 && res.status <= 504) return new ApiError("The harness is not reachable", res.status);
  try {
    const body = (await res.json()) as { error?: string; code?: string };
    if (typeof body.error === "string" && body.error) return new ApiError(body.error, res.status, body.code, body);
  } catch {
    // A body that is not JSON leaves only the status line to report.
  }
  return new ApiError(`${res.status} ${res.statusText || "Request failed"}`, res.status);
}

// mapping

const STATUSES: ModelStatus[] = [
  "unloaded",
  "loading",
  "loaded",
  "sleeping",
  "downloading",
];
const EFFORTS: Effort[] = ["auto", "off", "low", "medium", "high", "xhigh"];
const PROTOCOLS: Protocol[] = ["llamacpp", "basalt", "chat", "responses"];
const PERM_MODES: PermMode[] = ["ask", "allowlist", "full"];
const TOOLSETS: Toolset[] = ["full", "minimal"];

/** The harness reports where a context number came from. These are the ones
    the server stated; anything else was worked out from its launch arguments. */
const MEASURED_CTX = new Set(["props", "meta", "models"]);

// The server's turn states are finer than the six the interface draws, so
// several collapse onto one. Anything terminal reads as idle.
const TURN_STATES: Record<string, TurnStatus> = {
  idle: "idle",
  loading: "loading",
  preflight: "thinking",
  compacting: "compacting",
  streaming: "streaming",
  deciding: "waiting",
  executing: "running",
  final: "streaming",
  stopped: "idle",
  failed: "idle",
};

function baseName(path: string): string {
  const parts = path.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

function toProjects(paths: string[]): Project[] {
  return paths.map((p) => ({ path: p, name: baseName(p) }));
}

function toModel(m: WireModel): Model {
  const status = STATUSES.find((s) => s === m.status) ?? "unloaded";
  return {
    id: m.id ?? "",
    status,
    vision: (m.modalities ?? []).includes("image"),
    ctx: m.ctx_hint ?? 0,
    ctxIsHint: !MEASURED_CTX.has(m.ctx_source ?? ""),
  };
}

function toAgent(a: WireAgent): Agent {
  return {
    id: a.id ?? "",
    name: a.name || "Agent",
    enabled: a.enabled ?? true,
    calls: a.calls ?? [],
    url: a.url ?? "",
    key: a.key ?? "",
    protocol: toProtocol(a.protocol),
    model: a.model ?? "",
    effort: toEffort(a.effort),
    preserve_reasoning: a.preserve_reasoning ?? true,
    temperature: a.temperature ?? null,
    top_p: a.top_p ?? null,
    top_k: a.top_k ?? null,
    repeat_penalty: a.repeat_penalty ?? null,
    max_tokens: a.max_tokens ?? null,
    max_context: a.max_context ?? null,
    seed: a.seed ?? null,
    concurrency: a.concurrency ?? 1,
    description: a.description ?? "",
    instructions: a.instructions ?? "",
  };
}

function toProbe(p: WireProbe): Probe {
  return {
    mode: toMode(p.mode),
    models: (p.models ?? []).map(toModel),
    detectError: p.detect_error ?? "",
    detectKind: p.detect_kind ?? "",
    modelsError: p.models_error ?? "",
    modelsKind: p.models_kind ?? "",
  };
}

function toEffort(value: string | undefined): Effort {
  return EFFORTS.find((e) => e === value) ?? "medium";
}

// An unreadable protocol reads as llama.cpp, which is the one the harness
// was built for and the one whose probe fails loudly against anything else.
function toProtocol(value: string | undefined): Protocol {
  return PROTOCOLS.find((p) => p === value) ?? "llamacpp";
}

// An unreadable policy reads as ask.
function toPermMode(value: string | undefined): PermMode {
  return PERM_MODES.find((m) => m === value) ?? "ask";
}

// An unreadable toolset reads as full, the harness's own default.
function toToolset(value: string | undefined): Toolset {
  return TOOLSETS.find((s) => s === value) ?? "full";
}

function toStatus(value: string | undefined): TurnStatus {
  return TURN_STATES[value ?? ""] ?? "idle";
}

function toSession(s: WireSummary): Session {
  return {
    id: s.id ?? "",
    project: s.project ?? "",
    model: s.model ?? "",
    title: s.title || "New session",
    updated: s.updated ?? new Date().toISOString(),
    parent: s.parent ?? "",
    children: [],
    scratch: s.scratch === true,
    kept: s.kept ?? "",
  };
}

function parseArgs(raw: string | undefined): Record<string, unknown> | null {
  if (!raw) return null;
  try {
    const value: unknown = JSON.parse(raw);
    return value && typeof value === "object" ? (value as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

/** A status outside the three the schema names reads as a step not started. */
function toTodos(wire: { content?: string; status?: string }[] | null | undefined): Todo[] {
  return (wire ?? [])
    .filter((t) => (t.content ?? "") !== "")
    .map((t) => ({
      content: t.content ?? "",
      status: t.status === "in_progress" || t.status === "completed" ? t.status : "pending",
    }));
}

/** The split is dropped unless all four parts are present, since a partial
 *  one would read as a measurement it is not. */
function toBreakdown(
  wire: { system?: number; rules?: number; tools?: number; messages?: number } | null | undefined,
): Breakdown | undefined {
  if (!wire) return undefined;
  const { system, rules, tools, messages } = wire;
  if (
    typeof system !== "number" ||
    typeof rules !== "number" ||
    typeof tools !== "number" ||
    typeof messages !== "number"
  ) {
    return undefined;
  }
  return { system, rules, tools, messages };
}

function count(value: unknown): number {
  return typeof value === "number" ? value : 0;
}

// Both mean the call was never put to the user, so neither draws a row.
const SILENT_DECISIONS = new Set(["auto", "full"]);

/** What an answered card says, matching the labels the live flow writes. */
function outcomeOf(p: WirePermission): string {
  if (p.decision === "once") return "Allowed once";
  if (p.decision === "always") return `Always allowed: ${p.prefix ?? ""}`;
  if (p.decision === "stopped") return "Stopped";
  return p.reason ? `Denied: ${p.reason}` : "Denied";
}

// The subagent a subagent call started, kept on the entry so a page loaded
// later still links the row to the transcript it began. Its state arrives on
// the stream, and idle is what a reload starts from.
function toChildRef(
  meta: Record<string, unknown> | null | undefined,
): { session: string; agent: string; status: TurnStatus } | undefined {
  const session = meta?.session;
  if (typeof session !== "string" || session === "") return undefined;
  const agent = meta?.agent;
  return { session, agent: typeof agent === "string" ? agent : "", status: "idle" };
}

function toPermission(p: WirePermission, outcome: string | null, fallback = ""): TranscriptItem {
  return {
    kind: "permission",
    id: p.id || fallback,
    tool: p.tool ?? "",
    command: p.command || p.path || p.args || "",
    path: p.path ?? "",
    prefix: p.prefix ?? "",
    description: p.description ?? "",
    occupied: p.occupied ?? false,
    outcome,
    agent: p.agent ?? "",
  };
}

/** The line a move leaves in the transcript: where to, and what the copy out
    of the folder the harness made did. */
function movedText(meta: Record<string, unknown>): string {
  const to = typeof meta.to === "string" ? meta.to : "";
  const from = typeof meta.from === "string" ? meta.from : "";
  if (typeof meta.error === "string") return `Not moved to ${to}: ${meta.error}`;
  const parts = [`Moved to ${to}`];
  const n = (key: string) => (typeof meta[key] === "number" ? (meta[key] as number) : 0);
  const interrupted = () => {
    if (n("interrupted")) parts.push(`kept ${n("interrupted")} left by an interrupted copy`);
  };
  if (meta.gone === true) {
    parts.push("nothing copied: the folder it came from was gone");
    interrupted();
  } else if (typeof meta.reason === "string" && meta.reason !== "") {
    parts.push(`nothing copied: ${meta.reason}`);
    interrupted();
    if (from) parts.push(`the files stay in ${from}`);
  } else if ("copied" in meta) {
    parts.push(`copied ${n("copied")} ${n("copied") === 1 ? "file" : "files"}`);
    if (n("there")) parts.push(`kept ${n("there")} the folder already had`);
    if (n("failed")) parts.push(`${n("failed")} could not be copied`);
    interrupted();
    if (n("attrs")) parts.push(`${n("attrs")} copied without their extended attributes or access permissions`);
    if (n("held")) parts.push(`left ${n("held")} links or repository folders`);
    if (n("dependencies")) parts.push(`left ${n("dependencies")} dependency folders`);
    if (meta.stopped === true) parts.push("stopped at the size limit");
    const partial = n("there") || n("failed") || n("interrupted") || n("attrs") || n("held") || n("dependencies") || meta.stopped === true;
    if (partial && from) parts.push(`the rest stays in ${from}`);
  }
  return parts.join(", ");
}

/** Four characters to a token, the same estimate the thinking block shows. */
function thoughtTokens(text: string): number {
  return Math.max(1, Math.ceil(text.length / 4));
}

/** The turn cost, from a done event or from the meta of the entry that ended
    the turn. Absent where the turn was stopped or failed before it counted. */
function toCost(src: object | null | undefined): TurnCost | undefined {
  const f = (src ?? {}) as Record<string, unknown>;
  const num = (key: string) => (typeof f[key] === "number" ? (f[key] as number) : undefined);
  const str = (key: string) => (typeof f[key] === "string" && f[key] !== "" ? (f[key] as string) : undefined);
  const tokens = num("tokens");
  const ms = num("ms");
  if (tokens === undefined || ms === undefined) return undefined;
  return {
    tokens,
    ms,
    tokPerS: num("tok_per_s") ?? 0,
    requests: num("requests") ?? 0,
    input: num("input_tokens"),
    window: num("window_tokens"),
    cached: num("cached_tokens"),
    unrecorded: num("unrecorded"),
    stopped: num("stopped"),
    llmMs: num("llm_ms"),
    genMs: num("gen_ms"),
    firstMs: num("first_ms"),
    toolMs: num("tool_ms"),
    agent: str("agent"),
    model: str("model"),
    perRequest: toRequests(f.per_request),
  };
}

/** The requests of a turn. A row without its counts is dropped rather than
    drawn as zero, unless it is a summary, which keeps its place. */
function toRequests(raw: unknown): RequestCost[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const out: RequestCost[] = [];
  for (const row of raw) {
    if (row === null || typeof row !== "object") continue;
    const r = row as Record<string, unknown>;
    const n = (key: string) => (typeof r[key] === "number" ? (r[key] as number) : undefined);
    const tokens = n("tokens");
    const before = n("before");
    const after = n("after");
    const compacted = before !== undefined && after !== undefined ? { before, after, seq: n("seq") } : undefined;
    if (tokens === undefined && !compacted) continue;
    out.push({ window: n("window_tokens"), tokens, firstMs: n("first_ms") ?? 0, genMs: n("gen_ms") ?? 0, compacted });
  }
  return out;
}

/** A stored time, or nothing where the entry has none a date can read. */
function toTime(at: string | undefined): number | undefined {
  if (!at) return undefined;
  const t = Date.parse(at);
  return Number.isNaN(t) || t <= 0 ? undefined : t;
}

// One stored entry can hold a thought, a reply and several calls at once, so
// it expands into as many rows as it carries. A tool entry fills the card its
// call opened rather than adding one.
function addEntry(items: TranscriptItem[], e: WireEntry): void {
  const seq = e.seq ?? items.length;

  if (e.kind === "user") {
    const files: Attached[] = (e.attachments ?? []).map((a) => ({
      path: a.path ?? "",
      kind: attachedKind(a.kind),
      bytes: a.bytes ?? 0,
      file: a.file,
      content: a.content,
      refused: a.refused,
    }));
    if (e.content || files.length > 0) {
      items.push({
        kind: "user",
        id: `u${seq}`,
        seq,
        text: e.content ?? "",
        files,
        edited: e.edited === true,
        from: e.from ?? "",
        at: toTime(e.at),
        steer: e.meta?.steer === true,
      });
    }
    return;
  }

  if (e.kind === "assistant") {
    if (e.reasoning) {
      items.push({
        kind: "reasoning",
        id: `r${seq}`,
        text: e.reasoning,
        tokens: thoughtTokens(e.reasoning),
        open: false,
      });
    }
    // The entry that ends a turn carries its cost, and keeps its row when the
    // model ended it with no text.
    const cost = toCost(e.meta);
    if (e.content || (cost && (e.tool_calls ?? []).length === 0)) {
      items.push({
        kind: "assistant",
        id: `a${seq}`,
        text: e.content ?? "",
        streaming: false,
        cost,
        at: toTime(e.at),
      });
    }
    (e.tool_calls ?? []).forEach((c, i) => {
      items.push({
        kind: "tool",
        id: c.id || `call_${c.index ?? i}`,
        name: c.function?.name ?? "tool",
        args: parseArgs(c.function?.arguments) ?? {},
        output: "",
        exitCode: null,
        truncated: false,
        running: true,
      });
    });
    return;
  }

  if (e.kind === "tool") {
    const permission = e.permission;
    if (permission && permission.decision && !SILENT_DECISIONS.has(permission.decision)) {
      items.push(toPermission(permission, outcomeOf(permission), `perm${seq}`));
    }
    const card = items.find((i) => i.kind === "tool" && i.id === e.tool_call_id);
    if (card && card.kind === "tool") {
      card.output = e.content ?? "";
      card.exitCode = e.exit_code ?? null;
      card.truncated = e.truncated ?? false;
      card.running = false;
      card.child = toChildRef(e.meta);
      card.meta = e.meta ?? null;
      return;
    }
    items.push({
      kind: "tool",
      id: e.tool_call_id || `t${seq}`,
      name: e.tool_name ?? "tool",
      args: {},
      output: e.content ?? "",
      exitCode: e.exit_code ?? null,
      truncated: e.truncated ?? false,
      running: false,
      child: toChildRef(e.meta),
      meta: e.meta ?? null,
    });
    return;
  }

  if (e.kind === "compaction") {
    const meta = e.meta ?? {};
    items.push({
      kind: "compaction",
      id: `c${seq}`,
      before: count(meta.before),
      after: count(meta.after),
      summary: e.content ?? "",
      seq: e.seq,
    });
    return;
  }

  if (e.kind === "status") {
    items.push({ kind: "status", id: `s${seq}`, text: e.content ?? "" });
  }

  if (e.kind === "moved") {
    items.push({ kind: "status", id: `v${seq}`, text: movedText(e.meta ?? {}) });
  }
}

/** Keyed lists throw on a repeated key, and ids arrive from the model and the
    session file, so uniqueness is enforced here rather than assumed. */
function uniqueIds(items: TranscriptItem[]): void {
  const seen = new Set<string>();
  for (let i = 0; i < items.length; i++) {
    const item = items[i]!;
    let id = item.id || `i${i}`;
    if (seen.has(id)) {
      let n = 2;
      while (seen.has(`${id}#${n}`)) n++;
      id = `${id}#${n}`;
    }
    seen.add(id);
    item.id = id;
  }
}

/** The first user line, which is what the sidebar shows when the file has no title. */
function titleOf(entries: WireEntry[]): string {
  const first = entries.find((e) => e.kind === "user" && e.content);
  const text = (first?.content ?? "").trim().replace(/\s+/g, " ");
  if (!text) return "New session";
  return text.length > 60 ? text.slice(0, 60) : text;
}

// state carried between calls

let projectPaths: string[] = [];
const summaries = new Map<string, Session>();
const seqs = new Map<string, number>();
// The tool calls a snapshot's reply left open, by session, for the stream
// opened after it.
const replies = new Map<string, Map<number, OpenCall>>();

function takeCalls(session: string): Map<number, OpenCall> {
  const calls = replies.get(session) ?? new Map<number, OpenCall>();
  replies.delete(session);
  return calls;
}

function toConfig(c: WireConfig): Config {
  return {
    listen: c.listen ?? "",
    agent: c.agent ?? "",
    permissions: toPermMode(c.permissions),
    toolset: toToolset(c.toolset),
    compact_at: c.compact_at ?? 0.8,
    max_tool_calls: c.max_tool_calls ?? 50,
    subagent_wait: c.subagent_wait ?? false,
    shell: c.shell ?? "/bin/sh",
    command_timeout_s: c.command_timeout_s ?? 120,
    background_after_s: c.background_after_s ?? 30,
    output_limit_bytes: c.output_limit_bytes ?? 16384,
    projects: projectPaths.slice(),
  };
}

function toSearch(s: WireSearch): SearchConfig {
  return {
    provider: s.provider ?? "",
    paused: s.paused === true,
    max_hits: s.max_hits ?? 10,
    max_chars: s.max_chars ?? 4000,
    timeout_s: s.timeout_s ?? 20,
    providers: (s.providers ?? []).map((a) => ({
      name: a.name ?? "",
      url: a.url ?? "",
      key: a.key ?? "",
    })),
    known: s.known ?? [],
    ready: s.ready ?? false,
  };
}

interface WireToolParam {
  name?: string;
  type?: string;
  description?: string;
  required?: boolean;
  minimum?: number;
}

interface WireTool {
  name?: string;
  description?: string;
  params?: WireToolParam[];
}

interface WireToolsetDebug {
  tools?: WireTool[];
  sent?: Record<string, string[]>;
  prompts?: Record<string, string>;
}

function toToolsetDebug(w: WireToolsetDebug): ToolsetDebug {
  return {
    tools: (w.tools ?? []).map((t) => ({
      name: t.name ?? "",
      description: t.description ?? "",
      params: (t.params ?? []).map((p) => ({
        name: p.name ?? "",
        type: p.type ?? "",
        description: p.description ?? "",
        required: p.required ?? false,
        minimum: p.minimum,
      })),
    })),
    sent: { full: w.sent?.full ?? [], minimal: w.sent?.minimal ?? [] },
    prompts: { full: w.prompts?.full ?? "", minimal: w.prompts?.minimal ?? "" },
  };
}

interface WireGitFile {
  path?: string;
  state?: GitState;
  binary?: boolean;
  link?: boolean;
  added?: number;
  removed?: number;
  omitted?: number;
  hunks?: Partial<GitHunk>[] | null;
}

// Every field is optional on the wire, so a row missing its hunks still draws
// as a row rather than throwing the panel away.
function toGitFile(f: WireGitFile): GitFile {
  return {
    path: f.path ?? "",
    state: f.state ?? "changed",
    binary: f.binary ?? false,
    link: f.link ?? false,
    added: f.added ?? 0,
    removed: f.removed ?? 0,
    omitted: f.omitted ?? 0,
    hunks: (f.hunks ?? []).map((h) => ({
      old_start: h.old_start ?? 0,
      old_lines: h.old_lines ?? 0,
      new_start: h.new_start ?? 0,
      new_lines: h.new_lines ?? 0,
      section: typeof h.section === "string" && h.section !== "" ? h.section : undefined,
      lines: h.lines ?? [],
    })),
  };
}

interface WireGit {
  available?: boolean;
  repo?: boolean;
  status?: {
    branch?: string;
    detached?: boolean;
    head?: string;
    upstream?: string;
    ahead?: number;
    behind?: number;
    remotes?: boolean;
    staged?: WireGitFile[] | null;
    unstaged?: WireGitFile[] | null;
    hidden?: number;
  } | null;
}

function toGit(w: WireGit): Git {
  const st = w.status;
  return {
    available: w.available ?? true,
    repo: w.repo ?? false,
    status: st
      ? {
          branch: st.branch ?? "",
          detached: st.detached ?? false,
          head: st.head ?? "",
          upstream: st.upstream ?? "",
          ahead: st.ahead ?? 0,
          behind: st.behind ?? 0,
          remotes: st.remotes ?? false,
          staged: (st.staged ?? []).map(toGitFile),
          unstaged: (st.unstaged ?? []).map(toGitFile),
          hidden: st.hidden ?? 0,
        }
      : null,
  };
}

/** One background command, as the process list and the stream both send it. */
function toProcess(wire: WireEvent): Process {
  const status = wire.status;
  return {
    id: wire.id ?? "",
    call: wire.call ?? "",
    command: wire.command ?? "",
    pid: wire.pid ?? 0,
    status: status === "done" || status === "stopped" ? status : "running",
    startedAt: wire.started_at ?? 0,
    endedAt: wire.ended_at,
    exitCode: wire.exit_code ?? null,
    bytes: wire.bytes ?? 0,
    tail: wire.tail ?? [],
    tailCut: wire.truncated ?? false,
    spill: wire.spill ?? "",
  };
}

function toAttached(wire: WireAttachment[] | undefined): Attached[] {
  return (wire ?? []).map((a) => ({
    path: a.path ?? "",
    kind: attachedKind(a.kind),
    bytes: a.bytes ?? 0,
    file: a.file,
    content: typeof a.content === "string" ? a.content : undefined,
    refused: a.refused,
  }));
}

function attachedKind(kind: string | undefined): AttachedKind {
  return kind === "image" || kind === "document" || kind === "video" ? kind : "text";
}

function toSteers(wire: WireSteer[] | null | undefined): Steer[] {
  return (wire ?? []).map((w) => ({
    id: w.id ?? "",
    text: w.text ?? "",
    from: w.from ?? "",
    files: toAttached(w.attachments),
  }));
}

function toWorkMode(value: unknown): WorkMode {
  return value === "plan" ? value : "execute";
}

/** A divider where the mode changes, before the message sent in the new one.
    A session that never left execute draws none. The message an approved
    plan starts is drawn as its divider rather than as a bubble. */
function modeDivider(items: TranscriptItem[], e: WireEntry, last: WorkMode | null): WorkMode | null {
  if (e.kind !== "user") return last;
  const mode = toWorkMode(e.meta?.mode);
  const seq = e.seq ?? items.length;
  if (e.meta?.kickoff === true) {
    const title = /"(.*)"/.exec(e.content ?? "")?.[1] ?? "";
    items.push({ kind: "mode", id: `m${seq}`, mode, kickoff: true, title });
    return mode;
  }
  if (mode !== (last ?? "execute")) {
    items.push({ kind: "mode", id: `m${seq}`, mode, kickoff: false, title: "" });
  }
  return mode;
}

function toTranscript(snap: WireSnapshot): Transcript {
  const entries = (snap.entries ?? []).filter((e) => e.visible !== false);
  const items: TranscriptItem[] = [];
  let lastMode: WorkMode | null = null;
  for (const entry of entries) {
    lastMode = modeDivider(items, entry, lastMode);
    if (entry.kind === "user" && entry.meta?.kickoff === true) continue;
    addEntry(items, entry);
  }

  // The reply a request is still streaming is in no entry yet, so it is drawn
  // the way its stream would have drawn it. The calls it opened are handed to
  // the stream that carries on from last_seq, which fills them in.
  const opened = new Map<number, OpenCall>();
  const reply = snap.reply;
  let replying = false;
  if (reply) {
    const frames: WireEvent[] = [];
    if (reply.reasoning) frames.push({ type: "reasoning", text: reply.reasoning });
    if (reply.content) frames.push({ type: "delta", text: reply.content });
    for (const c of reply.tool_calls ?? []) {
      frames.push({ type: "tool_call", index: c.index, id: c.id, name: c.name, arguments: c.arguments });
    }
    for (const frame of frames) {
      for (const event of mapEvent(frame, opened)) applyEvent(items, event);
    }
    replying = frames.length > 0;
  }
  const sent = reply?.since ? Date.parse(reply.since) : NaN;

  // An unanswered request has no entry of its own yet, so the card that blocks
  // the composer has to be restored from the pending list.
  for (const p of snap.pending ?? []) {
    if (!items.some((i) => i.kind === "permission" && i.id === p.id)) {
      items.push(toPermission(p, null));
    }
  }

  // The question is already on the row its call drew, since the call is still
  // running. What the page is missing is the id its answer is posted to.
  const asked = snap.question;
  if (asked?.id) {
    const row = [...items]
      .reverse()
      .find(
        (i) =>
          i.kind === "tool" && (i.name === "ask_user_question" || i.name === "exit_plan_mode") && i.running,
      );
    if (row?.kind === "tool") {
      row.askId = asked.id;
      if (asked.index !== undefined) row.askIndex = asked.index;
    }
  }

  uniqueIds(items);

  const id = snap.id ?? "";
  const known = summaries.get(id);
  const session: Session = {
    id,
    project: snap.project ?? known?.project ?? "",
    model: snap.model ?? known?.model ?? "",
    title: snap.title || known?.title || titleOf(entries),
    updated: snap.updated ?? known?.updated ?? new Date().toISOString(),
    parent: snap.parent ?? known?.parent ?? "",
    launcherGone: snap.launcher_gone === true,
    scratch: snap.scratch ?? known?.scratch ?? false,
    children: (snap.children ?? []).map((c) => ({
      id: c.id ?? "",
      title: c.title ?? "",
      agent: c.agent ?? "",
      status: toStatus(c.state),
      fill: typeof c.fill === "number" && c.fill > 0 ? c.fill : undefined,
    })),
  };
  summaries.set(id, session);

  // The rate the chip shows is the last turn's, which is on the entry that
  // ended it rather than in the snapshot's own usage.
  const last = [...items].reverse().find((i) => i.kind === "assistant" && i.cost);
  const rate = last?.kind === "assistant" ? last.cost?.tokPerS : undefined;

  // The meter reads the fill the backend measured, which counts what has been
  // written since the last report as well. A session no server has reported on
  // yet has an estimate, or nothing at all.
  const usage: Usage = {
    prompt_tokens: snap.fill ?? 0,
    completion_tokens: last?.kind === "assistant" ? last.cost?.tokens ?? 0 : 0,
    fill: snap.fill,
    n_ctx: snap.n_ctx ?? 0,
    tok_per_s: rate && rate > 0 ? Math.round(rate) : undefined,
    breakdown: toBreakdown(snap.breakdown),
    compactable: snap.compactable ?? false,
  };

  const highest = entries.reduce((max, e) => Math.max(max, e.seq ?? 0), 0);
  seqs.set(id, snap.last_seq ?? highest);
  replies.set(id, opened);

  return {
    session,
    items,
    usage,
    todos: toTodos(snap.todos),
    steers: toSteers(snap.steers),
    status: toStatus(snap.state),
    replying,
    answerNow: reply?.answer_now === true && !reply.content,
    waitingSince: Number.isFinite(sent) && sent > 0 ? sent : undefined,
    mode: toWorkMode(snap.mode),
    effort: EFFORTS.find((e) => e === snap.effort) ?? "",
    toolset: toToolset(snap.toolset),
    draft: toPlan(snap.draft),
  };
}

// stream

interface OpenCall {
  id: string;
  name: string;
  args: string;
}

// Every frame the harness sends is named, and a name with no listener is
// dropped rather than reaching onmessage, so a type missing here is a feature
// that silently does nothing. error is registered separately, since a
// transport failure arrives on the same listener.
const EVENT_NAMES = [
  "status",
  "mode",
  "plan_draft",
  "delta",
  "reasoning",
  "answer_now",
  "tool_call",
  "tool_start",
  "tool_output",
  "permission",
  "permission_done",
  "question",
  "usage",
  "status_entry",
  "title",
  "moved",
  "todos",
  "compacted",
  "queued",
  "message",
  "child",
  "changed",
  "proc_start",
  "proc_output",
  "proc_end",
  "done",
  "resync",
];

/** One string field of a JSON object that may be cut off, decoded as far as
    it goes. done says its closing quote has arrived. */
function stringField(raw: string, key: string): { text: string; done: boolean } | null {
  const match = new RegExp(`(?<!\\\\)"${key}"\\s*:\\s*"`).exec(raw);
  return match ? decodeString(raw, match.index + match[0].length) : null;
}

/** A JSON string that may be cut off, decoded from just past its opening
    quote. done says its closing quote has arrived. */
function decodeString(raw: string, start: number): { text: string; done: boolean } {
  const escapes: Record<string, string> = { n: "\n", t: "\t", r: "\r", b: "\b", f: "\f" };
  let out = "";
  let i = start;
  while (i < raw.length) {
    const c = raw[i]!;
    if (c === '"') return { text: out, done: true };
    if (c !== "\\") {
      out += c;
      i += 1;
      continue;
    }
    const next = raw[i + 1];
    if (next === undefined) break;
    if (next === "u") {
      const hex = raw.slice(i + 2, i + 6);
      if (hex.length < 4) break;
      out += String.fromCharCode(parseInt(hex, 16));
      i += 6;
      continue;
    }
    out += escapes[next] ?? next;
    i += 2;
  }
  return { text: out, done: false };
}

/** The text so far of a write call still arriving, and its path once the
    path is whole, or null before either has started. */
function partialWrite(raw: string): Record<string, unknown> | null {
  const path = stringField(raw, "path");
  const content = stringField(raw, "content");
  if (!path?.done && !content) return null;
  const args: Record<string, unknown> = { content: content?.text ?? "" };
  if (path?.done) args.path = path.text;
  return args;
}

/** The replacements so far of an edit call still arriving, in order, each
    old_string opening the next one. Null before any has started. */
function partialEdit(raw: string): Record<string, unknown> | null {
  const edits: Record<string, string>[] = [];
  for (const match of raw.matchAll(/(?<!\\)"(old_string|new_string)"\s*:\s*"/g)) {
    const key = match[1]!;
    if (key === "old_string" || edits.length === 0) edits.push({});
    edits[edits.length - 1]![key] = decodeString(raw, match.index + match[0].length).text;
  }
  if (edits.length === 0) return null;
  const args: Record<string, unknown> = { edits };
  const path = stringField(raw, "path");
  if (path?.done) args.path = path.text;
  return args;
}

/** The arguments so far of a call still arriving, for the tools whose row
    draws them as they come, or null. */
function partialArgs(name: string, raw: string): Record<string, unknown> | null {
  switch (name) {
    case "write":
      return partialWrite(raw);
    case "edit":
      return partialEdit(raw);
    case "bash": {
      const command = stringField(raw, "command");
      return command ? { command: command.text } : null;
    }
  }
  return null;
}

// Argument fragments arrive one chunk at a time and join on index rather than
// id, since the id is empty until the call is nearly complete. The card is
// opened on the first fragment and its arguments filled once they parse.
function mapEvent(ev: WireEvent, calls: Map<number, OpenCall>): HarnessEvent[] {
  switch (ev.type) {
    case "status":
      return [{ type: "status", status: toStatus(ev.state) }];

    case "mode":
      return [
        {
          type: "mode",
          mode: toWorkMode(ev.mode),
          kickoff: ev.kickoff === true,
          seq: ev.seq ?? 0,
          title: ev.title ?? "",
        },
      ];

    case "plan_draft": {
      const plan = toPlan(ev.plan);
      return plan ? [{ type: "plan_draft", plan }] : [];
    }

    case "delta":
      return [{ type: "delta", text: ev.text ?? "" }];

    case "reasoning":
      return [{ type: "reasoning", text: ev.text ?? "" }];

    case "answer_now":
      return [{ type: "answer_now", available: ev.available === true }];

    case "tool_call": {
      const index = ev.index ?? 0;
      const out: HarnessEvent[] = [];
      let open = calls.get(index);
      if (!open) {
        open = { id: ev.id || `call_${index}`, name: ev.name ?? "tool", args: "" };
        calls.set(index, open);
        out.push({ type: "tool_call", id: open.id, name: open.name, args: {} });
      }
      if (ev.name) open.name = ev.name;
      open.args += ev.arguments ?? "";
      const args = parseArgs(open.args);
      if (args) {
        out.push({ type: "tool_args", id: open.id, name: open.name, args });
      } else {
        // A file being written or edited, or a command being typed, is drawn
        // as it arrives, so the text so far is read out of the unfinished
        // arguments.
        const partial = partialArgs(open.name, open.args);
        if (partial) out.push({ type: "tool_args", id: open.id, name: open.name, args: partial, partial: true });
      }
      return out;
    }

    case "tool_start": {
      const index = ev.index ?? 0;
      const open = calls.get(index);
      return [
        {
          type: "tool_start",
          id: open?.id ?? ev.id ?? `call_${index}`,
          name: ev.name ?? open?.name ?? "tool",
          timeout_s: ev.timeout_s ?? null,
        },
      ];
    }

    case "tool_output": {
      const index = ev.index ?? 0;
      const open = calls.get(index);
      calls.delete(index);
      return [
        {
          type: "tool_output",
          id: open?.id ?? ev.id ?? `call_${index}`,
          output: ev.output ?? "",
          exit_code: ev.exit_code ?? null,
          truncated: ev.truncated ?? false,
          meta: ev.meta ?? null,
        },
      ];
    }

    case "permission":
      return [
        {
          type: "permission",
          id: ev.id ?? "",
          tool: ev.tool ?? "",
          command: ev.command || ev.path || ev.args || "",
          path: ev.path ?? "",
          prefix: ev.prefix ?? "",
          description: ev.description ?? "",
          occupied: ev.occupied ?? false,
          agent: ev.agent ?? "",
        },
      ];

    case "changed":
      return [{ type: "changed" }];

    case "child":
      return [
        {
          type: "child",
          session: ev.session ?? "",
          status: toStatus(ev.state),
          callId: ev.call_id,
          agent: ev.agent,
          title: ev.title,
          fill: typeof ev.fill === "number" && ev.fill > 0 ? ev.fill : undefined,
        },
      ];

    case "proc_start":
      return [{ type: "proc_start", proc: toProcess(ev) }];

    case "proc_output":
      return [
        {
          type: "proc_output",
          id: ev.id ?? "",
          lines: ev.lines ?? [],
          bytes: ev.bytes ?? 0,
          truncated: ev.truncated ?? false,
        },
      ];

    case "proc_end":
      return [
        {
          type: "proc_end",
          id: ev.id ?? "",
          status: ev.status === "stopped" ? "stopped" : "done",
          exitCode: ev.exit_code ?? null,
          bytes: ev.bytes ?? 0,
          endedAt: ev.ended_at ?? 0,
        },
      ];

    case "permission_done":
      return [
        {
          type: "permission_done",
          id: ev.id ?? "",
          outcome: outcomeOf({ decision: ev.decision, prefix: ev.prefix, reason: ev.reason }),
        },
      ];

    case "question":
      return [{ type: "question", id: ev.id ?? "", ask: ev.ask ?? "", index: ev.index ?? 0 }];

    case "usage": {
      const prompt = ev.prompt_tokens ?? 0;
      const cached = ev.cached_tokens ?? 0;
      return [
        {
          type: "usage",
          prompt_tokens: prompt,
          completion_tokens: ev.completion_tokens ?? 0,
          fill: typeof ev.fill === "number" ? ev.fill : undefined,
          n_ctx: ev.n_ctx ?? 0,
          cached_pct: prompt > 0 ? Math.round((cached / prompt) * 100) : undefined,
          breakdown: toBreakdown(ev.breakdown),
          compactable: ev.compactable ?? false,
        },
      ];
    }

    case "status_entry":
      return [{ type: "status_entry", text: ev.content ?? "" }];

    case "title":
      return ev.title ? [{ type: "title", title: ev.title }] : [];

    case "moved":
      return typeof ev.project === "string" ? [{ type: "moved", project: ev.project }] : [];

    case "todos":
      return [{ type: "todos", todos: toTodos(ev.todos) }];

    case "compacted":
      return [
        {
          type: "compacted",
          before: ev.before ?? 0,
          after: ev.after ?? 0,
          summary: ev.summary ?? "",
          seq: ev.entry,
        },
      ];

    case "queued":
      return [
        {
          type: "queued",
          steers: toSteers(ev.steers),
        },
      ];

    case "message":
      return [
        {
          type: "message",
          seq: ev.entry ?? 0,
          text: ev.text ?? "",
          from: ev.from ?? "",
          files: toAttached(ev.attachments),
          steer: ev.steer === true,
        },
      ];

    case "error":
      return [{ type: "error", message: ev.message ?? "The turn failed" }];

    case "done":
      return [{ type: "done", cost: toCost(ev) }];

    default:
      return [];
  }
}

// The harness client. Sessions and sequence numbers are remembered between
// calls so a stream can reopen where it stopped without asking the caller.
/** The server names what it found; anything else it might say is unknown. */
function toMode(mode: string | undefined): ServerMode {
  switch (mode) {
    case "router":
    case "single":
    case "openai":
      return mode;
    default:
      return "unknown";
  }
}

/** A list of sessions, each kept as the summary a later snapshot falls back on. */
async function listed(path: string): Promise<Session[]> {
  const wire = await call<{ sessions?: WireSummary[] }>(path);
  const list = (wire.sessions ?? []).map(toSession);
  for (const s of list) summaries.set(s.id, s);
  return list;
}

/** A new session, kept as the summary a later snapshot falls back on. */
async function created(body: Record<string, unknown>): Promise<Session> {
  const session = toSession(await call<WireSummary>("/sessions", "POST", body));
  summaries.set(session.id, session);
  return session;
}

class HttpApi implements HarnessApi {
  async trashFailures(): Promise<TrashFailure[]> {
    const result = await call<{ trash_failures?: unknown }>("/storage");
    return retainedFolders(result.trash_failures);
  }

  async getState(): Promise<State> {
    const wire = await call<WireState>("/state");
    projectPaths = wire.projects ?? [];
    return {
      mode: toMode(wire.mode),
      detectError: wire.detect_error || wire.models_error || "",
      detectKind: wire.detect_kind ?? "",
      modelsError: wire.models_error ?? "",
      modelsKind: wire.models_kind ?? "",
      config: toConfig(wire.config ?? {}),
      search: toSearch(wire.search ?? {}),
      agents: (wire.agents ?? []).map(toAgent),
      projects: toProjects(projectPaths),
      models: (wire.models ?? []).map(toModel),
      removesFolders: wire.removes_folders === true,
    };
  }

  async listModels(refresh?: boolean): Promise<Model[]> {
    const wire = await call<WireModel[] | { models?: WireModel[] }>(
      refresh ? "/models?refresh=1" : "/models",
    );
    const list = Array.isArray(wire) ? wire : (wire.models ?? []);
    return list.map(toModel);
  }

  async pickDirectory(): Promise<string | null> {
    const wire = await call<{ path?: string | null }>("/fs/pick", "POST", {});
    return wire.path ?? null;
  }

  async pickFiles(): Promise<string[]> {
    const wire = await call<{ paths?: string[] }>("/fs/pick", "POST", { kind: "file" });
    return wire.paths ?? [];
  }

  async pasteFile(name: string, data: string): Promise<string> {
    const wire = await call<{ path?: string }>("/fs/paste", "POST", { name, data });
    return wire.path ?? "";
  }

  async addProject(path: string): Promise<Project[]> {
    return this.setProjects(await call("/projects", "POST", { path }));
  }

  async reorderProjects(paths: string[]): Promise<Project[]> {
    return this.setProjects(await call("/projects", "PUT", { paths }));
  }

  async removeProject(path: string): Promise<{ projects: Project[]; retained: TrashFailure[] }> {
    let result: { projects?: string[]; retained_folders?: unknown };
    try {
      result = await call("/projects", "DELETE", { path });
    } catch (err) {
      const deleted = err instanceof ApiError ? err.body?.sessions_deleted : undefined;
      if (err instanceof ApiError && typeof deleted === "number" && deleted > 0) {
        throw new ProjectRemovalError(err, deleted, retainedFolders(err.body?.retained_folders));
      }
      throw err;
    }
    return { projects: this.setProjects(result), retained: retainedFolders(result.retained_folders) };
  }

  async listSessions(project: string): Promise<Session[]> {
    return listed(`/sessions?project=${encodeURIComponent(project)}`);
  }

  async createSession(project: string): Promise<Session> {
    return created({ project });
  }

  async listScratchSessions(): Promise<Session[]> {
    return listed("/sessions?scratch=1");
  }

  async createScratchSession(): Promise<Session> {
    return created({ scratch: true });
  }

  async getSession(id: string): Promise<Transcript> {
    const wire = await call<WireSnapshot>(`/sessions/${encodeURIComponent(id)}`);
    return toTranscript({ ...wire, id: wire.id ?? id });
  }

  async getGit(project: string): Promise<Git> {
    return toGit(await call<WireGit>(`/git?project=${encodeURIComponent(project)}`));
  }

  async gitLog(project: string): Promise<GitCommit[]> {
    const wire = await call<{ commits?: Partial<GitCommit>[] | null }>(`/git/log?project=${encodeURIComponent(project)}`);
    return (wire.commits ?? []).map((c) => ({
      hash: c.hash ?? "",
      short: c.short ?? "",
      subject: c.subject ?? "",
      body: c.body ?? "",
      author: c.author ?? "",
      when: c.when ?? 0,
      pushed: c.pushed ?? false,
    }));
  }

  async gitShow(project: string, hash: string): Promise<GitCommitFile[]> {
    const wire = await call<{ files?: Partial<GitCommitFile>[] | null }>(
      `/git/show?project=${encodeURIComponent(project)}&hash=${encodeURIComponent(hash)}`,
    );
    return (wire.files ?? []).map((f) => ({
      path: f.path ?? "",
      state: f.state ?? "changed",
      added: f.added ?? 0,
      removed: f.removed ?? 0,
      binary: f.binary ?? false,
    }));
  }

  async gitBranches(project: string): Promise<GitBranches> {
    const wire = await call<{ local?: Partial<GitBranch>[] | null; remote?: string[] | null }>(
      `/git/branches?project=${encodeURIComponent(project)}`,
    );
    return {
      local: (wire.local ?? []).map((b) => ({
        name: b.name ?? "",
        current: b.current ?? false,
        upstream: b.upstream ?? "",
        ahead: b.ahead ?? 0,
        behind: b.behind ?? 0,
      })),
      remote: wire.remote ?? [],
    };
  }

  async gitPatch(project: string): Promise<string> {
    const wire = await call<{ patch?: string }>(`/git/patch?project=${encodeURIComponent(project)}`);
    return wire.patch ?? "";
  }

  async gitInit(project: string): Promise<void> {
    await call("/git/init", "POST", { project });
  }

  async gitAction(project: string, op: GitOp, body: GitActionBody = {}): Promise<GitActionResult> {
    return call<GitActionResult>(`/git/${op}`, "POST", { project, ...body });
  }

  async gitDraft(session: string): Promise<{ summary: string; body: string }> {
    const wire = await call<{ summary?: string; body?: string }>(
      `/sessions/${encodeURIComponent(session)}/git/draft`,
      "POST",
      {},
    );
    return { summary: wire.summary ?? "", body: wire.body ?? "" };
  }

  async listProcesses(id: string): Promise<Process[]> {
    const wire = await call<{ processes?: WireEvent[] | null }>(
      `/sessions/${encodeURIComponent(id)}/processes`,
    );
    return (wire.processes ?? []).map(toProcess);
  }

  async stopProcess(id: string, proc: string): Promise<void> {
    await call<unknown>(
      `/sessions/${encodeURIComponent(id)}/processes/${encodeURIComponent(proc)}/stop`,
      "POST",
    );
  }

  async shellAction(id: string, callId: string, action: "background" | "stop"): Promise<void> {
    await call<unknown>(
      `/sessions/${encodeURIComponent(id)}/calls/${encodeURIComponent(callId)}/${action}`,
      "POST",
    );
  }

  async processOutput(id: string, proc: string): Promise<{ output: string; truncated: boolean }> {
    const wire = await call<{ output?: string; truncated?: boolean }>(
      `/sessions/${encodeURIComponent(id)}/processes/${encodeURIComponent(proc)}/output`,
    );
    return { output: wire.output ?? "", truncated: wire.truncated ?? false };
  }

  async readFile(id: string, path: string): Promise<ProjectFile> {
    const wire = await call<{ path?: string; kind?: string; bytes?: number; content?: string }>(
      `/sessions/${encodeURIComponent(id)}/file?path=${encodeURIComponent(path)}`,
    );
    const kind = wire.kind;
    return {
      path: wire.path ?? path,
      kind: kind === "image" || kind === "binary" || kind === "large" ? kind : "text",
      bytes: wire.bytes ?? 0,
      content: wire.content ?? "",
    };
  }

  async findFiles(project: string, q: string, session = ""): Promise<string[]> {
    const own = session ? `&session=${encodeURIComponent(session)}` : "";
    const wire = await call<{ files?: unknown[] | null }>(
      `/projects/files?project=${encodeURIComponent(project)}&q=${encodeURIComponent(q)}${own}`,
    );
    return (wire.files ?? []).filter((f): f is string => typeof f === "string" && f !== "");
  }

  async previewDelete(id: string): Promise<DeletionPreview> {
    const wire = await call<DeletionPreview>(`/sessions/${encodeURIComponent(id)}/kept`);
    if (typeof wire.kept !== "string") throw new Error("The harness did not identify which folder stays on disk");
    if (wire.deferred !== undefined && typeof wire.deferred !== "boolean") {
      throw new Error("The harness did not identify whether removal is deferred");
    }
    const counted = wire.carry?.unreadable ? !!wire.carry.record : (wire.carry?.count ?? 0) > 0;
    if (wire.carry && (!wire.carry_token || !wire.carry.destination || !counted)) {
      throw new Error("The harness did not identify the interrupted copy");
    }
    return wire;
  }

  async listDir(id: string, path: string): Promise<ProjectDir> {
    const wire = await call<{
      root?: string;
      path?: string;
      entries?: { name?: string; dir?: boolean; bytes?: number }[] | null;
    }>(`/sessions/${encodeURIComponent(id)}/dir?path=${encodeURIComponent(path)}`);
    return {
      root: wire.root ?? "",
      path: wire.path ?? path,
      entries: (wire.entries ?? [])
        .filter((e) => typeof e.name === "string" && e.name !== "")
        .map((e) => ({ name: e.name!, dir: e.dir === true, bytes: e.bytes ?? 0 })),
    };
  }

  attachmentUrl(file: string): string {
    return `${BASE}/files/${encodeURIComponent(file)}`;
  }

  pickedUrl(path: string): string {
    return `${BASE}/fs/picked?path=${encodeURIComponent(path)}`;
  }

  fileUrl(id: string, path: string): string {
    return `${BASE}/sessions/${encodeURIComponent(id)}/file?raw=1&path=${encodeURIComponent(path)}`;
  }

  async renameSession(id: string, title: string): Promise<void> {
    await call<unknown>(`/sessions/${encodeURIComponent(id)}`, "PUT", { title });
    const known = summaries.get(id);
    if (known) summaries.set(id, { ...known, title });
  }

  async setMode(id: string, mode: WorkMode): Promise<void> {
    await call<unknown>(`/sessions/${encodeURIComponent(id)}/mode`, "PUT", { mode });
  }

  async recoveryItems(): Promise<RecoveryItem[]> {
    return call<RecoveryItem[]>("/recovery/items");
  }

  async deleteRetained(name: string, generation?: string): Promise<void> {
    const query = generation ? `?generation=${encodeURIComponent(generation)}` : "";
    await call<unknown>(`/recovery/items/${encodeURIComponent(name)}${query}`, "DELETE");
  }

  async unreadableSessions(): Promise<UnreadableSession[]> {
    return call<UnreadableSession[]>("/recovery/sessions?include=runs");
  }

  async archiveUnreadable(id: string): Promise<string> {
    const result = await call<{ path: string }>(`/recovery/sessions/${encodeURIComponent(id)}/archive`, "POST");
    return result.path;
  }

  async moveSession(id: string, project: string, token?: string) {
    const result = await call<{ confirm: { files: number; token: string } | null }>(
      `/sessions/${encodeURIComponent(id)}/move`, "POST", { project, token },
    );
    return result.confirm;
  }

  async deleteSession(id: string, told?: DeletionPreview): Promise<TrashFailure | null> {
    const body = told && { kept: told.kept, deferred: told.deferred === true, carry_token: told.carry_token };
    const result = await call<Partial<TrashFailure>>(`/sessions/${encodeURIComponent(id)}`, "DELETE", body);
    summaries.delete(id);
    return retainedFolders([result])[0] ?? null;
  }

  async setEffort(id: string, effort: Effort | ""): Promise<void> {
    await call<unknown>(`/sessions/${encodeURIComponent(id)}/effort`, "PUT", { effort });
  }

  async sendMessage(
    id: string,
    text: string,
    files: string[] = [],
    mode?: WorkMode,
    effort?: Effort | "",
  ): Promise<Sent> {
    const wire = await call<WireSent>(
      `/sessions/${encodeURIComponent(id)}/message`,
      "POST",
      { text, attachments: files, mode, effort },
    );
    if (wire.queued) {
      return { queued: true, seq: 0, files: [], steers: toSteers(wire.steers) };
    }
    return { queued: false, seq: wire.seq, files: toAttached(wire.attachments), steers: [] };
  }

  // The harness rewrites the history and tells every tab to refetch, so
  // nothing here touches the transcript.
  async resend(id: string, seq: number, text?: string): Promise<void> {
    await call<unknown>(`/sessions/${encodeURIComponent(id)}/resend`, "POST", { seq, text });
  }

  async stop(id: string): Promise<void> {
    await call(`/sessions/${encodeURIComponent(id)}/stop`, "POST", {});
  }

  async answerNow(id: string): Promise<boolean> {
    const wire = await call<{ ok?: boolean }>(`/sessions/${encodeURIComponent(id)}/answer-now`, "POST", {});
    return wire.ok === true;
  }

  // A message the turn picked up in the meantime answers 410, which is the
  // false here and not a failure.
  private async onSteer(id: string, steer: string, method: string, body?: unknown, tail = ""): Promise<boolean> {
    try {
      await call(`/sessions/${encodeURIComponent(id)}/steers/${encodeURIComponent(steer)}${tail}`, method, body);
      return true;
    } catch (err) {
      if (err instanceof ApiError && err.status === 410) return false;
      throw err;
    }
  }

  editSteer(id: string, steer: string, text: string): Promise<boolean> {
    return this.onSteer(id, steer, "PUT", { text });
  }

  async deleteSteer(id: string, steer: string): Promise<string | null> {
    try {
      const wire = await call<{ notice?: string }>(
        `/sessions/${encodeURIComponent(id)}/steers/${encodeURIComponent(steer)}`,
        "DELETE",
      );
      return wire.notice ?? "";
    } catch (err) {
      if (err instanceof ApiError && err.status === 410) return null;
      throw err;
    }
  }

  sendSteerNow(id: string, steer: string): Promise<boolean> {
    return this.onSteer(id, steer, "POST", {}, "/now");
  }

  async compact(id: string): Promise<void> {
    await call(`/sessions/${encodeURIComponent(id)}/compact`, "POST", {});
  }

  async decide(permissionId: string, decision: PermissionDecision): Promise<void> {
    await call(`/permissions/${encodeURIComponent(permissionId)}`, "POST", decision);
  }

  async answer(questionId: string, answer: Answer): Promise<void> {
    await call(`/questions/${encodeURIComponent(questionId)}`, "POST", answer);
  }

  async updateConfig(patch: Partial<Config>): Promise<Config> {
    const { projects: _drop, ...body } = patch;
    const wire = await call<WireConfig>("/config", "PUT", body);
    return toConfig(wire);
  }

  async getTools(): Promise<ToolsetDebug> {
    const wire = await call<WireToolsetDebug>("/tools");
    return toToolsetDebug(wire);
  }

  async updateSearch(patch: SearchPatch): Promise<SearchConfig> {
    const wire = await call<{ search?: WireSearch }>("/search", "PUT", patch);
    return toSearch(wire.search ?? {});
  }

  async listMcp(): Promise<McpServer[]> {
    const wire = await call<{ servers?: Partial<McpServer>[] }>("/mcp");
    return (wire.servers ?? []).map(toMcp);
  }

  async saveMcp(servers: McpServerRecord[]): Promise<McpServer[]> {
    const wire = await call<{ servers?: Partial<McpServer>[] }>("/mcp", "PUT", { servers });
    return (wire.servers ?? []).map(toMcp);
  }

  async probeMcp(server: McpServerRecord): Promise<McpProbe> {
    const wire = await call<Partial<McpProbe>>("/mcp/probe", "POST", server);
    return {
      ok: wire.ok ?? false,
      error: wire.error ?? "",
      server: wire.server,
      tools: wire.tools ?? [],
      notes: wire.notes ?? [],
    };
  }

  async probeSearch(at: { provider: string; url: string; key: string }): Promise<SearchProbe> {
    const wire = await call<{ ok?: boolean; error?: string }>("/search/probe", "POST", at);
    return { ok: wire.ok ?? false, error: wire.error ?? "" };
  }

  async listAgents(): Promise<Agent[]> {
    const wire = await call<WireAgents>("/agents");
    return (wire.agents ?? []).map(toAgent);
  }

  async createAgent(patch: AgentPatch): Promise<Agent> {
    const wire = await call<WireAgents>("/agents", "POST", patch);
    return toAgent(wire.saved ?? {});
  }

  async updateAgent(id: string, patch: AgentPatch): Promise<Agent> {
    const wire = await call<WireAgents>(`/agents/${encodeURIComponent(id)}`, "PUT", patch);
    return toAgent(wire.saved ?? {});
  }

  async deleteAgent(id: string): Promise<Agent[]> {
    const wire = await call<WireAgents>(`/agents/${encodeURIComponent(id)}`, "DELETE");
    return (wire.agents ?? []).map(toAgent);
  }

  async selectAgent(id: string): Promise<Agent[]> {
    const wire = await call<WireAgents>(`/agents/${encodeURIComponent(id)}/select`, "POST", {});
    return (wire.agents ?? []).map(toAgent);
  }

  async probeAgent(
    at: { agent?: string; url: string; key?: string | null; protocol?: Protocol },
    refresh?: boolean,
  ): Promise<Probe> {
    const wire = await call<WireProbe>(
      refresh ? "/agents/probe?refresh=1" : "/agents/probe",
      "POST",
      at,
    );
    return toProbe(wire);
  }

  async listAllowlist(project: string): Promise<string[]> {
    const wire = await call<{ prefixes?: string[] }>(
      `/allowlist?project=${encodeURIComponent(project)}`,
    );
    return wire.prefixes ?? [];
  }

  async removeAllowed(project: string, prefix: string): Promise<string[]> {
    const wire = await call<{ prefixes?: string[] }>("/allowlist", "DELETE", {
      project,
      prefix,
    });
    return wire.prefixes ?? [];
  }

  events(session: string, onEvent: EventHandler): () => void {
    let source: EventSource | null = null;
    let closed = false;
    let failures = 0;
    const calls = takeCalls(session);

    // Frames that arrived while the tab was away come off the socket in one
    // read, and the browser hands them all over in a single task. They are
    // held here and applied together, so the page redraws once rather than
    // once per frame.
    let held: string[] = [];
    let frame = 0;

    const take = (name: string, raw: string): void => {
      // A resync supersedes what came before it, since the transcript is
      // about to be refetched whole.
      if (name === "resync") held = [];
      held.push(raw);
      if (frame === 0) frame = requestAnimationFrame(drain);
    };

    const drain = (): void => {
      frame = 0;
      const batch = held;
      held = [];
      for (const raw of batch) {
        try {
          if (!deliver(raw)) return;
        } catch {
          // A frame that cannot be applied is dropped, and the transcript is
          // refetched whole so the rest of the batch is not lost with it.
          void rebuild();
          return;
        }
      }
    };

    /** False once a resync has been asked for, which leaves the rest of the
        batch to the transcript that replaces it. */
    const deliver = (raw: string): boolean => {
      let wire: WireEvent;
      try {
        wire = JSON.parse(raw) as WireEvent;
      } catch {
        return true;
      }
      if (typeof wire.seq === "number") seqs.set(session, wire.seq);
      if (wire.type === "resync") {
        void rebuild();
        return false;
      }
      for (const event of mapEvent(wire, calls)) onEvent(event);
      return true;
    };

    const stopDrain = (): void => {
      held = [];
      if (frame !== 0) {
        cancelAnimationFrame(frame);
        frame = 0;
      }
    };

    // The replay ring has already passed the point this stream reached, so the
    // transcript is refetched whole and the stream reopened at the new mark.
    const rebuild = async (): Promise<void> => {
      source?.close();
      source = null;
      stopDrain();
      try {
        const transcript = await this.getSession(session);
        calls.clear();
        for (const [index, open] of takeCalls(session)) calls.set(index, open);
        onEvent({ type: "resync", transcript });
        open();
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        onEvent({ type: "connection", connected: false, message });
      }
    };

    const open = (): void => {
      if (closed) return;
      const from = seqs.get(session) ?? 0;
      const url = `${BASE}/events?session=${encodeURIComponent(session)}&from=${from}`;
      const es = new EventSource(url);
      source = es;

      es.onopen = () => {
        failures = 0;
        onEvent({ type: "connection", connected: true });
      };
      es.onmessage = (ev: MessageEvent<string>) => take("", ev.data);
      for (const name of EVENT_NAMES) {
        es.addEventListener(name, (ev) => take(name, (ev as MessageEvent<string>).data));
      }

      // A transport failure and a server event named error arrive on the same
      // listener, so the payload is what tells them apart.
      es.addEventListener("error", (ev) => {
        const data = (ev as MessageEvent<unknown>).data;
        if (typeof data === "string") {
          take("error", data);
          return;
        }
        failures += 1;
        // A stream the harness ended, which deleting a session does, is
        // reopened a moment later. The connection is reported lost once a
        // retry has failed too, so an ending on its own says nothing.
        if (failures > 1) onEvent({ type: "connection", connected: false });
        if (failures >= 5) {
          es.close();
          if (!closed) setTimeout(open, 3000);
        }
      });
    };

    open();
    return () => {
      closed = true;
      source?.close();
      source = null;
      stopDrain();
    };
  }

  watchSessions(onFeed: SessionFeedHandler): () => void {
    const es = new EventSource(`${BASE}/events/sessions`);
    // Each opening, a reconnect included, starts with the whole list.
    es.addEventListener("states", (ev) => {
      try {
        const wire = JSON.parse((ev as MessageEvent<string>).data) as {
          states?: Record<string, string>;
          running?: Record<string, number>;
        };
        const feed: Record<string, SessionFeed> = {};
        for (const [id, state] of Object.entries(wire.states ?? {})) feed[id] = { state: toStatus(state) };
        for (const [id, running] of Object.entries(wire.running ?? {})) feed[id] = { ...feed[id], running };
        onFeed(feed, true);
      } catch {
        // A list that cannot be read leaves the last one standing.
      }
    });
    es.addEventListener("state", (ev) => {
      try {
        const wire = JSON.parse((ev as MessageEvent<string>).data) as {
          session?: string;
          state?: string;
          running?: number;
        };
        if (!wire.session) return;
        const item: SessionFeed = {};
        if (wire.state !== undefined) item.state = toStatus(wire.state);
        if (wire.running !== undefined) item.running = wire.running;
        onFeed({ [wire.session]: item }, false);
      } catch {
        // One change that cannot be read is dropped.
      }
    });
    return () => es.close();
  }

  private setProjects(wire: string[] | { projects?: string[] }): Project[] {
    projectPaths = Array.isArray(wire) ? wire : (wire.projects ?? []);
    return toProjects(projectPaths);
  }
}

export const httpApi: HarnessApi = new HttpApi();

/** Reads one MCP server, every field optional on the wire. */
function toMcp(w: Partial<McpServer>): McpServer {
  return {
    name: w.name ?? "",
    enabled: w.enabled ?? true,
    transport: w.transport ?? "stdio",
    command: w.command ?? "",
    args: w.args ?? [],
    env: w.env ?? {},
    cwd: w.cwd ?? "",
    url: w.url ?? "",
    headers: w.headers ?? {},
    timeout_s: w.timeout_s ?? 0,
    read_only: w.read_only ?? false,
    allow: w.allow ?? [],
    problem: w.problem ?? "",
    state: w.state ?? "idle",
    error: w.error ?? "",
    tools: w.tools ?? [],
    running: w.running ?? 0,
  };
}
