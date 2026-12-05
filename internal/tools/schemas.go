package tools

import (
	"encoding/json"
	"fmt"
	"slices"
	"strings"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/mcp"
	"github.com/jesdga95/quecto-harness/internal/prompts"
)

// schemas is built once, so a turn marshals the definitions rather than
// re-encoding them.
var schemas = buildSchemas()

// Offer says which tools belong in this turn's request, which of them the
// harness toolset offers at all, and which of those the session's mode lets run.
type Offer struct {
	Set config.Toolset
	// Custom names the tools of a custom set.
	Custom  []string
	Mode    config.WorkMode
	Ask     bool
	Agents  bool
	Message bool
	Search  bool
	// Schedule offers the schedule tool.
	Schedule bool
	// MCP are the tools MCP servers offer this turn, in the order sent. They
	// follow the built-in tools, in the full and custom toolsets.
	MCP []mcp.Offered
}

// MCPTool finds an MCP tool this turn offers by the name it is sent under.
func (o Offer) MCPTool(name string) (mcp.Offered, bool) {
	for _, t := range o.MCP {
		if t.Wire == name {
			return t, true
		}
	}
	return mcp.Offered{}, false
}

// MCPServers names the servers whose tools this turn offers, each once, in
// the order sent.
func (o Offer) MCPServers() []string {
	var out []string
	for _, t := range o.MCP {
		if len(out) == 0 || out[len(out)-1] != t.Server {
			out = append(out, t.Server)
		}
	}
	return out
}

// Knows reports whether a tool is one the harness has or one an MCP server
// offers this turn.
func (o Offer) Knows(name string) bool {
	if _, ok := o.MCPTool(name); ok {
		return true
	}
	return Known(name)
}

// modeTools is the fixed list each mode may run. Plan holds no tool that
// writes a file, and write_plan and exit_plan_mode run in plan mode alone.
// Every mode sends the same tools, so a mode switch leaves the head of the
// prompt as it was; a call outside the mode's list is answered, not run.
var modeTools = map[config.WorkMode][]string{
	config.WorkPlan: {"read", "read_image", "grep", "web_search", "ask_user_question",
		"subagent", "send_message", "write_plan", "exit_plan_mode", "bash", "processes"},
	config.WorkExecute: {"read", "read_image", "grep", "web_search", "write", "edit",
		"remember", "schedule", "todo_write", "ask_user_question", "subagent", "send_message", "bash", "processes"},
}

// setTools is the fixed list each harness toolset offers. A set outside it is
// a call that is answered rather than run, whatever the mode.
var setTools = map[config.Toolset][]string{
	config.ToolsetFull: {"read", "read_image", "grep", "web_search", "write", "edit", "remember", "schedule", "todo_write",
		"ask_user_question", "write_plan", "exit_plan_mode", "subagent", "send_message", "bash", "processes"},
	config.ToolsetMinimal:  {"read", "write", "edit", "bash", "processes"},
	config.ToolsetReadOnly: {"read", "read_image", "grep", "web_search", "ask_user_question"},
}

// linked are tools that only work together.
var linked = [][]string{{"bash", "processes"}, {"write_plan", "exit_plan_mode"}, {"subagent", "send_message"}}

// Linked lists the groups of tools a toolset takes or leaves together.
func Linked() [][]string { return linked }

// Pick orders a custom selection as the tools are sent, adds the partners of
// linked ones and reports the first name that is not a tool.
func Pick(names []string) ([]string, error) {
	want := map[string]bool{}
	for _, n := range names {
		if !Known(n) {
			return nil, fmt.Errorf("No tool is named %q", n)
		}
		want[n] = true
	}
	for _, group := range linked {
		if slices.ContainsFunc(group, func(n string) bool { return want[n] }) {
			for _, n := range group {
				want[n] = true
			}
		}
	}
	out := []string{}
	for _, t := range schemas {
		if want[t.Function.Name] {
			out = append(out, t.Function.Name)
		}
	}
	return out, nil
}

// Schemas returns the tool definitions in the order the model sees them,
// without the ones this turn does not offer. MCP tools come last, each
// schema as its server listed it.
func Schemas(o Offer) []llm.Tool {
	out := make([]llm.Tool, 0, len(schemas)+len(o.MCP))
	for _, t := range schemas {
		if o.Sends(t.Function.Name) {
			out = append(out, t)
		}
	}
	if !o.InSet(mcp.WirePrefix) {
		return out
	}
	for _, t := range o.MCP {
		out = append(out, llm.Tool{Type: "function", Function: llm.FunctionSpec{
			Name: t.Wire, Description: t.Description, Parameters: t.Schema,
		}})
	}
	return out
}

// Names lists the built-in tools Schemas returns, in the same order. MCP
// tools are named by their servers instead.
func Names(o Offer) []string {
	var out []string
	for _, t := range schemas {
		if o.Sends(t.Function.Name) {
			out = append(out, t.Function.Name)
		}
	}
	return out
}

// AllCount is the number of tools the harness knows, which is the ceiling a
// turn's list can reach. A list short of it means the rules or the history
// may name a tool the model cannot reach.
func AllCount() int { return len(schemas) }

// Known reports whether a tool of that name exists in any mode.
func Known(name string) bool {
	for _, t := range schemas {
		if t.Function.Name == name {
			return true
		}
	}
	return false
}

// InMode reports whether the offer's mode runs a tool, whatever the session is
// offered. A call to a tool outside it is answered and not run. Plan mode runs
// an MCP tool only when the user marked its server read only.
func (o Offer) InMode(name string) bool {
	if mcp.IsWire(name) {
		if o.Mode != config.WorkPlan {
			return true
		}
		t, ok := o.MCPTool(name)
		return ok && t.ReadOnly
	}
	for _, n := range modeTools[o.Mode] {
		if n == name {
			return true
		}
	}
	return false
}

// InSet reports whether a toolset offers a tool at all, whatever the mode. A
// set that withholds a tool keeps it out of the request. custom is read for the
// custom set only. An empty set stands at full, since a caller that leaves it
// unset gets the harness's default.
func InSet(set config.Toolset, custom []string, name string) bool {
	if set == "" {
		set = config.ToolsetFull
	}
	if mcp.IsWire(name) {
		return set == config.ToolsetFull || set == config.ToolsetCustom
	}
	if set == config.ToolsetCustom {
		return slices.Contains(custom, name)
	}
	return slices.Contains(setTools[set], name)
}

func (o Offer) InSet(name string) bool { return InSet(o.Set, o.Custom, name) }

// Sends reports whether a tool is in this turn's request, which depends on
// what the harness offers and what the session is offered, and not on its mode.
func (o Offer) Sends(name string) bool {
	if !o.InSet(name) {
		return false
	}
	switch name {
	case "remember", "ask_user_question", "write_plan", "exit_plan_mode":
		return o.Ask
	case "subagent":
		return o.Agents
	case "send_message":
		return o.Message
	case "web_search":
		return o.Search
	case "schedule":
		return o.Schedule
	}
	return true
}

func buildSchemas() []llm.Tool {
	return []llm.Tool{
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "read",
			Description: prompts.ToolRead(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"path":   map[string]any{"type": "string", "description": "Path relative to the project root."},
					"offset": map[string]any{"type": "integer", "description": "First line to return, 1-based.", "minimum": 1},
					"limit":  map[string]any{"type": "integer", "description": "Number of lines to return. Default 400.", "minimum": 1},
				},
				"required":             []string{"path"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "read_image",
			Description: prompts.ToolReadImage(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"path": map[string]any{"type": "string", "description": "Path relative to the project root."},
				},
				"required":             []string{"path"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "grep",
			Description: prompts.ToolGrep(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"text": map[string]any{"type": "string", "description": "Text or regular expression to look for inside files."},
					"name": map[string]any{"type": "string", "description": "File name pattern, such as *.go. Matched against the name, not the folders above it."},
					"path": map[string]any{"type": "string", "description": "Folder or file to search, relative to the project root. Default the whole project."},
				},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "web_search",
			Description: prompts.ToolWebSearch(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"query":   map[string]any{"type": "string", "description": "What to search for, a sentence or a set of terms."},
					"results": map[string]any{"type": "integer", "description": "How many results to return. Fewer carry more of each page.", "minimum": 1},
					"full":    map[string]any{"type": "boolean", "description": "The page from the top instead of the parts that answer the query. Default false."},
					"since":   map[string]any{"type": "string", "description": "Only pages published on or after this date, YYYY-MM-DD."},
				},
				"required":             []string{"query"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "write",
			Description: prompts.ToolWrite(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": ordered{
					{"path", map[string]any{"type": "string", "description": "Path relative to the project root."}},
					{"content", map[string]any{"type": "string", "description": "The full file contents."}},
				},
				"required":             []string{"path", "content"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "edit",
			Description: prompts.ToolEdit(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": ordered{
					{"path", map[string]any{"type": "string", "description": "Path relative to the project root."}},
					{"edits", map[string]any{
						"type":        "array",
						"description": "The replacements, applied in order.",
						"items": map[string]any{
							"type": "object",
							"properties": ordered{
								{"old_string", map[string]any{"type": "string", "description": "The exact text to replace. It must appear once unless replace_all is set."}},
								{"new_string", map[string]any{"type": "string", "description": "What to put in its place. Empty deletes the text."}},
								{"replace_all", map[string]any{"type": "boolean", "description": "Replace every occurrence rather than exactly one."}},
							},
							"required":             []string{"old_string", "new_string"},
							"additionalProperties": false,
						},
					}},
				},
				"required":             []string{"path", "edits"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "remember",
			Description: prompts.ToolRemember(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"note":    map[string]any{"type": "string", "description": "The note, on one line."},
					"forget":  map[string]any{"type": "boolean"},
					"replace": map[string]any{"type": "string"},
				},
				"required":             []string{"note"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "schedule",
			Description: prompts.ToolSchedule(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"name":     map[string]any{"type": "string"},
					"prompt":   map[string]any{"type": "string"},
					"repeat":   map[string]any{"type": "string", "enum": []string{"daily", "weekdays", "weekly", "once"}},
					"time":     map[string]any{"type": "string"},
					"day":      map[string]any{"type": "string"},
					"date":     map[string]any{"type": "string"},
					"mode":     map[string]any{"type": "string", "enum": []string{"ask", "allowlist", "full"}},
					"catch_up": map[string]any{"type": "boolean"},
				},
				"required":             []string{"name", "prompt", "repeat", "time"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "todo_write",
			Description: prompts.ToolTodoWrite(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"todos": map[string]any{
						"type":        "array",
						"description": "The whole plan, in order. It replaces the plan that was there.",
						"items": map[string]any{
							"type": "object",
							"properties": map[string]any{
								"content": map[string]any{"type": "string", "description": "What the step is, in a few words."},
								"status":  map[string]any{"type": "string", "enum": []string{"pending", "in_progress", "completed"}, "description": "Where the step stands."},
							},
							"required":             []string{"content", "status"},
							"additionalProperties": false,
						},
					},
				},
				"required":             []string{"todos"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "ask_user_question",
			Description: prompts.ToolAskUserQuestion(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"questions": map[string]any{
						"type":        "array",
						"description": "One question, or several independent ones together so they are answered as a set.",
						"minItems":    1,
						"maxItems":    5,
						"items": map[string]any{
							"type": "object",
							"properties": map[string]any{
								"question": map[string]any{"type": "string", "description": "What is being asked, in one sentence."},
								"options": map[string]any{
									"type":        "array",
									"description": "The answers to choose from, two to four of them.",
									"minItems":    2,
									"maxItems":    4,
									"items": map[string]any{
										"type": "object",
										"properties": map[string]any{
											"label":       map[string]any{"type": "string", "description": "The answer, in a few words."},
											"description": map[string]any{"type": "string", "description": "What choosing it means. Optional."},
										},
										"required":             []string{"label"},
										"additionalProperties": false,
									},
								},
								"multi_select": map[string]any{"type": "boolean", "description": "Allow more than one option to be chosen. Default false."},
							},
							"required":             []string{"question", "options"},
							"additionalProperties": false,
						},
					},
				},
				"required":             []string{"questions"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "write_plan",
			Description: prompts.ToolWritePlan(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"title":      map[string]any{"type": "string", "description": "The change, in a few words."},
					"goal":       map[string]any{"type": "string", "description": "What the change is for, the approach taken and the one not taken."},
					"code":       map[string]any{"type": "array", "description": "Each file to change, with the functions or sections in it and what changes there.", "items": map[string]any{"type": "string"}},
					"tests":      map[string]any{"type": "array", "description": "Each unit test to add or change, and what it asserts.", "items": map[string]any{"type": "string"}},
					"validation": map[string]any{"type": "array", "description": "The commands to run and what to check by hand or against a running instance.", "items": map[string]any{"type": "string"}},
					"migration":  map[string]any{"type": "string", "description": "Stored data, config or API shapes that change and how, or None."},
					"risks":      map[string]any{"type": "array", "description": "What could break: callers, behaviour a user sees, performance.", "items": map[string]any{"type": "string"}},
					"steps":      map[string]any{"type": "array", "description": "The work in order, one line each, naming its files.", "items": map[string]any{"type": "string"}},
					"execution": map[string]any{
						"type":        "array",
						"description": "Who does what, one entry for each agent. Agent 0 is you.",
						"items": map[string]any{
							"type": "object",
							"properties": ordered{
								{"agent", map[string]any{"type": "integer", "minimum": 0, "description": "The agent's number. 0 is the agent that plans."}},
								{"label", map[string]any{"type": "string", "description": "Two to four words naming the agent's work, shown as the title of its entry."}},
								{"goal", map[string]any{"type": "string", "description": "What the agent does, naming the files it writes."}},
							},
							"required":             []string{"agent", "label", "goal"},
							"additionalProperties": false,
						},
					},
					"open":    map[string]any{"type": "array", "description": "What is still undecided. Empty when nothing is.", "items": map[string]any{"type": "string"}},
					"preview": map[string]any{"type": "string", "description": "Optional. One self-contained HTML page, with inline CSS and no external requests, showing how the change will look. It is drawn in a 16:9 frame about 460 px by 260 px."},
				},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "exit_plan_mode",
			Description: prompts.ToolExitPlanMode(),
			Parameters: mustSchema(map[string]any{
				"type":                 "object",
				"properties":           map[string]any{},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "subagent",
			Description: prompts.ToolSubagent(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"agent": map[string]any{"type": "string", "description": "Required. The name of one of the listed agents, spelled exactly."},
					"title": map[string]any{"type": "string", "description": "The task in a few words, in sentence case. The run is listed under it."},
					"task":  map[string]any{"type": "string", "description": "The whole brief. That agent sees none of this conversation."},
					"wait":  map[string]any{"type": "boolean", "description": "True waits for the result. False starts the agent and carries on, and the result arrives later as a message. Left out, the harness's setting decides."},
				},
				"required":             []string{"agent", "title", "task"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "send_message",
			Description: prompts.ToolSendMessage(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"to":   map[string]any{"type": "string", "description": "The handle subagent answered with, or parent."},
					"text": map[string]any{"type": "string", "description": "The message."},
				},
				"required":             []string{"to", "text"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "bash",
			Description: prompts.ToolBash(),
			Parameters: mustSchema(map[string]any{
				"type": "object",
				"properties": map[string]any{
					"command":     map[string]any{"type": "string", "description": "The command line to run."},
					"description": map[string]any{"type": "string", "description": "A few words saying what the command does, in plain language."},
					"timeout_s":   map[string]any{"type": "integer", "description": "Seconds before the command is killed. Default 120.", "minimum": 1},
					"background":  map[string]any{"type": "boolean", "description": "Start the command and return at once, with no deadline. Default false."},
				},
				"required":             []string{"command"},
				"additionalProperties": false,
			}),
		}},
		{Type: "function", Function: llm.FunctionSpec{
			Name:        "processes",
			Description: prompts.ToolProcesses(),
			Parameters: mustSchema(map[string]any{
				"type":                 "object",
				"properties":           map[string]any{},
				"additionalProperties": false,
			}),
		}},
	}
}

// ordered is a JSON object that keeps its keys in the order written, where a
// map would sort them. A model writes arguments in the order the schema lists
// them, and a path listed before the content is what lets the reader place a
// file while it is still being written.
type ordered []struct {
	key   string
	value any
}

func (o ordered) MarshalJSON() ([]byte, error) {
	buf := []byte{'{'}
	for i, f := range o {
		if i > 0 {
			buf = append(buf, ',')
		}
		k, err := json.Marshal(f.key)
		if err != nil {
			return nil, err
		}
		v, err := json.Marshal(f.value)
		if err != nil {
			return nil, err
		}
		buf = append(append(append(buf, k...), ':'), v...)
	}
	return append(buf, '}'), nil
}

func mustSchema(v map[string]any) json.RawMessage {
	b, err := json.Marshal(v)
	if err != nil {
		panic("tools: build schema: " + err.Error())
	}
	return b
}

// RememberArgs is what a remember call says.
type RememberArgs struct {
	Note    string `json:"note"`
	Forget  bool   `json:"forget"`
	Replace string `json:"replace"`
}

// HasReplacement reports whether the call names a saved note to replace.
func (a RememberArgs) HasReplacement() bool {
	return strings.TrimSpace(a.Replace) != ""
}

// ScheduleArgs is the routine a schedule call proposes.
type ScheduleArgs struct {
	Name    string `json:"name"`
	Prompt  string `json:"prompt"`
	Repeat  string `json:"repeat"`
	Time    string `json:"time"`
	Day     string `json:"day"`
	Date    string `json:"date"`
	Mode    string `json:"mode"`
	CatchUp *bool  `json:"catch_up"`
}
