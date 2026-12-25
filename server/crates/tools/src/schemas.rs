//! What a turn sends the model about its tools, and which of them it may run.

use config::{Toolset, WorkMode};
use gostd::{Raw, quote};
use llm::Tool;
use mcp_types::{Offered, WIRE_PREFIX, is_wire};
use serde_json::value::RawValue;
use std::sync::LazyLock;

args! {
    /// What a remember call says.
    pub struct RememberArgs("tools.RememberArgs") {
        pub note: String => "note",
        pub forget: bool => "forget",
    }

    /// The routine a schedule call proposes.
    pub struct ScheduleArgs("tools.ScheduleArgs") {
        pub name: String => "name",
        pub prompt: String => "prompt",
        pub repeat: String => "repeat",
        pub time: String => "time",
        pub day: String => "day",
        pub date: String => "date",
        pub mode: String => "mode",
        pub catch_up: Option<bool> => "catch_up",
    }
}

/// Which tools belong in a turn's request, which of them the toolset offers at
/// all, and which of those the session's mode lets run.
#[derive(Debug, Clone, Default)]
pub struct Offer {
    pub set: Toolset,
    /// The tools of a custom set.
    pub custom: Vec<String>,
    pub mode: WorkMode,
    pub ask: bool,
    pub agents: bool,
    pub message: bool,
    pub search: bool,
    pub schedule: bool,
    /// The tools MCP servers offer this turn, in the order sent. They follow the
    /// built-in tools, in the full and custom toolsets.
    pub mcp: Vec<Offered>,
}

/// What each mode may run. Plan holds no tool that writes a file, and write_plan
/// and exit_plan_mode run in plan mode alone. Every mode sends the same tools, so
/// a mode switch leaves the head of the prompt as it was.
const PLAN_TOOLS: &[&str] = &[
    "read",
    "read_image",
    "grep",
    "web_search",
    "ask_user_question",
    "subagent",
    "send_message",
    "write_plan",
    "exit_plan_mode",
    "bash",
    "processes",
];
const EXECUTE_TOOLS: &[&str] = &[
    "read",
    "read_image",
    "grep",
    "web_search",
    "write",
    "edit",
    "remember",
    "schedule",
    "todo_write",
    "ask_user_question",
    "subagent",
    "send_message",
    "bash",
    "processes",
];

const MINIMAL_SET: &[&str] = &["read", "write", "edit", "bash", "processes"];
const READ_ONLY_SET: &[&str] = &[
    "read",
    "read_image",
    "grep",
    "web_search",
    "ask_user_question",
];

/// Groups of tools a toolset takes or leaves together.
pub fn linked() -> &'static [&'static [&'static str]] {
    &[
        &["bash", "processes"],
        &["write_plan", "exit_plan_mode"],
        &["subagent", "send_message"],
    ]
}

impl Offer {
    /// An MCP tool this turn offers, by the name it is sent under.
    pub fn mcp_tool(&self, name: &str) -> Option<&Offered> {
        self.mcp.iter().find(|t| t.wire == name)
    }

    /// The servers whose tools this turn offers, each once, in the order sent.
    pub fn mcp_servers(&self) -> Vec<String> {
        let mut out: Vec<String> = self.mcp.iter().map(|t| t.server.clone()).collect();
        out.dedup();
        out
    }

    /// Whether a tool is one the harness has or one an MCP server offers.
    pub fn knows(&self, name: &str) -> bool {
        self.mcp_tool(name).is_some() || known(name)
    }

    /// Whether the mode runs a tool, whatever the session is offered. Plan mode
    /// runs an MCP tool only when the user marked its server read only.
    pub fn in_mode(&self, name: &str) -> bool {
        if is_wire(name) {
            return self.mode != WorkMode::Plan || self.mcp_tool(name).is_some_and(|t| t.read_only);
        }
        match self.mode {
            WorkMode::Plan => PLAN_TOOLS.contains(&name),
            WorkMode::Execute => EXECUTE_TOOLS.contains(&name),
            WorkMode::Other(_) => false,
        }
    }

    pub fn in_set(&self, name: &str) -> bool {
        in_set(&self.set, &self.custom, name)
    }

    /// Whether a tool is in this turn's request. That does not depend on the
    /// mode.
    pub fn sends(&self, name: &str) -> bool {
        self.in_set(name)
            && match name {
                "remember" | "ask_user_question" | "write_plan" | "exit_plan_mode" => self.ask,
                "subagent" => self.agents,
                "send_message" => self.message,
                "web_search" => self.search,
                "schedule" => self.schedule,
                _ => true,
            }
    }
}

/// Whether a toolset offers a tool at all, whatever the mode. The custom list is
/// read for the custom set only, and an empty set stands at full.
pub fn in_set(set: &Toolset, custom: &[String], name: &str) -> bool {
    let full = match set {
        Toolset::Other(other) => other.is_empty(),
        set => *set == Toolset::Full,
    };
    if is_wire(name) {
        return full || *set == Toolset::Custom;
    }
    match set {
        _ if full => known(name),
        Toolset::Custom => custom.iter().any(|c| c == name),
        Toolset::Minimal => MINIMAL_SET.contains(&name),
        Toolset::ReadOnly => READ_ONLY_SET.contains(&name),
        _ => false,
    }
}

/// Orders a custom selection as the tools are sent and adds the partners of
/// linked ones. The error names the first that is not a tool.
pub fn pick(wanted: &[String]) -> Result<Vec<String>, String> {
    if let Some(unknown) = wanted.iter().find(|n| !known(n)) {
        return Err(format!("No tool is named {}", quote(unknown)));
    }
    let wants = |name: &str| wanted.iter().any(|w| w == name);
    let picked = |name: &str| {
        wants(name)
            || linked()
                .iter()
                .any(|g| g.contains(&name) && g.iter().any(|n| wants(n)))
    };
    let names = BUILT_IN.iter().map(|(name, ..)| *name);
    Ok(names
        .filter(|name| picked(name))
        .map(str::to_owned)
        .collect())
}

/// The definitions a turn sends, in the order the model sees them. MCP tools come
/// last, each schema as its server listed it.
pub fn schemas(offer: &Offer) -> Vec<Tool> {
    let built_in = TOOLS
        .iter()
        .filter(|t| offer.sends(&t.function.name))
        .cloned();
    let mcp = offer
        .mcp
        .iter()
        .filter(|_| offer.in_set(WIRE_PREFIX))
        .map(|t| {
            Tool::function(
                t.wire.clone(),
                t.description.clone(),
                Raw(Some(t.schema.clone())),
            )
        });
    built_in.chain(mcp).collect()
}

/// The built-in tools `schemas` returns, in the same order.
pub fn names(offer: &Offer) -> Vec<&'static str> {
    BUILT_IN
        .iter()
        .map(|(name, ..)| *name)
        .filter(|name| offer.sends(name))
        .collect()
}

/// How many tools the harness has. A turn's list short of it means the rules or
/// the history may name a tool the model cannot reach.
pub fn all_count() -> usize {
    BUILT_IN.len()
}

/// Whether the harness has a tool of that name in any mode.
pub fn known(name: &str) -> bool {
    BUILT_IN.iter().any(|(n, ..)| *n == name)
}

static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    let tool = |(name, description, schema): &BuiltIn| {
        let schema = RawValue::from_string((*schema).to_owned())
            .and_then(|raw| gojson::to_string(&raw))
            .and_then(RawValue::from_string)
            .unwrap_or_else(|e| panic!("the schema of {name} is not JSON: {e}"));
        Tool::function(*name, description(), Raw::from(schema))
    };
    BUILT_IN.iter().map(tool).collect()
});

/// A name, what gives its description, and its parameters.
type BuiltIn = (&'static str, fn() -> &'static str, &'static str);

/// Every tool with its description and its parameters, in the order sent. The
/// key order is part of what a model reads: one that lists a path before the
/// content is what lets a file be placed while it is still being written.
#[rustfmt::skip]
const BUILT_IN: &[BuiltIn] = &[
    (
        "read",
        prompts::tool_read,
        r##"{
  "additionalProperties": false,
  "properties": {
    "limit": {"description": "Number of lines to return. Default 400.", "minimum": 1, "type": "integer"},
    "offset": {"description": "First line to return, 1-based.", "minimum": 1, "type": "integer"},
    "path": {"description": "Path relative to the project root.", "type": "string"}
  },
  "required": ["path"],
  "type": "object"
}"##,
    ),
    (
        "read_image",
        prompts::tool_read_image,
        r##"{
  "additionalProperties": false,
  "properties": {"path": {"description": "Path relative to the project root.", "type": "string"}},
  "required": ["path"],
  "type": "object"
}"##,
    ),
    (
        "grep",
        prompts::tool_grep,
        r##"{
  "additionalProperties": false,
  "properties": {
    "name": {
      "description": "File name pattern, such as *.go. Matched against the name, not the folders above it.",
      "type": "string"
    },
    "path": {
      "description": "Folder or file to search, relative to the project root. Default the whole project.",
      "type": "string"
    },
    "text": {"description": "Text or regular expression to look for inside files.", "type": "string"}
  },
  "type": "object"
}"##,
    ),
    (
        "web_search",
        prompts::tool_web_search,
        r##"{
  "additionalProperties": false,
  "properties": {
    "full": {
      "description": "The page from the top instead of the parts that answer the query. Default false.",
      "type": "boolean"
    },
    "query": {"description": "What to search for, a sentence or a set of terms.", "type": "string"},
    "results": {
      "description": "How many results to return. Fewer carry more of each page.",
      "minimum": 1,
      "type": "integer"
    },
    "since": {"description": "Only pages published on or after this date, YYYY-MM-DD.", "type": "string"}
  },
  "required": ["query"],
  "type": "object"
}"##,
    ),
    (
        "write",
        prompts::tool_write,
        r##"{
  "additionalProperties": false,
  "properties": {
    "path": {"description": "Path relative to the project root.", "type": "string"},
    "content": {"description": "The full file contents.", "type": "string"}
  },
  "required": ["path", "content"],
  "type": "object"
}"##,
    ),
    (
        "edit",
        prompts::tool_edit,
        r##"{
  "additionalProperties": false,
  "properties": {
    "path": {"description": "Path relative to the project root.", "type": "string"},
    "edits": {
      "description": "The replacements, applied in order.",
      "items": {
        "additionalProperties": false,
        "properties": {
          "old_string": {
            "description": "The exact text to replace. It must appear once unless replace_all is set.",
            "type": "string"
          },
          "new_string": {"description": "What to put in its place. Empty deletes the text.", "type": "string"},
          "replace_all": {"description": "Replace every occurrence rather than exactly one.", "type": "boolean"}
        },
        "required": ["old_string", "new_string"],
        "type": "object"
      },
      "type": "array"
    }
  },
  "required": ["path", "edits"],
  "type": "object"
}"##,
    ),
    (
        "remember",
        prompts::tool_remember,
        r##"{
  "additionalProperties": false,
  "properties": {
    "forget": {"type": "boolean"},
    "note": {"description": "The note, on one line.", "type": "string"}
  },
  "required": ["note"],
  "type": "object"
}"##,
    ),
    (
        "schedule",
        prompts::tool_schedule,
        r##"{
  "additionalProperties": false,
  "properties": {
    "catch_up": {"type": "boolean"},
    "date": {"type": "string"},
    "day": {"type": "string"},
    "mode": {"enum": ["ask", "allowlist", "full"], "type": "string"},
    "name": {"type": "string"},
    "prompt": {"type": "string"},
    "repeat": {"enum": ["daily", "weekdays", "weekly", "once"], "type": "string"},
    "time": {"type": "string"}
  },
  "required": ["name", "prompt", "repeat", "time"],
  "type": "object"
}"##,
    ),
    (
        "todo_write",
        prompts::tool_todo_write,
        r##"{
  "additionalProperties": false,
  "properties": {
    "todos": {
      "description": "The whole plan, in order. It replaces the plan that was there.",
      "items": {
        "additionalProperties": false,
        "properties": {
          "content": {"description": "What the step is, in a few words.", "type": "string"},
          "status": {
            "description": "Where the step stands.",
            "enum": ["pending", "in_progress", "completed"],
            "type": "string"
          }
        },
        "required": ["content", "status"],
        "type": "object"
      },
      "type": "array"
    }
  },
  "required": ["todos"],
  "type": "object"
}"##,
    ),
    (
        "ask_user_question",
        prompts::tool_ask_user_question,
        r##"{
  "additionalProperties": false,
  "properties": {
    "questions": {
      "description": "One question, or several independent ones together so they are answered as a set.",
      "items": {
        "additionalProperties": false,
        "properties": {
          "multi_select": {
            "description": "Allow more than one option to be chosen. Default false.",
            "type": "boolean"
          },
          "options": {
            "description": "The answers to choose from, two to four of them.",
            "items": {
              "additionalProperties": false,
              "properties": {
                "description": {"description": "What choosing it means. Optional.", "type": "string"},
                "label": {"description": "The answer, in a few words.", "type": "string"}
              },
              "required": ["label"],
              "type": "object"
            },
            "maxItems": 4,
            "minItems": 2,
            "type": "array"
          },
          "question": {"description": "What is being asked, in one sentence.", "type": "string"}
        },
        "required": ["question", "options"],
        "type": "object"
      },
      "maxItems": 5,
      "minItems": 1,
      "type": "array"
    }
  },
  "required": ["questions"],
  "type": "object"
}"##,
    ),
    (
        "write_plan",
        prompts::tool_write_plan,
        r##"{
  "additionalProperties": false,
  "properties": {
    "code": {
      "description": "Each file to change, with the functions or sections in it and what changes there.",
      "items": {"type": "string"},
      "type": "array"
    },
    "execution": {
      "description": "Who does what, one entry for each agent. Agent 0 is you.",
      "items": {
        "additionalProperties": false,
        "properties": {
          "agent": {
            "description": "The agent's number. 0 is the agent that plans.",
            "minimum": 0,
            "type": "integer"
          },
          "label": {
            "description": "Two to four words naming the agent's work, shown as the title of its entry.",
            "type": "string"
          },
          "goal": {"description": "What the agent does, naming the files it writes.", "type": "string"}
        },
        "required": ["agent", "label", "goal"],
        "type": "object"
      },
      "type": "array"
    },
    "goal": {
      "description": "What the change is for, the approach taken and the one not taken.",
      "type": "string"
    },
    "migration": {
      "description": "Stored data, config or API shapes that change and how, or None.",
      "type": "string"
    },
    "open": {
      "description": "What is still undecided. Empty when nothing is.",
      "items": {"type": "string"},
      "type": "array"
    },
    "preview": {
      "description": "Optional. One self-contained HTML page, with inline CSS and no external requests, showing how the change will look. It is drawn in a 16:9 frame about 460 px by 260 px.",
      "type": "string"
    },
    "risks": {
      "description": "What could break: callers, behaviour a user sees, performance.",
      "items": {"type": "string"},
      "type": "array"
    },
    "steps": {
      "description": "The work in order, one line each, naming its files.",
      "items": {"type": "string"},
      "type": "array"
    },
    "tests": {
      "description": "Each unit test to add or change, and what it asserts.",
      "items": {"type": "string"},
      "type": "array"
    },
    "title": {"description": "The change, in a few words.", "type": "string"},
    "validation": {
      "description": "The commands to run and what to check by hand or against a running instance.",
      "items": {"type": "string"},
      "type": "array"
    }
  },
  "type": "object"
}"##,
    ),
    (
        "exit_plan_mode",
        prompts::tool_exit_plan_mode,
        r##"{"additionalProperties": false, "properties": {}, "type": "object"}"##,
    ),
    (
        "subagent",
        prompts::tool_subagent,
        r##"{
  "additionalProperties": false,
  "properties": {
    "agent": {
      "description": "Required. The name of one of the listed agents, spelled exactly.",
      "type": "string"
    },
    "task": {"description": "The whole brief. That agent sees none of this conversation.", "type": "string"},
    "title": {
      "description": "The task in a few words, in sentence case. The run is listed under it.",
      "type": "string"
    },
    "wait": {
      "description": "True waits for the result. False starts the agent and carries on, and the result arrives later as a message. Left out, the harness's setting decides.",
      "type": "boolean"
    }
  },
  "required": ["agent", "title", "task"],
  "type": "object"
}"##,
    ),
    (
        "send_message",
        prompts::tool_send_message,
        r##"{
  "additionalProperties": false,
  "properties": {
    "text": {"description": "The message.", "type": "string"},
    "to": {"description": "The handle subagent answered with, or parent.", "type": "string"}
  },
  "required": ["to", "text"],
  "type": "object"
}"##,
    ),
    (
        "bash",
        prompts::tool_bash,
        r##"{
  "additionalProperties": false,
  "properties": {
    "background": {
      "description": "Start the command and return at once, with no deadline. Default false.",
      "type": "boolean"
    },
    "command": {"description": "The command line to run.", "type": "string"},
    "description": {
      "description": "A few words saying what the command does, in plain language.",
      "type": "string"
    },
    "timeout_s": {
      "description": "Seconds before the command is killed. Default 120.",
      "minimum": 1,
      "type": "integer"
    }
  },
  "required": ["command"],
  "type": "object"
}"##,
    ),
    (
        "processes",
        prompts::tool_processes,
        r##"{"additionalProperties": false, "properties": {}, "type": "object"}"##,
    ),
];
