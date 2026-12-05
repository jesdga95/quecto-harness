import type {
  Agent,
  Effort,
  PermMode,
  AgentPatch,
  Answer,
  Attached,
  Config,
  EventHandler,
  DiffKind,
  Git,
  GitActionBody,
  GitActionResult,
  GitBranches,
  GitCommit,
  GitCommitFile,
  GitFile,
  GitHunk,
  GitOp,
  ProjectFile,
  ProjectDir,
  HarnessApi,
  HarnessEvent,
  Model,
  PermissionDecision,
  Probe,
  Process,
  Protocol,
  Project,
  SearchConfig,
  SearchPatch,
  SearchProbe,
  McpServer,
  Routine,
  RoutineDraft,
  McpServerRecord,
  McpProbe,
  Sent,
  Session,
  SessionFeed,
  SessionFeedHandler,
  State,
  Todo,
  Transcript,
  TranscriptItem,
  ToolSpec,
  ToolsetDebug,
  Usage,
  WorkMode,
  Memory,
} from "./types";
import { ApiError } from "./http";
import { applyEvent, joinSteers, nextId, outcomeLabel, pushUser } from "../transcript";
import { answerText, type Asked } from "../question";
import { Tool } from "../tools";

// What a measurement of the fixed parts comes back with. The harness measures
// them after the first turn, so a session with no turn behind it has no split.
const MOCK_SYSTEM = 154;
const MOCK_RULES = 287;
const MOCK_TOOLS = 1026;
// The fewest message tokens the harness takes a compaction over.
const MOCK_COMPACT_FLOOR = 1000;

// A representative reading of the toolset debug view, in the order the model
// sees the tools. Enough to draw the harness pane without a backend.
const MOCK_TOOL_SPECS: ToolSpec[] = [
  {
    name: Tool.Read,
    tokens: 200,
    description: "Read a text file in the project; returns numbered lines.",
    params: [
      { name: "path", type: "string", description: "Path relative to the project root.", required: true },
      { name: "offset", type: "integer", description: "First line to return, 1-based.", required: false, minimum: 1 },
      { name: "limit", type: "integer", description: "Number of lines to return. Default 400.", required: false, minimum: 1 },
    ],
  },
  {
    name: Tool.Grep,
    tokens: 200,
    description: "Find files by name and lines by content.",
    params: [
      { name: "text", type: "string", description: "Text to look for inside files.", required: false },
      { name: "name", type: "string", description: "File name pattern, such as *.go.", required: false },
      { name: "path", type: "string", description: "Folder or file to search.", required: false },
      { name: "regex", type: "boolean", description: "Treat text as a regular expression.", required: false },
    ],
  },
  {
    name: Tool.WebSearch,
    tokens: 200,
    description: "Search the web; each result carries the part of its page that answers the query.",
    params: [
      { name: "query", type: "string", description: "What to search for.", required: true },
      { name: "results", type: "integer", description: "How many results to return.", required: false, minimum: 1 },
    ],
  },
  {
    name: Tool.Write,
    tokens: 200,
    description: "Write content to a file, creating or replacing it.",
    params: [
      { name: "path", type: "string", description: "Path relative to the project root.", required: true },
      { name: "content", type: "string", description: "The full file contents.", required: true },
    ],
  },
  {
    name: Tool.Edit,
    tokens: 200,
    description: "Replace one exact run of text in a file.",
    params: [
      { name: "path", type: "string", description: "Path relative to the project root.", required: true },
      { name: "old_string", type: "string", description: "The exact text to replace.", required: true },
      { name: "new_string", type: "string", description: "What to put in its place.", required: true },
    ],
  },
  {
    name: Tool.TodoWrite,
    tokens: 200,
    description: "Keep a short plan for the work in hand.",
    params: [{ name: "todos", type: "array", description: "The whole plan, in order.", required: true }],
  },
  {
    name: Tool.AskUserQuestion,
    tokens: 200,
    description: "Ask the user one or more questions and wait for the answers.",
    params: [
      { name: "questions", type: "array", description: "One question, or several together.", required: true },
    ],
  },
  {
    name: Tool.WritePlan,
    tokens: 200,
    description: "Write sections of a plan draft.",
    params: [
      { name: "title", type: "string", description: "The change, in a few words.", required: false },
      { name: "steps", type: "array", description: "The work in order.", required: false },
    ],
  },
  { name: Tool.ExitPlanMode, tokens: 200, description: "Put the plan draft to the user for approval.", params: [] },
  {
    name: Tool.Subagent,
    tokens: 200,
    description: "Delegate a task to an agent and wait for its result.",
    params: [
      { name: "agent", type: "string", description: "The name of the agent to run.", required: true },
      { name: "title", type: "string", description: "The task in a few words.", required: true },
      { name: "task", type: "string", description: "The whole brief.", required: true },
    ],
  },
  {
    name: Tool.SendMessage,
    tokens: 200,
    description: "Send one message to the agent at the other end of a call.",
    params: [
      { name: "to", type: "string", description: "The handle, or parent.", required: true },
      { name: "text", type: "string", description: "The message.", required: true },
    ],
  },
  {
    name: Tool.Bash,
    tokens: 200,
    description: "Run a shell command in the project root.",
    params: [
      { name: "command", type: "string", description: "The command line to run.", required: true },
      { name: "timeout_s", type: "integer", description: "Seconds before the command is killed.", required: false, minimum: 1 },
      { name: "background", type: "boolean", description: "Run it in the background and return at once.", required: false },
    ],
  },
  {
    name: Tool.Processes,
    tokens: 200,
    description: "List the commands running in the background for this session.",
    params: [],
  },
];

const MOCK_TOOLSET_DEBUG: ToolsetDebug = {
  tools: MOCK_TOOL_SPECS,
  sent: {
    full: MOCK_TOOL_SPECS.map((t) => t.name),
    minimal: [Tool.Read, Tool.Write, Tool.Edit, Tool.Bash, Tool.Processes],
    readonly: [Tool.Read, Tool.ReadImage, Tool.Grep, Tool.WebSearch, Tool.AskUserQuestion],
  },
  linked: [[Tool.Bash, Tool.Processes], [Tool.WritePlan, Tool.ExitPlanMode], [Tool.Subagent, Tool.SendMessage]],
  prompts: {
    readonly: "",
    full:
      "You are a coding agent working in /Users/jay/Projects/Personal/quecto-harness on darwin.\n" +
      "Tools: read, grep, web_search, write, edit, remember, schedule, todo_write, ask_user_question, write_plan, exit_plan_mode, subagent, send_message, bash, processes.\n\n" +
      "Use the grep tool, not a shell command, to locate files and lines.\n" +
      "Use the read tool, not cat, head or sed, to read a file.\n" +
      "Check the exit code of every bash result, and look into a failure before moving on.",
    minimal:
      "You are a coding agent working in /Users/jay/Projects/Personal/quecto-harness on darwin.\n" +
      "Tools: read, write, edit, bash, processes. The rules or this history may name a tool that is not in that list: it is not yours, so do not reach for it.\n\n" +
      "Use the read tool, not cat, head or sed, to read a file.\n" +
      "Check the exit code of every bash result, and look into a failure before moving on.",
  },
};

/** The split as the harness reports it: three measured parts and the rest. */
function split(usage: Usage): Usage {
  const messages = usage.prompt_tokens + usage.completion_tokens - MOCK_SYSTEM - MOCK_RULES - MOCK_TOOLS;
  if (messages < 0) return { ...usage, compactable: false };
  return {
    ...usage,
    breakdown: { system: MOCK_SYSTEM, rules: MOCK_RULES, tools: MOCK_TOOLS, messages },
    compactable: messages >= MOCK_COMPACT_FLOOR,
  };
}

// An in-memory repository, with one of each state the panel draws: a file
// split across both sides, a new file, a deletion, an untracked file and a
// binary one.
type MockFile = GitFile & { staged: boolean };

const hunk = (old_start: number, new_start: number, lines: [DiffKind, string][], section?: string): GitHunk => ({
  old_start,
  new_start,
  old_lines: lines.filter(([k]) => k !== "added").length,
  new_lines: lines.filter(([k]) => k !== "removed").length,
  section,
  lines: lines.map(([kind, text]) => ({ kind, text })),
});

function counted(f: Omit<MockFile, "link" | "added" | "removed" | "omitted">): MockFile {
  let added = 0;
  let removed = 0;
  for (const h of f.hunks)
    for (const l of h.lines) {
      if (l.kind === "added") added++;
      if (l.kind === "removed") removed++;
    }
  return { ...f, link: false, added, removed, omitted: 0 };
}

function mockFiles(): MockFile[] {
  return [
    counted({
      path: "internal/server/hub.go",
      state: "changed",
      binary: false,
      staged: true,
      hunks: [
        hunk(
          41,
          41,
          [
            ["context", "func (h *Hub) Publish(session string, ev agent.Event) {"],
            ["context", "\th.mu.RLock()"],
            ["removed", "\tch := h.subs[session]"],
            ["removed", "\th.mu.RUnlock()"],
            ["removed", "\tch <- ev"],
            ["added", "\tsubs := append([]chan agent.Event(nil), h.subs[session]...)"],
            ["added", "\th.mu.RUnlock()"],
            ["added", "\tfor _, ch := range subs {"],
            ["added", "\t\tselect {"],
            ["added", "\t\tcase ch <- ev:"],
            ["added", "\t\tdefault:"],
            ["added", "\t\t\th.drop(session, ch)"],
            ["added", "\t\t}"],
            ["added", "\t}"],
            ["context", "}"],
          ],
          "func (h *Hub) Publish(session string, ev agent.Event) {",
        ),
      ],
    }),
    counted({
      path: "internal/server/hub.go",
      state: "changed",
      binary: false,
      staged: false,
      hunks: [
        hunk(88, 95, [
          ["context", "func (h *Hub) drop(session string, ch chan agent.Event) {"],
          ["removed", "\tclose(ch)"],
          ["added", "\th.mu.Lock()"],
          ["added", "\tdefer h.mu.Unlock()"],
          ["added", "\tclose(ch)"],
          ["context", "}"],
        ]),
      ],
    }),
    counted({
      path: "internal/server/fanout_test.go",
      state: "untracked",
      binary: false,
      staged: false,
      hunks: [
        hunk(0, 1, [
          ["added", "package server"],
          ["added", ""],
          ["added", "func TestTwoTabsBothGetTheEvent(t *testing.T) {"],
          ["added", "}"],
        ]),
      ],
    }),
    counted({
      path: "docs/scratch.md",
      state: "deleted",
      binary: false,
      staged: false,
      hunks: [hunk(1, 0, [["removed", "# Scratch"], ["removed", "notes"]])],
    }),
    counted({ path: "web/src/logo.png", state: "changed", binary: true, staged: false, hunks: [] }),
  ];
}

function mockCommits(): GitCommit[] {
  const now = Math.floor(Date.now() / 1000);
  const subjects = [
    "Show each replacement in an edit as its own diff",
    "Narrow the agent popover",
    "Drop delegation entries for agents that no longer exist",
    "Rework the composer menus, and set effort per session",
  ];
  return subjects.map((subject, i) => ({
    hash: `${i}f3a9c1d2e`.padEnd(40, "0"),
    short: `${i}f3a9c1`,
    subject,
    body: "",
    author: "Mock",
    when: now - (i + 1) * 5400,
    pushed: i > 1,
  }));
}

const repo = {
  initialized: true,
  branch: "feat/fanout",
  files: mockFiles(),
  commits: mockCommits(),
  branches: ["main", "feat/fanout", "fix/router-autoload"],
};

class Cancelled extends Error {}

const MODELS: Model[] = [
  { id: "Gemma4-12B", status: "loaded", vision: true, ctx: 131072, ctxIsHint: false, efforts: null },
  { id: "Muse Glimmer 30B Q5", status: "unloaded", vision: false, ctx: 131072, ctxIsHint: true, efforts: null },
  { id: "Qwen3.6-35B-A3B Q5", status: "unloaded", vision: true, ctx: 131072, ctxIsHint: true, efforts: null },
  { id: "Qwen3.8-27B Q5", status: "unloaded", vision: true, ctx: 131072, ctxIsHint: true, efforts: null },
  { id: "Qwen3.8-27B Q8", status: "unloaded", vision: true, ctx: 131072, ctxIsHint: true, efforts: null },
  { id: "Qwen3.8-Flash-Next IQ4", status: "unloaded", vision: false, ctx: 65536, ctxIsHint: true, efforts: null },
];

// What each fake address holds. Keyed by the address rather than by the agent,
// so typing an address nothing is behind shows the unreachable state at once.
const ADDRESSES: Record<string, Model[]> = {
  "http://192.168.2.205:8080": MODELS,
  "http://10.0.0.14:1234": MODELS.slice(3, 5),
  "https://api.example.com/v1": [
    // A hosted endpoint that lists its models and says nothing about what
    // they hold.
    { id: "gpt-oss-120b", status: "loaded", vision: false, ctx: 0, ctxIsHint: false, efforts: null },
  ],
};

const AGENTS: Agent[] = [
  {
    id: "agt_local", name: "Local llama.cpp", enabled: true, calls: ["agt_studio"], url: "http://192.168.2.205:8080",
    key: "", protocol: "llamacpp", model: "Gemma4-12B", effort: "medium", preserve_reasoning: true,
    temperature: null, top_p: null, top_k: null, repeat_penalty: null,
    max_tokens: null, max_context: null, seed: null, concurrency: 1,
    description: "", instructions: "",
  },
  {
    id: "agt_studio", name: "Studio box", enabled: true, calls: [], url: "http://10.0.0.14:1234",
    key: "sk-studio", protocol: "responses", model: "Qwen3.8-27B Q5", effort: "high",
    preserve_reasoning: false,
    temperature: 0.7, top_p: 0.9, top_k: 40, repeat_penalty: 1.1,
    max_tokens: 8192, max_context: 200000, seed: null, concurrency: 4,
    description: "Reviews Go and writes none of it.",
    instructions: "Answer in British English.",
  },
  {
    id: "agt_cloud", name: "Cloud endpoint", enabled: true, calls: [], url: "https://api.example.com/v1",
    key: "", protocol: "chat", model: "gpt-oss-120b", effort: "medium", preserve_reasoning: true,
    temperature: null, top_p: null, top_k: null, repeat_penalty: null,
    max_tokens: null, max_context: null, seed: null, concurrency: 1,
    description: "", instructions: "",
  },
];

interface ScriptedTurn {
  reasoning: string;
  preface: string;
  tool: string;
  args: Record<string, unknown>;
  command: string;
  output: string;
  exit: number;
  truncated: boolean;
  reply: string;
  denied: string;
  /** Choices put to the user before the tool runs, on the turns that have
      them, so the card is on screen with no harness behind it. */
  questions?: Asked[];
  /** Files written after the tool, each a step of its own, so the file links
      and the panel have something to open. */
  writes?: { path: string; content: string }[];
  /** Files read before the tool, each a step of its own, so a running turn
      has enough steps to fold. */
  reads?: string[];
}

const MOCK_SVG = [
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 260">',
  "  <defs>",
  '    <linearGradient id="sun" x1="0" y1="0" x2="0" y2="1">',
  '      <stop offset="0" stop-color="#ffd166"/>',
  '      <stop offset="1" stop-color="#f77f00"/>',
  "    </linearGradient>",
  "  </defs>",
  '  <rect width="400" height="260" fill="#bde0fe"/>',
  '  <circle cx="300" cy="80" r="40" fill="url(#sun)"/>',
  '  <path d="M0 200 Q100 140 200 190 T400 180 V260 H0 Z" fill="#80b918"/>',
  '  <rect x="90" y="150" width="70" height="50" fill="#fefae0"/>',
  '  <polygon points="85,150 125,120 165,150" fill="#bc4749"/>',
  '  <text x="20" y="40" font-family="sans-serif" font-size="18" fill="#1d3557">Hello</text>',
  "</svg>",
  "",
].join("\n");

const MOCK_PY = ['def main():', '    print("Hello, World!")', "", "", 'if __name__ == "__main__":', "    main()", ""].join(
  "\n",
);

const MOCK_TODOS: Todo[] = [
  { content: "Read the hub and the routes", status: "completed" },
  { content: "Keep a set of subscribers per session", status: "in_progress" },
  { content: "Drop a slow reader instead of blocking", status: "pending" },
];

const MOCK_SUMMARY = [
  "Task: find why two tabs on one session each see half the events.",
  "Found: subscribe hands both tabs the same channel, so an event goes to",
  "whichever tab reads first. Files: internal/server/hub.go.",
  "Next: keep a set of subscribers per session and fan out on publish.",
].join(" ");

const LONG_OUTPUT = [
  "internal/agent/loop.go:41: undefined: compactIfNeeded",
  "internal/agent/loop.go:88: cannot use req (variable of type *chat.Request) as chat.Request",
  "internal/llm/client.go:12: imported and not used: \"time\"",
  "internal/server/sse.go:64: missing return",
  "internal/tools/shell.go:30: declared and not used: cancel",
].join("\n");

const MOCK_DRAWING = [
  "```svg",
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 180">',
  "<title>Hub fan out</title>",
  '<rect x="20" y="70" width="100" height="40" rx="8" fill="#dff3f0" stroke="#0f766e"/>',
  '<text x="70" y="95" text-anchor="middle" font-family="sans-serif" font-size="13">Publish</text>',
  '<rect x="290" y="20" width="110" height="36" rx="8" fill="#f1f5f9" stroke="#64748b"/>',
  '<text x="345" y="43" text-anchor="middle" font-family="sans-serif" font-size="13">Tab one</text>',
  '<rect x="290" y="72" width="110" height="36" rx="8" fill="#f1f5f9" stroke="#64748b"/>',
  '<text x="345" y="95" text-anchor="middle" font-family="sans-serif" font-size="13">Tab two</text>',
  '<rect x="290" y="124" width="110" height="36" rx="8" fill="#f1f5f9" stroke="#64748b"/>',
  '<text x="345" y="147" text-anchor="middle" font-family="sans-serif" font-size="13">Tab three</text>',
  '<path d="M120 90 L290 38 M120 90 L290 90 M120 90 L290 142" stroke="#0f766e" stroke-width="2" fill="none"/>',
  "</svg>",
  "```",
].join("\n");

function mockPage(title: string, label: string): string {
  return [
    "```html",
    "<!doctype html>",
    '<html lang="en">',
    "<head>",
    `<title>${title}</title>`,
    "<style>",
    "body { font-family: sans-serif; margin: 24px; color: #0f172a; }",
    "button { padding: 8px 14px; border-radius: 8px; border: 1px solid #0f766e; background: #dff3f0; }",
    "ul { padding-left: 18px; }",
    "</style>",
    "</head>",
    "<body>",
    `<h1>${title}</h1>`,
    "<p>Each click publishes one event to three tabs.</p>",
    `<button id="go">${label}</button>`,
    '<button id="leave">Leave the page</button>',
    '<ul id="log"><li>Waiting for a click</li></ul>',
    "<script>",
    'const log = document.getElementById("log");',
    "let n = 0;",
    'document.getElementById("go").onclick = () => {',
    "  n += 1;",
    '  log.innerHTML = ["one", "two", "three"].map((t) => `<li>Tab ${t} got event ${n}</li>`).join("");',
    "};",
    'document.getElementById("leave").onclick = () => { location.href = "https://example.com"; };',
    'document.body.insertAdjacentHTML("beforeend", "<p>Script ran.</p>");',
    "</script>",
    "</body>",
    "</html>",
    "```",
  ].join("\n");
}

const SCRIPT: ScriptedTurn[] = [
  {
    reasoning:
      "The user wants the layout of the project. I should not guess. " +
      "List the top level first, then decide what to read. ls is cheap and " +
      "tells me whether this is a Go module or something else.",
    preface: "Let me look at the project root first.\n\n",
    tool: Tool.Bash,
    args: { command: "ls -la", timeout_s: 120 },
    command: "ls -la",
    output: [
      "total 48",
      "drwxr-xr-x  12 jay  staff   384 sep  4 10:12 .",
      "drwxr-xr-x   9 jay  staff   288 sep  3 18:40 ..",
      "-rw-r--r--   1 jay  staff   162 sep  4 09:55 .gitignore",
      "-rw-r--r--   1 jay  staff  1204 sep  4 09:55 AGENTS.md",
      "-rw-r--r--   1 jay  staff   398 sep  4 09:55 Makefile",
      "drwxr-xr-x   3 jay  staff    96 sep  4 09:55 cmd",
      "-rw-r--r--   1 jay  staff    82 sep  4 09:55 go.mod",
      "drwxr-xr-x  10 jay  staff   320 sep  4 10:12 internal",
      "drwxr-xr-x   8 jay  staff   256 sep  4 10:12 web",
    ].join("\n"),
    exit: 0,
    truncated: false,
    reads: ["AGENTS.md", "go.mod", "Makefile", "cmd/quecto-harness/main.go", "internal/agent/engine.go"],
    writes: [
      { path: "example.svg", content: MOCK_SVG },
      { path: "hello.py", content: MOCK_PY },
    ],
    reply:
      "The project is a Go module.\n\n" +
      "## Layout\n" +
      "- `cmd` holds the entry point, see `cmd/quecto-harness/main.go`\n" +
      "- `internal` holds the agent loop, the model client and the tools\n" +
      "- `web` holds this interface, and `AGENTS.md` the house rules\n\n" +
      "I also wrote `example.svg`, a small scene, and `hello.py`, which prints a greeting.\n\n" +
      "Tell me which part to change and I will read it before touching anything.",
    denied:
      "No shell then. Paste the output of ls or name the file you want me to " +
      "read and I will work from that.",
  },
  {
    reasoning:
      "Before changing the loop I need to know it builds. go build is the " +
      "shortest check and its errors name the file and line.",
    preface: "Checking that it builds before I change anything.\n\n",
    tool: Tool.Bash,
    args: { command: "go build ./...", timeout_s: 120 },
    command: "go build ./...",
    output: LONG_OUTPUT,
    exit: 2,
    truncated: true,
    reads: ["internal/agent/loop.go", "internal/llm/client.go", "internal/server/sse.go"],
    reply:
      "The build is broken in four places, all under `internal`.\n\n" +
      "## What failed\n" +
      "- `internal/agent/loop.go` calls compactIfNeeded, which does not exist\n" +
      "- `internal/llm/client.go` imports time and never uses it\n" +
      "- `internal/server/sse.go` has a path with no return\n\n" +
      "The first one explains the rest. Say the word and I will fix them in order.",
    denied:
      "Denied, so I cannot see the build state. I can still read files if you " +
      "point me at one.",
  },
  {
    reasoning:
      "The tests are the only thing that says whether the parser still works " +
      "after the change. How much to run is the user's call, so ask.",
    preface: "One thing before I run them.\n\n",
    questions: [
      {
        question: "How much of the suite should I run?",
        options: [
          { label: "The package I touched", description: "Seconds, and covers the change" },
          { label: "The whole tree", description: "A minute, and catches what the change reached" },
        ],
        multi: false,
      },
      {
        question: "Which checks should run with it?",
        options: [
          { label: "Race detector", description: "Slower, and finds unsynchronised access" },
          { label: "Vet", description: "Catches suspicious constructs" },
          { label: "Coverage", description: "Reports which lines the tests reach" },
        ],
        multi: true,
      },
      {
        question: "What should I do if a test fails?",
        options: [
          { label: "Fix it", description: "Change the code until it passes" },
          { label: "Report it", description: "Stop and say what failed" },
        ],
        multi: false,
      },
    ],
    tool: Tool.Bash,
    args: { command: "go test ./internal/llm", timeout_s: 120 },
    command: "go test ./internal/llm",
    output: ["ok  \tquecto-harness/internal/llm\t0.412s"].join("\n"),
    exit: 0,
    truncated: false,
    reply:
      "Tests pass for the parser.\n\n" +
      "```\nok  quecto-harness/internal/llm  0.412s\n```\n\n" +
      "Nothing else in the tree touches it.",
    denied: "Not run. The change is unverified until those tests go through.",
  },
  {
    reasoning:
      "The user wants to see the hub rather than read about it. A drawing for " +
      "the fan out, then a page they can click.",
    preface: "Checking the hub file is where I think it is.\n\n",
    tool: Tool.Bash,
    args: { command: "ls internal/server", timeout_s: 120 },
    command: "ls internal/server",
    output: ["events.go", "hub.go", "routes.go", "server.go"].join("\n"),
    exit: 0,
    truncated: false,
    reply:
      "Here is how an event reaches every tab.\n\n" +
      MOCK_DRAWING +
      "\n\nAnd a page to try it:\n\n" +
      mockPage("Hub playground", "Publish") +
      "\n\nThe same page with a second button:\n\n" +
      mockPage("Hub playground", "Publish twice") +
      "\n\nThe last button tries to leave the page, which the panel stops. " +
      "The handler on its own:\n\n" +
      "```go internal/server/hub.go\n" +
      "func (h *Hub) Publish(e Event) {\n" +
      "\th.mu.Lock()\n" +
      "\tdefer h.mu.Unlock()\n" +
      "\tfor sub := range h.subs[e.Session] {\n" +
      "\t\tsub <- e\n" +
      "\t}\n" +
      "}\n" +
      "```",
    denied: "No listing then. I can still draw the hub from what I read earlier.",
  },
  {
    reasoning: "The user wants a cube in the open Blender file. The blender server runs Python in the live session.",
    preface: "I'll add the cube through Blender.\n\n",
    tool: "mcp__blender__execute_blender_code",
    args: { code: "import bpy\nbpy.ops.mesh.primitive_cube_add(size=2, location=(0, 0, 0))\nprint(bpy.context.active_object.name)" },
    command: JSON.stringify({
      code: "import bpy\nbpy.ops.mesh.primitive_cube_add(size=2, location=(0, 0, 0))\nprint(bpy.context.active_object.name)",
    }),
    output: "Cube.001",
    exit: 0,
    truncated: false,
    reply: "Added a 2 m cube at the origin. Blender named it Cube.001, since the scene already had a Cube.",
    denied: "Nothing was added to the scene.",
  },
];

function words(text: string): string[] {
  return text.match(/\S+\s*|\s+/g) ?? [];
}

function baseName(path: string): string {
  const parts = path.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

// The whole harness backend, faked in memory. Turns follow a fixed script and
// every delay is a timer, so the flow can be clicked through end to end.
export class MockApi implements HarnessApi {
  private config: Config = {
    listen: "127.0.0.1:7331",
    agent: "agt_local",
    permissions: "ask",
    toolset: "full",
    tools: [],
    compact_at: 0.8,
    max_tool_calls: 50,
    subagent_wait: false,
    shell: "/bin/sh",
    command_timeout_s: 120,
    background_after_s: 30,
    output_limit_bytes: 16384,
    projects: [
      "/Users/jay/Projects/Personal/quecto-harness",
      "/Users/jay/Projects/Personal/quecto-proxy",
    ],
  };

  // Off by default, the way a fresh config starts: the account is there with
  // an empty key, and web_search is not offered until one is typed.
  private mcp: McpServer[] = [
    {
      name: "blender",
      enabled: true,
      transport: "stdio",
      command: "uvx",
      args: ["--from", "git+https://projects.blender.org/lab/blender_mcp.git#subdirectory=mcp", "blender-mcp"],
      env: {},
      cwd: "",
      url: "",
      headers: {},
      timeout_s: 300,
      read_only: false,
      allow: ["get_objects_summary"],
      disabled_tools: ["search_api_docs"],
      descriptions: {
        execute_blender_code: "Run Python with full bpy access in the live Blender session.",
        get_objects_summary: "The collection hierarchy and its objects.",
        get_screenshot_of_window_as_image: "A screenshot of the Blender window.",
        search_api_docs: "Full-text search over the bundled API reference.",
      },
      problem: "",
      state: "running",
      error: "",
      tools: ["execute_blender_code", "get_objects_summary", "get_screenshot_of_window_as_image", "search_api_docs"],
      running: 1,
    },
    {
      name: "figma",
      enabled: true,
      transport: "http",
      command: "",
      args: [],
      env: {},
      cwd: "",
      url: "http://127.0.0.1:3845/mcp",
      headers: {},
      timeout_s: 0,
      read_only: true,
      allow: [],
      disabled_tools: [],
      descriptions: {},
      problem: "",
      state: "failed",
      error: "The last start failed: reach http://127.0.0.1:3845/mcp: connection refused",
      tools: [],
      running: 0,
    },
  ];

  private search: SearchConfig = {
    provider: "",
    paused: false,
    max_hits: 10,
    max_chars: 4000,
    timeout_s: 20,
    providers: [{ name: "exa", url: "https://api.exa.ai", key: "" }],
    known: ["exa"],
    ready: false,
  };

  private agents: Agent[] = AGENTS.map((a) => ({ ...a }));
  private models: Model[] = MODELS.map((m) => ({ ...m }));
  private sessions: Session[] = [];
  private transcripts = new Map<string, Transcript>();
  private handlers = new Map<string, EventHandler>();
  private watchers = new Set<SessionFeedHandler>();
  private allowlist = new Map<string, string[]>([
    ["/Users/jay/Projects/Personal/quecto-harness", ["git status", "go vet"]],
  ]);
  private turnIndex = new Map<string, number>();
  private lastSeq = new Map<string, number>();
  private pending:
    | { id: string; session: string; settle: (d: PermissionDecision) => void }
    | null = null;
  private openQuestion:
    | { id: string; session: string; settle: (a: Answer) => void }
    | null = null;
  // The work in flight. A compaction holds the session the way a turn does, so
  // a message typed against it waits, but a stop does not reach it.
  private steerSeq = 0;
  private steerEdits = new Map<string, { token: string; timer: ReturnType<typeof setTimeout> }>();
  /** The queued message a send now asked for, held until the cut turn ends. */
  private sendOnly = "";
  private running: { session: string; cancelled: boolean; compacting?: boolean } | null = null;
  // When the running turn began, so the cost line under the answer is real
  // wall clock rather than a made-up number.
  private turnStart = 0;
  // What the scripted turns wrote, which is all the project readFile knows.
  private files = new Map<string, string>([
    ["AGENTS.md", "# Working in this repo\n\nAnswer in as few words as the question needs.\n"],
    ["cmd/quecto-harness/main.go", 'package main\n\nfunc main() {\n\tprintln("quecto")\n}\n'],
  ]);
  // Commands the mock started in the background. One is still printing, so the
  // panel has a tail that moves and a Stop that does something.
  private procs: { proc: Process; session: string; lines: string[] }[] = [];
  private procTimers = new Map<string, ReturnType<typeof setInterval>>();
  private procSeq = 0;

  constructor() {
    this.seed();
  }

  // reads

  async getState(): Promise<State> {
    await this.tick();
    const probe = this.probe(this.active());
    this.models = probe.models;
    return {
      mode: probe.mode,
      detectError: probe.detectError,
      detectKind: probe.detectKind,
      modelsError: probe.modelsError,
      modelsKind: probe.modelsKind,
      config: { ...this.config },
      search: { ...this.search, providers: this.search.providers.map((p) => ({ ...p })) },
      agents: this.agents.map((a) => ({ ...a })),
      projects: this.config.projects.map((p) => ({ path: p, name: baseName(p) })),
      models: probe.models.map((m) => ({ ...m })),
      protocols: [
        { name: "llamacpp", label: "llama.cpp", hint: "A llama.cpp server, one model or a router.", sampling: ["temperature", "top_p", "top_k", "repeat_penalty", "seed"], default: true },
        { name: "basalt", label: "Basalt", hint: "A Basalt local inference server.", sampling: ["temperature", "top_p", "top_k", "repeat_penalty", "seed"], default: false },
        { name: "chat", label: "Chat", hint: "Any OpenAI-compatible chat completions endpoint.", sampling: ["temperature", "top_p", "seed"], default: false },
        { name: "responses", label: "Responses", hint: "The OpenAI Responses API.", sampling: ["temperature", "top_p"], default: false },
        { name: "anthropic", label: "Anthropic", hint: "The Anthropic Messages API.", sampling: [], default: false },
      ],
    };
  }

  async listModels(_refresh?: boolean): Promise<Model[]> {
    await this.tick();
    this.models = this.probe(this.active()).models;
    return this.models.map((m) => ({ ...m }));
  }

  // agents

  /** The agent answering, or an empty one when there is none. */
  private active(): Agent | undefined {
    return this.agents.find((a) => a.id === this.config.agent);
  }

  /** What one address holds. An address nothing is behind is unreachable, and
      the cloud endpoint wants a key before it will say anything. */
  private probe(at: { key?: string; url: string } | undefined): Probe {
    const empty = { models: [], detectError: "", detectKind: "", modelsError: "", modelsKind: "" };
    if (!at) {
      const why =
        this.agents.length > 0
          ? "Every agent is disabled: enable one in the agents dialog"
          : "No agent is selected: create one in the agents dialog";
      return { ...empty, mode: "unknown", detectError: why };
    }
    const held = ADDRESSES[at.url];
    if (!held) {
      return { ...empty, mode: "unknown", detectError: "Nothing answered at that address", detectKind: "unreachable" };
    }
    if (at.url.startsWith("https://") && !at.key) {
      return { ...empty, mode: "list", modelsError: "The key was rejected", modelsKind: "auth" };
    }
    return { ...empty, mode: at.url.startsWith("https://") ? "list" : "router", models: held.map((m) => ({ ...m })) };
  }

  async listAgents(): Promise<Agent[]> {
    await this.tick();
    return this.agents.map((a) => ({ ...a }));
  }

  async createAgent(patch: AgentPatch): Promise<Agent> {
    await this.tick(160);
    const name = (patch.name ?? "").trim();
    if (name === "") throw new Error("Name the agent: an agent needs a name");
    if (this.agents.some((a) => a.name.toLowerCase() === name.toLowerCase())) {
      throw new Error(`An agent named "${name}" already exists: choose another name`);
    }
    const agent: Agent = {
      id: nextId("agt"), enabled: true, calls: [], url: "", key: "", model: "",
      protocol: "llamacpp", effort: "medium", preserve_reasoning: true,
      temperature: null, top_p: null,
      top_k: null, repeat_penalty: null, max_tokens: null, max_context: null, seed: null,
      concurrency: 1, description: "", instructions: "", ...patch, name,
    };
    this.agents.push(agent);
    if (this.config.agent === "") this.config.agent = this.firstEnabled();
    return { ...agent };
  }

  /** The first agent that can answer, which is where the selection falls. */
  private firstEnabled(): string {
    return this.agents.find((a) => a.enabled)?.id ?? "";
  }

  async updateAgent(id: string, patch: AgentPatch): Promise<Agent> {
    await this.tick(160);
    const at = this.agents.findIndex((a) => a.id === id);
    const current = this.agents[at];
    if (!current) throw new Error("No agent with that id: it may have been deleted");
    const name = (patch.name ?? current.name).trim();
    if (name === "") throw new Error("Name the agent: an agent needs a name");
    if (this.agents.some((a) => a.id !== id && a.name.toLowerCase() === name.toLowerCase())) {
      throw new Error(`An agent named "${name}" already exists: choose another name`);
    }
    const next: Agent = { ...current, ...patch, name };
    this.agents[at] = next;
    if (!next.enabled && id === this.config.agent) this.config.agent = this.firstEnabled();
    if (this.config.agent === "") this.config.agent = this.firstEnabled();
    this.repoint(this.active()?.model ?? "");
    return { ...next };
  }

  async deleteAgent(id: string): Promise<Agent[]> {
    await this.tick(160);
    this.agents = this.agents.filter((a) => a.id !== id);
    if (this.config.agent === id) {
      this.config.agent = this.firstEnabled();
      this.repoint(this.active()?.model ?? "");
    }
    return this.agents.map((a) => ({ ...a }));
  }

  async selectAgent(id: string): Promise<Agent[]> {
    await this.tick(160);
    const agent = this.agents.find((a) => a.id === id);
    if (!agent) {
      throw new Error("No agent with that id: it may have been deleted");
    }
    if (!agent.enabled) {
      throw new Error(`Agent "${agent.name}" is disabled: enable it to select it`);
    }
    this.config.agent = id;
    this.repoint(this.active()?.model ?? "");
    return this.agents.map((a) => ({ ...a }));
  }

  async probeAgent(
    at: { agent?: string; url: string; key?: string; protocol?: Protocol },
    _refresh?: boolean,
  ): Promise<Probe> {
    await this.tick(400);
    const stored = this.agents.find((a) => a.id === at.agent);
    return this.probe({ url: at.url, key: at.key ?? stored?.key });
  }

  /** One agent answers, so its model is every session's model. */
  private repoint(model: string): void {
    for (const t of this.transcripts.values()) t.session.model = model;
  }

  async pickDirectory(): Promise<string | null> {
    await this.tick();
    const answer = window.prompt(
      "The real harness opens the host folder dialog here.",
      "/Users/jay/Projects/Personal/new-project",
    );
    return answer?.trim() ? answer.trim() : null;
  }

  async pickFiles(): Promise<string[]> {
    await this.tick();
    const answer = window.prompt(
      "The real harness opens the host file dialog here. Several paths, comma separated.",
      "/Users/jay/Projects/Personal/quecto-harness/AGENTS.md,/Users/jay/Pictures/tree.jpg",
    );
    return (answer ?? "")
      .split(",")
      .map((p) => p.trim())
      .filter(Boolean);
  }

  async pasteFile(name: string, data: string): Promise<string> {
    await this.tick();
    if (!data) throw new Error("The pasted file is empty");
    return `/Users/jay/.quecto-harness/uploads/${crypto.randomUUID()}/${name}`;
  }

  async listSessions(project: string): Promise<Session[]> {
    await this.tick();
    // A subagent run is reachable from the row that launched it, not the list.
    return this.sessions
      .filter((s) => s.project === project && s.parent === "")
      .map((s) => ({ ...s }));
  }

  /** A copy, the way a fetched transcript would be, so the tab owns its items. */
  async getSession(id: string): Promise<Transcript> {
    await this.tick();
    const t = this.transcripts.get(id);
    if (!t) throw new Error(`session ${id} not found`);
    const run = this.running?.session === id ? this.running : null;
    return {
      session: { ...t.session },
      items: t.items.map((i) => ({ ...i })),
      usage: { ...t.usage },
      todos: t.todos.map((todo) => ({ ...todo })),
      steers: t.steers.map((st) => ({ ...st, files: [...st.files] })),
      // A session the mock is not running keeps the status it was seeded with,
      // so a subagent left part way through still reads as working.
      status: run ? (run.compacting ? "compacting" : "streaming") : t.status,
      mode: t.mode,
      effort: t.effort ?? "",
      toolset: t.toolset,
      draft: t.draft,
    };
  }

  async setEffort(id: string, effort: Effort | ""): Promise<void> {
    await this.tick();
    const t = this.transcripts.get(id);
    if (t) t.effort = effort;
  }

  async setRoutineMode(id: string, mode: PermMode): Promise<void> {
    await this.tick();
    const t = this.transcripts.get(id);
    if (t) t.routineMode = mode;
  }

  async setMode(id: string, mode: WorkMode): Promise<void> {
    await this.tick();
    const t = this.transcripts.get(id);
    if (t) t.mode = mode;
  }

  async getGit(_project: string): Promise<Git> {
    await this.tick();
    if (!repo.initialized) return { available: true, repo: false, status: null };
    const strip = ({ staged: _, ...f }: MockFile): GitFile => f;
    const ahead = repo.commits.filter((c) => !c.pushed).length;
    return {
      available: true,
      repo: true,
      status: {
        branch: repo.branch,
        detached: false,
        head: repo.commits[0]?.short ?? "",
        upstream: `origin/${repo.branch}`,
        ahead,
        behind: 0,
        remotes: true,
        staged: repo.files.filter((f) => f.staged).map(strip),
        unstaged: repo.files.filter((f) => !f.staged).map(strip),
        hidden: 0,
      },
    };
  }

  async gitLog(_project: string): Promise<GitCommit[]> {
    await this.tick();
    return repo.commits.map((c) => ({ ...c }));
  }

  async gitShow(_project: string, hash: string): Promise<GitCommitFile[]> {
    await this.tick();
    const n = hash.charCodeAt(0) % 3;
    const files: GitCommitFile[] = [
      { path: "web/src/lib/components/WriteDiff.svelte", state: "changed", added: 48 - n, removed: 12, binary: false },
      { path: "internal/tools/replace.go", state: "changed", added: 9, removed: 3 + n, binary: false },
    ];
    return files.slice(0, n + 1);
  }

  async gitBranches(_project: string): Promise<GitBranches> {
    await this.tick();
    return {
      local: repo.branches.map((name) => ({
        name,
        current: name === repo.branch,
        upstream: `origin/${name}`,
        ahead: name === repo.branch ? repo.commits.filter((c) => !c.pushed).length : 0,
        behind: name === "fix/router-autoload" ? 3 : 0,
      })),
      remote: ["origin/main", "origin/dev"],
    };
  }

  async gitPatch(_project: string): Promise<string> {
    await this.tick();
    return repo.files
      .filter((f) => f.hunks.length > 0)
      .map((f) =>
        [
          `diff --git a/${f.path} b/${f.path}`,
          `--- a/${f.path}`,
          `+++ b/${f.path}`,
          ...f.hunks.flatMap((h) => [
            `@@ -${h.old_start},${h.old_lines} +${h.new_start},${h.new_lines} @@`,
            ...h.lines.map((l) => ({ added: "+", removed: "-", context: " " })[l.kind] + l.text),
          ]),
        ].join("\n"),
      )
      .join("\n");
  }

  async gitInit(_project: string): Promise<void> {
    await this.tick();
    repo.initialized = true;
  }

  async gitAction(_project: string, op: GitOp, body: GitActionBody = {}): Promise<GitActionResult> {
    await this.tick();
    const paths = new Set(body.paths ?? []);
    const merge = (path: string) => {
      const both = repo.files.filter((f) => f.path === path);
      if (both.length < 2) return;
      const [a, b] = both as [MockFile, MockFile];
      repo.files = repo.files.filter((f) => f !== b);
      a.hunks = [...a.hunks, ...b.hunks];
      Object.assign(a, counted(a));
    };
    switch (op) {
      case "stage":
      case "unstage":
        for (const f of repo.files) if (paths.has(f.path)) f.staged = op === "stage";
        for (const p of paths) merge(p);
        break;
      case "discard":
        repo.files = repo.files.filter((f) => f.staged || !paths.has(f.path));
        break;
      case "hunk": {
        const ref = body.hunk;
        const file = repo.files.find((f) => f.path === ref?.path && f.staged === ref?.staged);
        if (!file || !ref) throw new Error("That hunk has changed since it was shown: look again and retry");
        const h = file.hunks.find((x) => x.old_start === ref.old_start && x.new_start === ref.new_start);
        if (!h) throw new Error("That hunk has changed since it was shown: look again and retry");
        file.hunks = file.hunks.filter((x) => x !== h);
        Object.assign(file, counted(file));
        if (file.hunks.length === 0) repo.files = repo.files.filter((f) => f !== file);
        if (body.action !== "discard") {
          const staged = body.action === "stage";
          const other = repo.files.find((f) => f.path === file.path && f.staged === staged);
          if (other) Object.assign(other, counted({ ...other, hunks: [...other.hunks, h] }));
          else repo.files.push(counted({ ...file, staged, hunks: [h] }));
        }
        break;
      }
      case "commit": {
        if (!body.message?.trim() && !body.amend) throw new Error("Commit failed: a commit needs a message");
        const taken = body.all ? repo.files : repo.files.filter((f) => f.staged);
        if (taken.length === 0 && !body.amend) throw new Error("Commit failed: nothing to commit, working tree clean");
        repo.files = repo.files.filter((f) => !taken.includes(f));
        const short = Math.random().toString(16).slice(2, 9);
        const [subject = "", ...rest] = (body.message ?? "").split("\n");
        const commit: GitCommit = {
          hash: short.padEnd(40, "0"),
          short,
          subject,
          body: rest.join("\n").trim(),
          author: "Mock",
          when: Math.floor(Date.now() / 1000),
          pushed: !!body.push,
        };
        if (body.amend) repo.commits[0] = { ...commit, subject: subject || (repo.commits[0]?.subject ?? "") };
        else repo.commits.unshift(commit);
        return { hash: short };
      }
      case "undo":
        repo.commits.shift();
        break;
      case "push":
        for (const c of repo.commits) c.pushed = true;
        break;
      case "stash":
        repo.files = [];
        break;
      case "checkout": {
        const name = (body.branch ?? "").replace(/^origin\//, "");
        if (body.create || !repo.branches.includes(name)) repo.branches.push(name);
        if (body.stash) repo.files = [];
        repo.branch = name;
        break;
      }
    }
    return {};
  }

  async gitDraft(_session: string): Promise<{ summary: string; body: string }> {
    await new Promise((r) => setTimeout(r, 900));
    return {
      summary: "Fan events out to every tab watching a session",
      body: "A second tab used to steal the channel from the first. Each subscriber now gets its own copy, and a slow one is dropped instead of blocking the turn.",
    };
  }

  async listProcesses(id: string): Promise<Process[]> {
    await this.tick();
    if (!this.transcripts.has(id)) throw new Error(`session ${id} not found`);
    return this.procs
      .filter((p) => p.session === id)
      .map((p) => ({ ...p.proc, tail: [...p.proc.tail] }));
  }

  async shellAction(_id: string, _call: string, _action: "background" | "stop"): Promise<void> {
    await this.tick();
  }

  async stopProcess(id: string, proc: string): Promise<void> {
    await this.tick();
    const state = this.procs.find((p) => p.session === id && p.proc.id === proc);
    if (!state || state.proc.status !== "running") return;
    const timer = this.procTimers.get(proc);
    if (timer) clearInterval(timer);
    this.procTimers.delete(proc);
    state.proc.status = "stopped";
    state.proc.exitCode = 130;
    state.proc.endedAt = Date.now();
    this.emit(id, {
      type: "proc_end",
      id: proc,
      status: "stopped",
      exitCode: 130,
      bytes: state.proc.bytes,
      endedAt: state.proc.endedAt,
    });
  }

  async processOutput(id: string, proc: string): Promise<{ output: string; truncated: boolean }> {
    await this.tick();
    const state = this.procs.find((p) => p.session === id && p.proc.id === proc);
    if (!state) throw new Error(`No such process: ${proc}`);
    return { output: state.lines.join("\n"), truncated: false };
  }

  async fileAction(): Promise<void> {
    await this.tick();
  }

  async readFile(id: string, path: string): Promise<ProjectFile> {
    await this.tick();
    if (!this.transcripts.has(id)) throw new Error(`session ${id} not found`);
    const clean = path.replace(/^\.\//, "").replace(/^\/Users\/jay\/Projects\/Personal\/quecto-harness\//, "");
    const content = this.files.get(clean);
    if (content === undefined) throw new Error(`No such file: ${clean}`);
    return { path: clean, kind: "text", bytes: content.length, content };
  }

  async findFiles(_project: string, q: string): Promise<string[]> {
    await this.tick(60);
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    return [...this.files.keys()]
      .filter((path) => words.every((w) => path.toLowerCase().includes(w)))
      .sort((a, b) => a.length - b.length)
      .slice(0, 30);
  }

  async listDir(id: string, path: string): Promise<ProjectDir> {
    await this.tick();
    if (!this.transcripts.has(id)) throw new Error(`session ${id} not found`);
    const prefix = path ? `${path}/` : "";
    const seen = new Map<string, { name: string; dir: boolean; bytes: number }>();
    for (const [file, content] of this.files) {
      if (!file.startsWith(prefix)) continue;
      const [name, ...rest] = file.slice(prefix.length).split("/");
      if (!name) continue;
      seen.set(name, { name, dir: rest.length > 0, bytes: rest.length > 0 ? 0 : content.length });
    }
    if (path && seen.size === 0) throw new Error(`No such folder: ${path}`);
    const entries = [...seen.values()].sort((a, b) =>
      a.dir !== b.dir ? (a.dir ? -1 : 1) : a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
    );
    return { root: this.config.projects[0] ?? "", path, entries };
  }

  attachmentUrl(file: string): string {
    return `/api/files/${encodeURIComponent(file)}`;
  }

  pickedUrl(path: string): string {
    return `/api/fs/picked?path=${encodeURIComponent(path)}`;
  }

  fileUrl(id: string, path: string): string {
    return `/api/sessions/${encodeURIComponent(id)}/file?raw=1&path=${encodeURIComponent(path)}`;
  }

  async renameSession(id: string, title: string): Promise<void> {
    await this.tick();
    const session = this.sessions.find((s) => s.id === id);
    if (session) session.title = title;
  }

  async deleteSession(id: string): Promise<void> {
    await this.tick();
    this.sessions = this.sessions.filter((s) => s.id !== id);
    this.transcripts.delete(id);
  }

  // writes

  async addProject(path: string): Promise<Project[]> {
    await this.tick();
    // The server puts a new project in front of the list, so the newest is
    // first; the mock keeps the same order.
    if (!this.config.projects.includes(path)) this.config.projects.unshift(path);
    return this.config.projects.map((p) => ({ path: p, name: baseName(p) }));
  }

  async reorderProjects(paths: string[]): Promise<Project[]> {
    await this.tick();
    const current = this.config.projects;
    if (paths.length !== current.length || !paths.every((p) => current.includes(p))) {
      throw new Error(
        "The order does not name every project exactly once: refetch the list and try again",
      );
    }
    this.config.projects = [...paths];
    return this.config.projects.map((p) => ({ path: p, name: baseName(p) }));
  }

  async removeProject(path: string): Promise<Project[]> {
    await this.tick();
    this.config.projects = this.config.projects.filter((p) => p !== path);
    return this.config.projects.map((p) => ({ path: p, name: baseName(p) }));
  }

  async createSession(project: string): Promise<Session> {
    await this.tick();
    const model = this.active()?.model ?? "";
    const session: Session = {
      id: nextId("s"),
      project,
      model,
      title: "New session",
      updated: new Date().toISOString(),
      parent: "",
      children: [],
    };
    // Newest first: a new conversation leads its project's list.
    this.sessions.unshift(session);
    this.transcripts.set(session.id, {
      session,
      items: [],
      usage: { prompt_tokens: 0, completion_tokens: 0, n_ctx: this.ctxOf(model) },
      todos: [],
      steers: [],
      status: "idle",
      mode: "execute",
      toolset: this.config.toolset,
      draft: null,
    });
    return { ...session };
  }

  async updateConfig(patch: Partial<Config>): Promise<Config> {
    await this.tick(160);
    this.config = { ...this.config, ...patch };
    return { ...this.config };
  }

  async getTools(): Promise<ToolsetDebug> {
    await this.tick(160);
    return {
      tools: MOCK_TOOLSET_DEBUG.tools.map((t) => ({ ...t, params: t.params.map((p) => ({ ...p })) })),
      sent: structuredClone(MOCK_TOOLSET_DEBUG.sent),
      linked: structuredClone(MOCK_TOOLSET_DEBUG.linked),
      prompts: { ...MOCK_TOOLSET_DEBUG.prompts },
    };
  }

  async updateSearch(patch: SearchPatch): Promise<SearchConfig> {
    await this.tick(160);
    if (patch.provider !== undefined && patch.provider !== "" && !this.search.known.includes(patch.provider)) {
      throw new Error(
        `Provider "${patch.provider}" is not in the list of allowed providers: leave it empty to turn search off`,
      );
    }
    this.search = {
      ...this.search,
      ...patch,
      providers: (patch.providers ?? this.search.providers).map((p) => ({ ...p })),
    };
    this.search.ready =
      !this.search.paused &&
      this.search.provider !== "" &&
      (this.search.providers.find((p) => p.name === this.search.provider)?.key ?? "") !== "";
    return { ...this.search, providers: this.search.providers.map((p) => ({ ...p })) };
  }

  async listMcp(): Promise<McpServer[]> {
    await this.tick(120);
    return this.mcp.map((s) => structuredClone(s));
  }

  private routines: Routine[] = [
    {
      id: "r1", name: "Dependency check", project: "/Users/jay/Projects/Personal/quecto-harness",
      prompt: "List outdated Go and npm dependencies. Change nothing.", repeat: "weekly", time: "09:00",
      day: 1, date: "", mode: "ask", enabled: true, catch_up: true, next: "2026-12-07T09:00:00",
      runs: [{ at: "2026-11-30T09:00:00", session: "s1", state: "waiting" }],
    },
  ];

  async listRoutines(): Promise<Routine[]> {
    await this.tick();
    return structuredClone(this.routines);
  }

  async saveRoutine(draft: RoutineDraft): Promise<string> {
    await this.tick();
    const id = draft.id || `r${this.routines.length + 1}`;
    const was = this.routines.find((r) => r.id === id);
    const next = { ...draft, id, next: was?.next ?? "", runs: was?.runs ?? [] };
    this.routines = was ? this.routines.map((r) => (r.id === id ? next : r)) : [...this.routines, next];
    return id;
  }

  async deleteRoutine(id: string): Promise<void> {
    await this.tick();
    this.routines = this.routines.filter((r) => r.id !== id);
  }

  async runRoutine(_id: string): Promise<void> {
    await this.tick();
  }

  private memory = ["Prefers short replies without preamble.", "Never commit without being asked."];

  async getMemory(): Promise<Memory> {
    await this.tick();
    return { notes: [...this.memory] };
  }

  async saveMemory(_base: string[], notes: string[]): Promise<string[]> {
    await this.tick();
    this.memory = notes.map((n) => n.trim()).filter(Boolean);
    return [...this.memory];
  }

  async saveMcp(servers: McpServerRecord[]): Promise<McpServer[]> {
    await this.tick(160);
    const names = new Set<string>();
    for (const s of servers) {
      if (!/^[A-Za-z0-9_-]{1,32}$/.test(s.name)) {
        throw new Error(`Server name "${s.name}" may hold only letters, digits, - and _, up to 32`);
      }
      if (names.has(s.name)) throw new Error(`Two servers are named ${s.name}: give each its own name`);
      names.add(s.name);
    }
    this.mcp = servers.map((s) => {
      const was = this.mcp.find((m) => m.name === s.name);
      const problem =
        s.transport === "stdio" && !s.command
          ? "A stdio server needs a command."
          : s.transport === "http" && !/^https?:\/\//.test(s.url)
            ? "An http server needs a url starting http:// or https://."
            : "";
      return {
        ...structuredClone(s),
        problem,
        state: was?.state ?? "idle",
        error: was?.error ?? "",
        tools: was?.tools ?? [],
        descriptions: was?.descriptions ?? {},
        running: was?.running ?? 0,
      };
    });
    return this.mcp.map((s) => structuredClone(s));
  }

  async probeMcp(server: McpServerRecord): Promise<McpProbe> {
    await this.tick(900);
    if (server.transport === "stdio" && !server.command) return { ok: false, error: "A stdio server needs a command." };
    if (server.transport === "http") {
      return { ok: false, error: `The server did not start: reach ${server.url}: connection refused` };
    }
    return {
      ok: true,
      server: { name: "Blender", version: "1.0.3", protocol: "2025-06-18" },
      tools: [
        { name: "execute_blender_code", description: "Run Python with full bpy access in the live Blender session." },
        { name: "get_objects_summary", description: "The collection hierarchy and its objects." },
        { name: "get_screenshot_of_window_as_image", description: "A screenshot of the Blender window." },
        { name: "search_api_docs", description: "Full-text search over the bundled API reference." },
      ],
      notes: [],
    };
  }

  async probeSearch(at: { provider: string; url: string; key: string }): Promise<SearchProbe> {
    await this.tick(600);
    if (!this.search.known.includes(at.provider)) {
      throw new Error(`Provider "${at.provider}" is not in the list of allowed providers`);
    }
    if (at.url.trim() !== "" && !/^https?:\/\/\S+\.\S+/.test(at.url.trim())) {
      throw new Error(`Address "${at.url}" is not an http or https URL with a host`);
    }
    if (at.key === "") {
      return { ok: false, error: "The key was not sent: an unauthenticated request gets a price, not an answer." };
    }
    return { ok: true };
  }

  async listAllowlist(project: string): Promise<string[]> {
    await this.tick();
    return (this.allowlist.get(project) ?? []).slice();
  }

  async removeAllowed(project: string, prefix: string): Promise<string[]> {
    await this.tick();
    const list = (this.allowlist.get(project) ?? []).filter((p) => p !== prefix);
    this.allowlist.set(project, list);
    return list.slice();
  }

  async decide(permissionId: string, decision: PermissionDecision): Promise<void> {
    await this.tick();
    if (!this.pending || this.pending.id !== permissionId) return;
    this.resolvePending(decision);
  }

  async answer(questionId: string, chosen: Answer): Promise<void> {
    await this.tick();
    if (!this.openQuestion || this.openQuestion.id !== questionId) return;
    this.settleQuestion(chosen);
  }

  async answerNow(): Promise<boolean> {
    await this.tick();
    return false;
  }

  async stop(session: string): Promise<void> {
    await this.tick();
    const run = this.running;
    // A compaction is not stoppable, the way the harness refuses it.
    if (run && run.session === session && !run.compacting) run.cancelled = true;
    if (this.pending) this.resolvePending({ decision: "deny", reason: "stopped" });
    // The turn is unwound by the cancel the settle carries, the way a stop
    // under a permission card is.
    if (this.openQuestion) this.settleQuestion({ options: [], text: "" });
  }

  async compact(session: string): Promise<void> {
    const t = this.transcripts.get(session);
    if (!t) return;
    const run = { session, cancelled: false, compacting: true };
    this.running = run;
    this.emit(session, { type: "status", status: "compacting" });
    const before = t.usage.prompt_tokens + t.usage.completion_tokens;
    const after = Math.min(before, Math.max(600, Math.round(before * 0.062)));
    await this.tick(1100);
    if (this.running === run) this.running = null;
    t.usage = split({ prompt_tokens: after, completion_tokens: 0, n_ctx: t.usage.n_ctx });
    this.send(session, t, {
      type: "compacted",
      before,
      after,
      summary: MOCK_SUMMARY,
    });
    this.emit(session, { type: "usage", ...t.usage });
    this.emit(session, { type: "status", status: "idle" });
    this.flushSteer(session, t);
  }

  // stream

  events(session: string, onEvent: EventHandler): () => void {
    this.handlers.set(session, onEvent);
    return () => {
      if (this.handlers.get(session) === onEvent) this.handlers.delete(session);
    };
  }

  watchSessions(onFeed: SessionFeedHandler): () => void {
    this.watchers.add(onFeed);
    const feed: Record<string, SessionFeed> = {};
    for (const [id, t] of this.transcripts) {
      const run = this.running?.session === id;
      const held = this.pending?.session === id || this.openQuestion?.session === id;
      const status = held ? "waiting" : run ? "streaming" : t.status;
      if (status !== "idle") feed[id] = { state: status };
    }
    for (const p of this.procs) {
      if (p.proc.status !== "running") continue;
      feed[p.session] = { ...feed[p.session], running: (feed[p.session]?.running ?? 0) + 1 };
    }
    onFeed(feed, true);
    return () => this.watchers.delete(onFeed);
  }

  async sendMessage(
    session: string,
    text: string,
    files: string[] = [],
    mode?: WorkMode,
  ): Promise<Sent> {
    const t = this.transcripts.get(session);
    if (!t) return { queued: false, seq: 0, files: [], steers: [] };
    if (mode) t.mode = mode;
    const attached: Attached[] = files.map((path) => ({
      path,
      kind: /\.(png|jpe?g|gif|webp)$/i.test(path) ? "image" : "text",
      bytes: 2400,
    }));
    // A message typed while a turn runs waits for it, behind whatever is
    // already waiting.
    if (this.running?.session === session) {
      t.steers.push({ id: `q${++this.steerSeq}`, text, files: attached, from: "" });
      const steers = t.steers.map((st) => ({ ...st, files: [...st.files] }));
      this.emit(session, { type: "queued", steers });
      return { queued: true, seq: 0, files: [], steers };
    }
    const seq = this.mintSeq(session);
    pushUser(t.items, text, attached, seq);
    if (t.session.title === "New session") t.session.title = title(text);
    void this.runTurn(session, t);
    return { queued: false, seq, files: attached, steers: [] };
  }

  // The harness rewrites the history and tells every tab to refetch, which is
  // the resync here. The files ride along: an edit changes the words only.
  async resend(session: string, seq: number, text?: string): Promise<void> {
    await this.tick();
    const t = this.transcripts.get(session);
    if (!t) return;
    let at = -1;
    for (let i = t.items.length - 1; i >= 0; i--) {
      if (t.items[i]?.kind === "user") {
        at = i;
        break;
      }
    }
    const message = t.items[at];
    if (!message || message.kind !== "user" || message.seq !== seq) {
      throw new Error("That is not the last message: only the last one can be sent again");
    }
    t.items.length = at;
    const words = text ?? message.text;
    pushUser(t.items, words, message.files, this.mintSeq(session), words !== message.text);
    this.emit(session, { type: "resync", transcript: await this.getSession(session) });
    void this.runTurn(session, t);
  }

  /** Entry numbers are never reused, so an edit cannot land on a number the
      transcript already showed. */
  private mintSeq(session: string): number {
    const next = (this.lastSeq.get(session) ?? 0) + 1;
    this.lastSeq.set(session, next);
    return next;
  }

  // internals

  private async runTurn(session: string, t: Transcript): Promise<void> {
    const turn = { session, cancelled: false };
    this.running = turn;
    this.turnStart = Date.now();
    const index = this.turnIndex.get(session) ?? 0;
    const script = SCRIPT[index % SCRIPT.length]!;
    this.turnIndex.set(session, index + 1);

    try {
      // A model the mock does not hold is loaded by the first turn that needs
      // it, and nothing else in the turn happens until it answers.
      if (this.load(t.session.model)) {
        this.emit(session, { type: "status", status: "loading" });
        await this.sleep(900, turn);
      }
      this.emit(session, { type: "status", status: "thinking" });
      // The plan the real harness keeps with todo_write, one step further on
      // each turn so the panel has something to show.
      t.todos = MOCK_TODOS.map((todo, i) => ({
        content: todo.content,
        status: i < index ? "completed" : i === index ? "in_progress" : "pending",
      }));
      this.emit(session, { type: "todos", todos: t.todos });
      await this.sleep(420, turn);
      this.settle(t.session.model, t);

      if ((this.active()?.effort ?? "medium") !== "off") {
        for (const chunk of chunks(script.reasoning, 5)) {
          this.send(session, t, { type: "reasoning", text: chunk });
          await this.sleep(120, turn);
        }
      }

      this.emit(session, { type: "status", status: "streaming" });
      await this.stream(session, t, script.preface, turn);

      if (script.questions) {
        const qs = script.questions;
        const askCall = nextId("t");
        this.send(session, t, {
          type: "tool_call",
          id: askCall,
          name: Tool.AskUserQuestion,
          args: {
            questions: qs.map((q) => ({
              question: q.question,
              options: q.options,
              multi_select: q.multi,
            })),
          },
        });
        this.emit(session, { type: "status", status: "waiting" });
        const lines: string[] = [];
        for (const [index, q] of qs.entries()) {
          const askId = nextId("ask");
          this.send(session, t, { type: "question", id: askCall, ask: askId, index });
          const chosen = await this.askQuestion(askId, session, turn);
          const text = answerText(q.options, chosen.options, chosen.text);
          lines.push(qs.length === 1 ? text : `${index + 1}. ${q.question} ${text}`);
        }
        this.emit(session, { type: "status", status: "running" });
        this.send(session, t, {
          type: "tool_output",
          id: askCall,
          output: lines.join("\n"),
          exit_code: null,
          truncated: false,
        });
        await this.sleep(260, turn);
      }

      for (const path of script.reads ?? []) {
        const id = nextId("t");
        this.send(session, t, { type: "tool_call", id, name: Tool.Read, args: { path } });
        this.emit(session, { type: "status", status: "running" });
        this.send(session, t, { type: "tool_start", id, name: Tool.Read, timeout_s: null });
        await this.sleep(700, turn);
        this.send(session, t, {
          type: "tool_output",
          id,
          output: `     1\t// ${path}\n     2\t\n     3\tpackage main\n`,
          exit_code: null,
          truncated: false,
        });
        this.emit(session, { type: "status", status: "streaming" });
        await this.sleep(240, turn);
      }

      const callId = nextId("t");
      this.send(session, t, {
        type: "tool_call",
        id: callId,
        name: script.tool,
        args: script.args,
      });
      await this.sleep(260, turn);

      let allowed = this.preapproved(t.session.project, script.command);
      let reason = "";
      if (!allowed) {
        const permId = nextId("p");
        this.emit(session, { type: "status", status: "waiting" });
        this.send(session, t, {
          type: "permission",
          id: permId,
          tool: script.tool,
          agent: "",
          command: script.command,
          description: "",
          prefix: prefixOf(script.command),
        });
        const decision = await this.ask(permId, session, turn);
        if (decision.decision === "always") {
          const list = this.allowlist.get(t.session.project) ?? [];
          list.push(decision.prefix);
          this.allowlist.set(t.session.project, list);
        }
        allowed = decision.decision !== "deny";
        if (decision.decision === "deny") reason = decision.reason;
      }

      if (allowed) {
        this.emit(session, { type: "status", status: "running" });
        this.send(session, t, {
          type: "tool_start",
          id: callId,
          name: script.tool,
          timeout_s: script.tool === Tool.Bash ? 600 : null,
        });
        await this.sleep(900, turn);
        this.send(session, t, {
          type: "tool_output",
          id: callId,
          output: script.output,
          exit_code: script.exit,
          truncated: script.truncated,
        });
      } else {
        this.send(session, t, {
          type: "tool_output",
          id: callId,
          output: `denied by user: ${reason || "no reason given"}`,
          exit_code: 1,
          truncated: false,
        });
      }

      if (allowed) {
        for (const write of script.writes ?? []) {
          const id = nextId("t");
          const fresh = !this.files.has(write.path);
          this.send(session, t, { type: "tool_call", id, name: Tool.Write, args: write });
          await this.sleep(200, turn);
          this.send(session, t, { type: "tool_start", id, name: Tool.Write, timeout_s: null });
          this.files.set(write.path, write.content);
          const lines = write.content.replace(/\n$/, "").split("\n").length;
          this.send(session, t, {
            type: "tool_output",
            id,
            output: `${fresh ? "wrote" : "replaced"} ${write.path} (${write.content.length} bytes, ${lines} lines)`,
            exit_code: null,
            truncated: false,
            meta: { added: lines, removed: 0 },
          });
          await this.sleep(160, turn);
        }
      }

      this.emit(session, { type: "status", status: "streaming" });
      await this.sleep(300, turn);
      await this.stream(session, t, allowed ? script.reply : script.denied, turn);

      const grown = allowed ? 2600 + script.output.length : 900;
      t.usage = split({
        prompt_tokens: t.usage.prompt_tokens + grown,
        completion_tokens: t.usage.completion_tokens + 240,
        n_ctx: this.ctxOf(t.session.model),
        tok_per_s: 52,
        cached_pct: Math.min(94, 61 + index * 6),
      });
      this.emit(session, { type: "usage", ...t.usage });
      if (this.absorb(session, t)) return;
      this.finish(session, t);
      if (index === 0) this.nameSession(session, t);
    } catch (err) {
      const cut = err instanceof Cancelled;
      if (!cut) {
        this.send(session, t, { type: "error", message: String(err) });
      } else {
        this.send(session, t, { type: "error", message: "Turn stopped by user" });
      }
      this.finish(session, t, cut);
    } finally {
      if (this.running === turn) this.running = null;
      this.flushSteer(session, t);
    }
  }

  /** Sends the messages the work they were typed against ended without
      picking up. A stop leaves some behind, and so does a compaction. */
  private flushSteer(session: string, t: Transcript): void {
    if (this.running?.session === session || t.steers.length === 0) return;
    const only = t.steers.find((st) => st.id === this.sendOnly && !st.editing)?.id;
    this.sendOnly = "";
    const taken = t.steers.filter((st) => !st.editing && (!only || st.id === only));
    t.steers = t.steers.filter((st) => !taken.includes(st));
    if (taken.length === 0) return;
    const held = joinSteers(taken);
    this.emit(session, { type: "queued", steers: t.steers.map((st) => ({ ...st, files: [...st.files] })) });
    void this.sendMessage(session, held.text, held.files.map((f) => f.path));
  }

  /** Picks up the messages typed against this turn, or only the one named, so
      the turn carries on with them. */
  private absorb(session: string, t: Transcript, only?: string): boolean {
    const taken = t.steers.filter((st) => !st.editing && (!only || st.id === only));
    t.steers = t.steers.filter((st) => !taken.includes(st));
    if (taken.length === 0) return false;
    const held = joinSteers(taken);
    const seq = this.mintSeq(session);
    pushUser(t.items, held.text, held.files, seq, false, held.from);
    this.emit(session, { type: "message", seq, text: held.text, from: held.from, files: held.files });
    this.emit(session, { type: "queued", steers: t.steers.map((st) => ({ ...st, files: [...st.files] })) });
    if (this.running?.session === session) this.running = null;
    void this.runTurn(session, t);
    return true;
  }

  async holdSteer(session: string, steer: string, token?: string) {
    await this.tick();
    const t = this.transcripts.get(session);
    const row = t?.steers.find((st) => st.id === steer);
    if (!t || !row) throw new ApiError("The message is no longer queued", 410);
    const edit = this.steerEdits.get(steer);
    if (edit?.token !== token) throw new ApiError("This edit is unavailable", 409);
    if (edit) clearTimeout(edit.timer);
    token ??= nextId("edit");
    const timer = setTimeout(() => this.releaseSteer(session, t, steer), 60_000);
    this.steerEdits.set(steer, { token, timer });
    if (!row.editing) {
      row.editing = true;
      this.emit(session, { type: "queued", steers: t.steers.map((st) => ({ ...st })) });
    }
    return { token, text: row.text };
  }

  private releaseSteer(session: string, t: Transcript, steer: string): void {
    this.steerEdits.delete(steer);
    const row = t.steers.find((st) => st.id === steer);
    if (!row) return;
    row.editing = false;
    this.emit(session, { type: "queued", steers: t.steers.map((st) => ({ ...st })) });
    this.flushSteer(session, t);
  }

  async editSteer(session: string, steer: string, token: string, text?: string): Promise<void> {
    await this.tick();
    const t = this.transcripts.get(session);
    const row = t?.steers.find((st) => st.id === steer);
    if (!t || !row) throw new ApiError("The message is no longer queued", 410);
    const edit = this.steerEdits.get(steer);
    if (!edit || edit.token !== token) throw new ApiError("This edit has expired", 409);
    if (text !== undefined) {
      if (!text.trim() && !row.files.length) throw new Error("The message is empty");
      row.text = text;
    }
    clearTimeout(edit.timer);
    this.releaseSteer(session, t, steer);
  }

  async deleteSteer(session: string, steer: string): Promise<string | null> {
    await this.tick();
    const t = this.transcripts.get(session);
    if (!t || !t.steers.some((st) => st.id === steer)) return null;
    if (this.steerEdits.has(steer)) throw new ApiError("This message is being edited", 409);
    t.steers = t.steers.filter((st) => st.id !== steer);
    this.emit(session, { type: "queued", steers: t.steers.map((st) => ({ ...st, files: [...st.files] })) });
    return "";
  }

  async sendSteerNow(session: string, steer: string): Promise<boolean> {
    await this.tick();
    const t = this.transcripts.get(session);
    if (!t || !t.steers.some((st) => st.id === steer)) return false;
    if (this.steerEdits.has(steer)) throw new ApiError("This message is being edited", 409);
    const run = this.running;
    if (run && run.session === session && !run.compacting) run.cancelled = true;
    this.sendOnly = steer;
    return true;
  }

  // The harness asks the model for a title after the first turn, and the
  // sidebar picks it up off the stream.
  private nameSession(session: string, t: Transcript): void {
    const named = "Fan out the SSE hub";
    t.session.title = named;
    const summary = this.sessions.find((s) => s.id === session);
    if (summary) summary.title = named;
    this.emit(session, { type: "title", title: named });
  }

  private finish(session: string, t: Transcript, cut = false): void {
    const ms = Date.now() - this.turnStart;
    const tokens = t.items.reduce(
      (n, i) => n + (i.kind === "assistant" || i.kind === "reasoning" ? tokensIn(i.text) : 0),
      0,
    );
    const input = 36000 + tokens * 3;
    // A turn cut short keeps its clock and names the call it lost, rather than
    // reporting figures that no model server ever sent.
    this.send(session, t, {
      type: "done",
      cost: {
        tokens: cut ? 0 : tokens,
        ms,
        tokPerS: cut ? 0 : 52,
        requests: cut ? 1 : 4,
        input: cut ? undefined : input,
        window: cut ? undefined : input,
        cached: cut ? undefined : Math.round(input * 0.99),
        unrecorded: cut ? 1 : undefined,
        stopped: cut ? 1 : undefined,
        llmMs: Math.round(ms * 0.8),
        genMs: Math.round(ms * 0.6),
        firstMs: 2800,
        toolMs: Math.round(ms * 0.15),
        agent: this.active()?.name,
        model: this.active()?.model,
        perRequest: cut
          ? undefined
          : [0.82, 0.88, 0.94, 1].map((f, i) => ({
              window: Math.round(input * f),
              tokens: Math.round(tokens / 4),
              firstMs: 600 + i * 90,
              genMs: Math.round((ms * 0.6) / 4),
            })),
      },
    });
    this.emit(session, { type: "status", status: "idle" });
  }

  private async stream(
    session: string,
    t: Transcript,
    text: string,
    turn: { cancelled: boolean },
  ): Promise<void> {
    for (const token of words(text)) {
      this.send(session, t, { type: "delta", text: token });
      await this.sleep(28, turn);
    }
  }

  /** Records the event on the stored transcript, then hands it to the tab. */
  private send(session: string, t: Transcript, event: HarnessEvent): void {
    applyEvent(t.items, event);
    this.emit(session, event);
  }

  /** A background command the mock is running. Its lines arrive in chunks, the
      way a real tail coalesces, and it ends when they are all out. */
  private startProc(session: string, command: string, lines: string[]): void {
    this.procSeq += 1;
    const id = `p-${this.procSeq}`;
    const state = {
      proc: {
        id,
        call: nextId("t"),
        command,
        pid: 4100 + this.procSeq * 37,
        status: "running",
        startedAt: Date.now() - 24000,
        exitCode: null,
        bytes: 0,
        tail: [],
        tailCut: false,
        spill: `/Users/jay/.quecto-harness/spill/bash-${id}.txt`,
      } as Process,
      session,
      lines,
    };
    this.procs.push(state);
    this.emit(session, { type: "proc_start", proc: { ...state.proc } });
    let sent = 0;
    const timer = setInterval(() => {
      const take = state.lines.slice(sent, sent + 3);
      sent += take.length;
      state.proc.tailCut ||= state.proc.tail.length + take.length > 200;
      state.proc.tail = [...state.proc.tail, ...take].slice(-200);
      state.proc.bytes += take.reduce((n, line) => n + line.length + 1, 0);
      this.emit(session, { type: "proc_output", id, lines: take, bytes: state.proc.bytes, truncated: state.proc.tailCut });
      if (sent >= state.lines.length) {
        clearInterval(timer);
        this.procTimers.delete(id);
        state.proc.status = "done";
        state.proc.exitCode = 0;
        state.proc.endedAt = Date.now();
        this.emit(session, {
          type: "proc_end",
          id,
          status: "done",
          exitCode: 0,
          bytes: state.proc.bytes,
          endedAt: state.proc.endedAt,
        });
      }
    }, 900);
    this.procTimers.set(id, timer);
  }

  private emit(session: string, event: HarnessEvent): void {
    this.handlers.get(session)?.(event);
    if (event.type === "status") {
      for (const watch of this.watchers) watch({ [session]: { state: event.status } }, false);
    }
    if (event.type === "proc_start" || event.type === "proc_end") {
      const running = this.procs.filter((p) => p.session === session && p.proc.status === "running").length;
      for (const watch of this.watchers) watch({ [session]: { running } }, false);
    }
  }

  /** Answers the open card and remembers the answer on the stored transcript. */
  private resolvePending(decision: PermissionDecision): void {
    const pending = this.pending;
    if (!pending) return;
    this.pending = null;
    const t = this.transcripts.get(pending.session);
    const item = t?.items.find((i) => i.kind === "permission" && i.id === pending.id);
    if (item && item.kind === "permission") item.outcome = outcomeLabel(decision);
    pending.settle(decision);
  }

  private ask(id: string, session: string, turn: { cancelled: boolean }): Promise<PermissionDecision> {
    return new Promise((resolve, reject) => {
      if (turn.cancelled) {
        reject(new Cancelled());
        return;
      }
      this.pending = {
        id,
        session,
        settle: (d) => (turn.cancelled ? reject(new Cancelled()) : resolve(d)),
      };
    });
  }

  private askQuestion(id: string, session: string, turn: { cancelled: boolean }): Promise<Answer> {
    return new Promise((resolve, reject) => {
      if (turn.cancelled) {
        reject(new Cancelled());
        return;
      }
      this.openQuestion = {
        id,
        session,
        settle: (a) => (turn.cancelled ? reject(new Cancelled()) : resolve(a)),
      };
    });
  }

  private settleQuestion(chosen: Answer): void {
    const open = this.openQuestion;
    if (!open) return;
    this.openQuestion = null;
    open.settle(chosen);
  }

  private sleep(ms: number, turn: { cancelled: boolean }): Promise<void> {
    return new Promise((resolve, reject) => {
      setTimeout(() => (turn.cancelled ? reject(new Cancelled()) : resolve()), ms);
    });
  }

  private tick(ms = 90): Promise<void> {
    return new Promise((resolve) => setTimeout(resolve, ms));
  }

  private preapproved(project: string, command: string): boolean {
    if (this.config.permissions === "full") return true;
    if (this.config.permissions !== "allowlist") return false;
    const list = this.allowlist.get(project) ?? [];
    return list.some((p) => command.startsWith(p));
  }

  /** Reports whether the model had to be loaded, which is the wait a turn
      opens with. */
  private load(id: string): boolean {
    const model = this.models.find((m) => m.id === id);
    if (!model || model.status !== "unloaded") return false;
    model.status = "loading";
    return true;
  }

  private settle(id: string, t: Transcript): void {
    const model = this.models.find((m) => m.id === id);
    if (model && model.status === "loading") {
      model.status = "loaded";
      model.ctxIsHint = false;
    }
    t.usage.n_ctx = this.ctxOf(id);
  }

  // The window a session is measured against: the answering agent's override,
  // else what the model reports, else nothing, which is no limit.
  private ctxOf(id: string): number {
    const agent = this.agents.find((a) => a.id === this.config.agent);
    if (agent?.max_context) return agent.max_context;
    return this.models.find((m) => m.id === id)?.ctx ?? 0;
  }

  /** One project with history, one empty, so both states are visible on load. */
  private seed(): void {
    const project = this.config.projects[0]!;
    const first: Session = {
      id: nextId("s"),
      project,
      model: "Gemma4-12B",
      title: "Wire the SSE hub",
      updated: new Date(Date.now() - 3_600_000).toISOString(),
      parent: "",
      children: [],
    };
    const second: Session = {
      id: nextId("s"),
      project,
      model: "Gemma4-12B",
      title: "New session",
      updated: new Date(Date.now() - 600_000).toISOString(),
      parent: "",
      children: [],
    };
    const third: Session = {
      id: nextId("s"),
      project: this.config.projects[1]!,
      model: "Qwen3.8-27B Q5",
      title: "Dashboard palette",
      updated: new Date(Date.now() - 86_400_000).toISOString(),
      parent: "",
      children: [],
    };
    // A subagent run, so the launched row, the way back and a message from an
    // agent are all on screen before anything is clicked.
    const worker: Session = {
      id: nextId("s"),
      project,
      model: "Qwen3.8-27B Q5",
      title: "Audit hub.go for races",
      updated: new Date(Date.now() - 1_800_000).toISOString(),
      parent: first.id,
      children: [],
    };
    // A second run, still working, so the chip counts one and the panel draws
    // a step that has not finished.
    const auditor: Session = {
      id: nextId("s"),
      project,
      model: "Kimi K2 Thinking",
      title: "Check handlers for a missing context",
      updated: new Date(Date.now() - 300_000).toISOString(),
      parent: first.id,
      children: [],
    };
    first.children = [
      { id: auditor.id, title: auditor.title, agent: "Cloud reasoner", status: "running", fill: 16400 },
      { id: worker.id, title: worker.title, agent: "Studio box", status: "idle", fill: 22100 },
    ];
    this.sessions.push(first, second, third, worker, auditor);
    this.turnIndex.set(first.id, 2);

    // One command that finished and one still printing, so the panel has a row
    // that says how it ended and a tail that moves.
    const buildLines = [
      "npm ci",
      "vite build",
      "internal/web/dist/index.html written",
    ];
    this.procs.push({
      session: first.id,
      lines: buildLines,
      proc: {
        id: "p-0",
        call: "t-seed",
        command: "make web",
        pid: 3988,
        status: "done",
        startedAt: Date.now() - 180000,
        endedAt: Date.now() - 150000,
        exitCode: 0,
        bytes: buildLines.reduce((n, line) => n + line.length + 1, 0),
        tail: buildLines,
        tailCut: false,
        spill: "/Users/jay/.quecto-harness/spill/bash-p-0.txt",
      },
    });
    this.startProc(
      first.id,
      "go test -race ./...",
      [
        "?  quecto-harness/cmd/quecto-harness\t[no test files]",
        "ok  quecto-harness/internal/agent\t1.412s",
        "ok  quecto-harness/internal/llm\t0.884s",
        "ok  quecto-harness/internal/perms\t0.301s",
        "ok  quecto-harness/internal/prompts\t0.102s",
        "ok  quecto-harness/internal/server\t2.117s",
        "ok  quecto-harness/internal/tools\t1.043s",
      ],
    );

    const auditorItems: TranscriptItem[] = [];
    pushUser(auditorItems, "check every handler for a missing context and report what you find",
      [], this.mintSeq(auditor.id), false, "Local llama.cpp");
    for (const e of auditorEvents()) applyEvent(auditorItems, e);
    this.transcripts.set(auditor.id, {
      session: auditor,
      items: auditorItems,
      usage: split({ prompt_tokens: 5200, completion_tokens: 300, n_ctx: 262144 }),
      todos: [],
      steers: [],
      status: "running",
      mode: "execute",
      toolset: "full",
      draft: null,
    });

    const workerItems: TranscriptItem[] = [];
    pushUser(workerItems, "audit internal/server/hub.go for races and say what you found",
      [], this.mintSeq(worker.id), false, "Local llama.cpp");
    for (const e of workerEvents()) applyEvent(workerItems, e);
    this.transcripts.set(worker.id, {
      session: worker,
      items: workerItems,
      usage: split({ prompt_tokens: 8100, completion_tokens: 900, n_ctx: 131072 }),
      todos: [],
      steers: [],
      status: "idle",
      mode: "execute",
      toolset: "full",
      draft: null,
    });

    const items: TranscriptItem[] = [];
    pushUser(items, "The SSE hub drops events when two tabs are open. Find out why.",
      [], this.mintSeq(first.id));
    for (const e of seededEvents()) applyEvent(items, e);
    for (const e of delegationEvents(worker.id)) applyEvent(items, e);
    pushUser(
      items,
      "subs is a plain map read under RLock and written under Lock, but publish " +
        "ranges it while a handler can delete from it. Two writers on one key is " +
        "the race, not the read.",
      [],
      this.mintSeq(first.id),
      false,
      "Studio box",
    );
    this.transcripts.set(first.id, {
      session: first,
      items,
      usage: split({ prompt_tokens: 39400, completion_tokens: 2600, n_ctx: 131072 }),
      todos: MOCK_TODOS.map((todo) => ({ ...todo })),
      steers: [],
      status: "idle",
      mode: "execute",
      toolset: "full",
      draft: null,
    });
    for (const s of [second, third]) {
      this.transcripts.set(s.id, {
        session: s,
        items: [],
        usage: { prompt_tokens: 0, completion_tokens: 0, n_ctx: this.ctxOf(s.model) },
        todos: [],
        steers: [],
        status: "idle",
        mode: "execute",
        toolset: "full",
      draft: null,
      });
    }
  }
}

// The launcher's side of a delegation: the row that started the agent, and
// what that agent sent back when it was done.
function delegationEvents(child: string): HarnessEvent[] {
  const call = nextId("t");
  const note = nextId("t");
  return [
    {
      type: "tool_call",
      id: call,
      name: Tool.Subagent,
      args: {
        agent: "Studio box",
        title: "Audit hub.go for races",
        task: "audit internal/server/hub.go for races and say what you found",
      },
    },
    { type: "tool_output", id: call, output: `started Studio box (${child})`, exit_code: null, truncated: false },
    { type: "child", session: child, status: "idle", callId: call, agent: "Studio box", title: "Audit hub.go for races" },
    { type: "tool_call", id: note, name: Tool.SendMessage, args: { to: child, text: sent } },
    { type: "tool_output", id: note, output: "sent, and it joins the turn already running", exit_code: null, truncated: false },
  ];
}

// What the search tool handed back, in the shape it writes: a numbered block
// a result, the address on a line of its own, and the passages under it.
const searched = [
  '3 results for "server sent events fan out one channel per client go".',
  "",
  "1. Using Server-Sent Events",
  "https://developer.mozilla.org/en-US/docs/Web/API/Server-sent_events/Using_server-sent_events",
  "published 2025-04-11T00:00:00.000Z",
  "",
  "A server-sent event is when a web page automatically gets updates from a " +
    "server. Unlike WebSockets, server-sent events are unidirectional: data " +
    "messages are delivered in one direction, from the server to the client.",
  "...",
  "Each connection is its own request, so a server holding several of them " +
    "holds several writers. Nothing in the protocol joins two connections, and " +
    "a server that keeps one queue for all of them delivers each message once.",
  "",
  "2. http package - net/http - Go Packages",
  "https://pkg.go.dev/net/http",
  "",
  "The Flusher interface is implemented by ResponseWriters that allow an " +
    "HTTP handler to flush buffered data to the client. The default " +
    "ResponseWriter implementation supports Flusher, but ResponseWriter " +
    "wrappers may not.",
  "",
  "3. Go by Example: Channel Synchronization",
  "https://gobyexample.com/channel-synchronization",
  "published 2019-08-02T00:00:00.000Z",
  "",
  "We can use channels to synchronize execution across goroutines. A receive " +
    "on an unbuffered channel blocks until a send is ready, which is what makes " +
    "a single reader the only reader.",
  "",
  "1 further result had no address and was dropped.",
].join("\n");

// Long enough that the row cuts it, so the expanded card is the only place the
// whole message is readable.
const sent =
  "Check hub.go and sse.go together rather than one at a time. The subscribe " +
  "path is the one that hands both tabs the same channel, so a fix that only " +
  "touches publish will read as correct and still drop events.";

// A subagent part way through, so the panel has a running step to draw.
function auditorEvents(): HarnessEvent[] {
  const done = nextId("t");
  const call = nextId("t");
  return [
    { type: "tool_call", id: done, name: Tool.Grep, args: { text: "func (s *Server)", name: "*.go" } },
    {
      type: "tool_output",
      id: done,
      output: "internal/server/routes.go: 31 matches\ninternal/server/sse.go: 4 matches",
      exit_code: null,
      truncated: false,
    },
    { type: "tool_call", id: call, name: Tool.Read, args: { path: "internal/server/routes.go" } },
  ];
}

// The subagent's own transcript, which is what opening the row shows.
function workerEvents(): HarnessEvent[] {
  const call = nextId("t");
  return [
    { type: "tool_call", id: call, name: Tool.Bash, args: { command: "go test -race ./internal/server/" } },
    {
      type: "tool_output",
      id: call,
      output: "WARNING: DATA RACE\nWrite at 0x00c0001a2010 by goroutine 34:\n  hub.go:88 Publish",
      exit_code: 1,
      truncated: false,
    },
    {
      type: "delta",
      text:
        "subs is a plain map read under RLock and written under Lock, but " +
        "publish ranges it while a handler can delete from it.",
    },
    { type: "done" },
  ];
}

/** Rough count for the mock's cost line, four characters to a token. */
function tokensIn(text: string): number {
  return Math.ceil(text.length / 4);
}

function chunks(text: string, parts: number): string[] {
  const size = Math.ceil(text.length / parts);
  const out: string[] = [];
  for (let i = 0; i < text.length; i += size) out.push(text.slice(i, i + size));
  return out;
}

function prefixOf(command: string): string {
  return command.split(/\s+/).slice(0, 2).join(" ");
}

function title(text: string): string {
  const clean = text.trim().replace(/\s+/g, " ");
  return clean.length > 38 ? clean.slice(0, 38) + "..." : clean || "New session";
}

// History for the seeded session: a thought, a tool call, an answered
// question, a compaction and an error, so every row style is on screen before
// anything is clicked.
function seededEvents(): HarnessEvent[] {
  const call = nextId("t");
  const search = nextId("t");
  const bg = nextId("t");
  return [
    {
      type: "reasoning",
      text:
        "Two tabs means two subscribers on one channel. If the hub writes to a " +
        "single channel only one reader wins, so the second tab misses events. " +
        "Check how the hub registers clients.",
    },
    {
      type: "tool_call",
      id: search,
      name: Tool.WebSearch,
      args: { query: "server sent events fan out one channel per client go" },
    },
    {
      type: "tool_output",
      id: search,
      output: searched,
      exit_code: null,
      truncated: false,
      meta: {
        provider: "exa",
        query: "server sent events fan out one channel per client go",
        mode: "excerpts",
        chars: 4000,
        dropped: 1,
        hits: [
          {
            title: "Using Server-Sent Events",
            url: "https://developer.mozilla.org/en-US/docs/Web/API/Server-sent_events/Using_server-sent_events",
            published: "2025-04-11T00:00:00.000Z",
          },
          {
            title: "http package - net/http - Go Packages",
            url: "https://pkg.go.dev/net/http",
            published: "",
          },
          {
            title: "Go by Example: Channel Synchronization",
            url: "https://gobyexample.com/channel-synchronization",
            published: "2019-08-02T00:00:00.000Z",
          },
        ],
      },
    },
    {
      type: "delta",
      text: "The hub keeps one channel per session, not one per client. Reading it.\n\n",
    },
    {
      type: "tool_call",
      id: call,
      name: Tool.Read,
      args: { path: "internal/server/sse.go", limit: 60 },
    },
    {
      type: "tool_output",
      id: call,
      output: [
        "  1  package server",
        "  2",
        "  3  type hub struct {",
        "  4      mu       sync.Mutex",
        "  5      channels map[string]chan Event",
        "  6  }",
        "  7",
        "  8  func (h *hub) subscribe(session string) chan Event {",
        "  9      h.mu.Lock()",
        " 10      defer h.mu.Unlock()",
        " 11      ch, ok := h.channels[session]",
        " 12      if !ok {",
        " 13          ch = make(chan Event, 64)",
        " 14          h.channels[session] = ch",
        " 15      }",
        " 16      return ch",
        "...",
      ].join("\n"),
      exit_code: 0,
      truncated: true,
    },
    {
      type: "tool_call",
      id: bg,
      name: Tool.Bash,
      args: { command: "go test -race ./...", background: true },
    },
    {
      type: "tool_output",
      id: bg,
      output: "Running in the background as p-1 (pid 4137). The tail is in the Processes panel.",
      exit_code: null,
      truncated: false,
      meta: {
        command: "go test -race ./...",
        process: "p-1",
        background: true,
        spill: "/Users/jay/.quecto-harness/spill/bash-p-1.txt",
      },
    },
    {
      type: "delta",
      text:
        "Confirmed. `subscribe` hands both tabs the same channel, so each " +
        "event goes to whichever tab reads first.\n\n" +
        "## Fix\n" +
        "- keep a set of subscribers per session\n" +
        "- fan out on publish and drop a slow reader instead of blocking\n" +
        "- close the channel when the last tab goes away",
    },
    {
      type: "tool_call",
      id: `${call}_edit`,
      name: Tool.Edit,
      args: {
        path: "internal/server/hub.go",
        old_string: "\tch := h.subs[session]\n\th.mu.RUnlock()\n\tch <- ev",
        new_string: "\tsubs := append([]chan agent.Event(nil), h.subs[session]...)",
      },
    },
    {
      type: "tool_output",
      id: `${call}_edit`,
      output: "edited internal/server/hub.go at line 43 (-3 +9)",
      exit_code: null,
      truncated: false,
    },
    {
      type: "tool_call",
      id: `${call}_ask`,
      name: Tool.AskUserQuestion,
      args: {
        questions: [
          {
            question: "Which tab should keep the channel when the last one closes?",
            options: [
              { label: "Close it", description: "The next tab opens a fresh one" },
              { label: "Keep it", description: "Events buffer until a tab comes back" },
            ],
          },
        ],
      },
    },
    {
      type: "tool_output",
      id: `${call}_ask`,
      output: "Close it",
      exit_code: null,
      truncated: false,
    },
    {
      type: "delta",
      text:
        "The hub now keeps a set of subscribers per session and fans each event out to all of them.\n\n" +
        "A slow reader is dropped instead of blocking the others, and the channel closes when the last tab goes away.\n\n" +
        "The race detector passes on the hub tests.",
    },
    { type: "done" },
    { type: "compacted", before: 98000, after: 6000, summary: MOCK_SUMMARY },
    { type: "error", message: "Stream closed by server: context canceled" },
  ];
}

// The annotation is what keeps this file out of a normal build. Constructing
// a class counts as a side effect, so without it the bundler keeps the whole
// module and its sample data even though nothing reaches the export.
export const mockApi: HarnessApi = /* @__PURE__ */ new MockApi();
