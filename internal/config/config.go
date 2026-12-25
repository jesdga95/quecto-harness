package config

import (
	"crypto/rand"
	"encoding/base32"
	"net"
	"net/url"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/search"
)

// File mirrors config.json. A nil field is absent and takes the default,
// which is why every scalar is a pointer.
type File struct {
	Listen *string `json:"listen,omitempty"`
	// Agents and Projects have no omitempty: a saved file names every field, so
	// a reader never has to know which default was in force.
	Agents           []FileAgent `json:"agents"`
	Agent            *string     `json:"agent,omitempty"`
	Permissions      *string     `json:"permissions,omitempty"`
	Toolset          *string     `json:"toolset,omitempty"`
	Tools            []string    `json:"tools,omitempty"`
	CompactAt        *float64    `json:"compact_at,omitempty"`
	Shell            *string     `json:"shell,omitempty"`
	CommandTimeoutS  *int        `json:"command_timeout_s,omitempty"`
	BackgroundAfterS *int        `json:"background_after_s,omitempty"`
	OutputLimitBytes *int        `json:"output_limit_bytes,omitempty"`
	MaxToolCalls     *int        `json:"max_tool_calls,omitempty"`
	SubagentWait     *bool       `json:"subagent_wait,omitempty"`
	Search           *FileSearch `json:"search,omitempty"`
	Projects         []string    `json:"projects"`
}

// FileAgent mirrors one entry of the agents array.
type FileAgent struct {
	ID                *string  `json:"id,omitempty"`
	Name              *string  `json:"name,omitempty"`
	Enabled           *bool    `json:"enabled,omitempty"`
	Calls             []string `json:"calls,omitempty"`
	URL               *string  `json:"url,omitempty"`
	Key               *string  `json:"key,omitempty"`
	Protocol          *string  `json:"protocol,omitempty"`
	Model             *string  `json:"model,omitempty"`
	Effort            *string  `json:"effort,omitempty"`
	PreserveReasoning *bool    `json:"preserve_reasoning,omitempty"`
	Temperature       *float64 `json:"temperature,omitempty"`
	TopP              *float64 `json:"top_p,omitempty"`
	TopK              *int     `json:"top_k,omitempty"`
	RepeatPenalty     *float64 `json:"repeat_penalty,omitempty"`
	MaxTokens         *int     `json:"max_tokens,omitempty"`
	MaxContext        *int     `json:"max_context,omitempty"`
	Seed              *int     `json:"seed,omitempty"`
	Concurrency       *int     `json:"concurrency,omitempty"`
	Description       *string  `json:"description,omitempty"`
	Instructions      *string  `json:"instructions,omitempty"`
}

// FileSearch mirrors the search block.
type FileSearch struct {
	Provider *string `json:"provider,omitempty"`
	Paused   *bool   `json:"paused,omitempty"`
	MaxHits  *int    `json:"max_hits,omitempty"`
	MaxChars *int    `json:"max_chars,omitempty"`
	TimeoutS *int    `json:"timeout_s,omitempty"`
	// No omitempty, matching Agents: a saved file names every provider.
	Providers []FileSearchAccount `json:"providers"`
}

// FileSearchAccount mirrors one provider's address and credential.
type FileSearchAccount struct {
	Name *string `json:"name,omitempty"`
	URL  *string `json:"url,omitempty"`
	Key  *string `json:"key,omitempty"`
}

// Config is the resolved configuration. Every field is usable as it stands.
type Config struct {
	Listen string
	Agents []Agent
	// AgentID names the active agent. Empty when none is chosen, which is the
	// state the setup screen answers.
	AgentID string
	Mode    Mode
	// Toolset is the one a new session is created with. A session keeps its
	// own, since a list that changes mid-session invalidates the prompt cache
	// and leaves calls in the history to tools no longer sent.
	Toolset Toolset
	// Tools is the person's own pick, read when Toolset is custom.
	Tools          []string
	CompactAt      float64
	Shell          string
	CommandTimeout time.Duration
	// BackgroundAfter is how long a bash call is waited on before it moves to
	// the background and the turn goes on. Zero waits for the timeout.
	BackgroundAfter  time.Duration
	OutputLimitBytes int
	// MaxToolCalls bounds the tool calls one turn may make. Zero is no bound,
	// which leaves the Stop button as the only thing that ends a runaway turn.
	MaxToolCalls int
	// SubagentWait is what a subagent call does when it does not say: wait for
	// the result, or start the run in the background and carry on. The default is
	// the background.
	SubagentWait bool
	Search       Search
	Projects     []string
}

// Search is where a web search goes. Provider names the service; empty is
// off. Every provider keeps its own account, so naming another and coming
// back does not cost the first one's key. Paused turns search off and keeps
// the provider named.
type Search struct {
	Provider SearchProvider
	Paused   bool
	MaxHits  int
	MaxChars int
	Timeout  time.Duration
	Accounts []SearchAccount
}

// SearchAccount is one provider's address and credential.
type SearchAccount struct {
	Name SearchProvider
	URL  string
	Key  string
}

// SearchProvider names the service a search goes to.
type SearchProvider = search.Name

// Account is the account the named provider uses. The second result is false
// when the provider names no account, which resolution leaves only for an
// empty provider.
func (s Search) Account() (SearchAccount, bool) {
	if s.Provider == "" {
		return SearchAccount{}, false
	}
	for _, a := range s.Accounts {
		if a.Name == s.Provider {
			return a, true
		}
	}
	return SearchAccount{}, false
}

// Enabled reports whether a turn is offered web_search: search is not paused,
// a known provider is named and its account holds a key. Without a key the endpoint answers every
// request with a price, so an offered tool would only fail.
func (s Search) Enabled() bool {
	if s.Paused || s.Provider == "" || !search.ValidName(string(s.Provider)) {
		return false
	}
	a, ok := s.Account()
	return ok && a.Key != ""
}

// What search starts at and resolves within. Ten is the default because it is
// what Exa charges one request for: past it each result is billed on its own,
// so asking for fewer costs the same and returns less.
const (
	DefaultSearchMaxHits  = 10
	MaxSearchMaxHits      = 25
	DefaultSearchMaxChars = 4000
	MaxSearchMaxChars     = 100000
	MinSearchMaxChars     = 500
	DefaultSearchTimeout  = 20 * time.Second
	MaxSearchTimeoutS     = 120
)

// defaultSearchAccounts is one account per provider, at its default address,
// so a first run writes a block that shows what search would cost before it
// is on.
func defaultSearchAccounts() []SearchAccount {
	out := make([]SearchAccount, 0, len(search.Names))
	for _, n := range search.Names {
		out = append(out, SearchAccount{Name: n, URL: search.DefaultURL(n)})
	}
	return out
}

// Agent is one model server the harness can answer with: where it is, what key
// opens it, which model, and how that model is asked. One is active at a time
// and every session uses it.
type Agent struct {
	ID   string
	Name string
	// Enabled is whether the agent may answer. A disabled one keeps its
	// address, key and settings, cannot be selected, and is not named to the
	// agents that hand out work.
	Enabled bool
	// Calls names the agents this one may hand work to, by id. Empty is an
	// agent that answers the person only: it is named to no caller's list and
	// subagent refuses it.
	Calls []string
	URL   string
	Key   string
	// Protocol is what the address speaks. It is named rather than found:
	// two of the three answer the same model list at the same address.
	Protocol          Protocol
	Model             string
	Effort            Effort
	PreserveReasoning bool
	// The sampling fields are sent with every request that generates. Nil is
	// left out of the body, so the model server's own value stands. TopK and
	// RepeatPenalty reach a llama.cpp server alone, since neither OpenAI
	// protocol defines them.
	Temperature   *float64
	TopP          *float64
	TopK          *int
	RepeatPenalty *float64
	// MaxTokens caps one reply. Seed makes a reply repeatable.
	MaxTokens *int
	Seed      *int
	// MaxContext is the window the harness measures a session against. Nil
	// takes what the model server reports, and a server that reports nothing
	// leaves the window unknown, which is no limit.
	MaxContext *int
	// Concurrency is how many tasks this agent runs at once. It counts every
	// live session on the agent, a conversation as well as a subagent run,
	// since what it stands for is requests to one model server.
	Concurrency int
	// Description is what this agent is for, in one line, as the agents that
	// may hand it work are told. Empty falls back to the first line of the
	// instructions, which is where the answer lived before the field existed.
	Description string
	// Instructions follow the built-in system prompt in the same message.
	Instructions string
}

// Agent is the active agent. The second result is false when none is chosen.
func (c Config) Agent() (Agent, bool) { return c.AgentByID(c.AgentID) }

// AgentByID finds one agent by id, so callers never write the loop.
func (c Config) AgentByID(id string) (Agent, bool) {
	if id == "" {
		return Agent{}, false
	}
	for _, a := range c.Agents {
		if a.ID == id {
			return a, true
		}
	}
	return Agent{}, false
}

// firstEnabled is the id of the first agent that can answer. Empty means none
// can, which is the state a first run is in.
func firstEnabled(agents []Agent) string {
	for _, a := range agents {
		if a.Enabled {
			return a.ID
		}
	}
	return ""
}

// Window is the size a session's context is measured against, given what the
// model server reported for it. The agent's override wins, and a window no
// one named is zero, which is unknown: nothing compacts against it and the
// meter has no denominator.
func (a Agent) Window(reported int, source string) (int, string) {
	if a.MaxContext != nil && *a.MaxContext > 0 {
		return *a.MaxContext, "agent"
	}
	if reported > 0 {
		return reported, source
	}
	return 0, ""
}

// DefaultAgent is what a new agent starts as, before anything it was created
// with is folded in.
func DefaultAgent() Agent {
	return Agent{
		Enabled:           true,
		Protocol:          llm.DefaultProtocol(),
		Effort:            EffortMedium,
		PreserveReasoning: true,
		Concurrency:       DefaultConcurrency,
	}
}

// cloneAgents copies the list and the values behind its pointers, so a
// resolved config and the one it came from never share a value.
func cloneAgents(in []Agent) []Agent {
	if in == nil {
		return nil
	}
	out := make([]Agent, len(in))
	for i, a := range in {
		a.Temperature, a.TopP = clonef(a.Temperature), clonef(a.TopP)
		a.RepeatPenalty = clonef(a.RepeatPenalty)
		a.TopK, a.MaxTokens, a.Seed = clonei(a.TopK), clonei(a.MaxTokens), clonei(a.Seed)
		a.MaxContext = clonei(a.MaxContext)
		a.Calls = slices.Clone(a.Calls)
		out[i] = a
	}
	return out
}

// Effort is defined in internal/llm, which is what turns it into request
// fields. The alias keeps callers of this package to one import.
// Protocol is the wire protocol an agent's address speaks.
type Protocol = llm.Protocol

// How many tasks one agent runs at once. A new agent starts at one, since a
// model pinned to a single slot answers one request at a time; the ceiling is
// where a hosted endpoint starts refusing rather than answering.
const (
	DefaultConcurrency = 1
	MaxConcurrency     = 16
)

// MaxDescription bounds the line an agent is described by. It is read by every
// agent that may hand it work, so it belongs in a list rather than in a
// paragraph.
const MaxDescription = 200

// cutLine takes the first line of text and bounds it, which is what a field
// rendered into a list can hold however it was typed.
func cutLine(text string, n int) string {
	line, _, _ := strings.Cut(strings.TrimSpace(text), "\n")
	line = strings.TrimSpace(line)
	if len(line) > n {
		line = strings.TrimSpace(line[:n])
	}
	return line
}

// What a context override is accepted within. The floor is above the cost of
// a system prompt, since a window under that would compact a session that has
// said nothing yet.
const (
	ContextFloor   = 1024
	ContextCeiling = 10_000_000
)

type Effort = llm.Effort

const (
	EffortAuto   = llm.EffortAuto
	EffortOff    = llm.EffortOff
	EffortLow    = llm.EffortLow
	EffortMedium = llm.EffortMedium
	EffortHigh   = llm.EffortHigh
	EffortXHigh  = llm.EffortXHigh
)

// EffortNames lists what the effort field accepts, for the note a rejected
// value produces.
const EffortNames = "auto, off, low, medium, high or xhigh"

// Mode is the permission policy. One field rather than a pair of booleans,
// which would have a fourth state with no meaning.
type Mode string

const (
	// ModeAsk shows a card for every write and every command.
	ModeAsk Mode = "ask"
	// ModeAllowlist runs writes and allowlisted command prefixes on their own.
	ModeAllowlist Mode = "allowlist"
	// ModeFull runs every tool call. Nothing is asked and nothing is checked.
	ModeFull Mode = "full"
)

// Toolset is the set of tools a turn is offered: one of the presets, or the
// person's own pick.
type Toolset string

const (
	ToolsetFull     Toolset = "full"
	ToolsetMinimal  Toolset = "minimal"
	ToolsetReadOnly Toolset = "readonly"
	ToolsetCustom   Toolset = "custom"
)

// ToolsetNames lists what the toolset field accepts, for the note a rejected
// value produces.
const ToolsetNames = "full, minimal, readonly or custom"

// ValidToolset reports whether s names a toolset.
func ValidToolset(s string) bool {
	switch Toolset(s) {
	case ToolsetFull, ToolsetMinimal, ToolsetReadOnly, ToolsetCustom:
		return true
	}
	return false
}

// WorkMode is what a session is doing: planning a change or carrying one out.
// Each sends its own system prompt and its own tools.
type WorkMode string

const (
	WorkPlan    WorkMode = "plan"
	WorkExecute WorkMode = "execute"
)

// ValidWorkMode reports whether s is one of the work modes.
func ValidWorkMode(s string) bool {
	switch WorkMode(s) {
	case WorkPlan, WorkExecute:
		return true
	}
	return false
}

// ValidMode reports whether s is one of the three policies.
func ValidMode(s string) bool {
	switch Mode(s) {
	case ModeAsk, ModeAllowlist, ModeFull:
		return true
	}
	return false
}

func Defaults() Config {
	return Config{
		Listen:           "127.0.0.1:7331",
		Agents:           nil,
		AgentID:          "",
		Mode:             ModeAsk,
		Toolset:          ToolsetFull,
		CompactAt:        0.8,
		Shell:            DefaultShell(),
		CommandTimeout:   120 * time.Second,
		BackgroundAfter:  30 * time.Second,
		OutputLimitBytes: 16384,
		MaxToolCalls:     50,
		SubagentWait:     false,
		Search: Search{
			MaxHits:  DefaultSearchMaxHits,
			MaxChars: DefaultSearchMaxChars,
			Timeout:  DefaultSearchTimeout,
			Accounts: defaultSearchAccounts(),
		},
		Projects: nil,
	}
}

// DefaultShell prefers $SHELL when it is an absolute path to an executable,
// since that is the shell the user's aliases and PATH were written for.
// Windows has no $SHELL convention, so PowerShell is the default: it answers
// -c and knows the common commands the agent is shown.
func DefaultShell() string {
	sh := os.Getenv("SHELL")
	if filepath.IsAbs(sh) {
		if info, err := os.Stat(sh); err == nil && !info.IsDir() && info.Mode()&0o111 != 0 {
			return sh
		}
	}
	if runtime.GOOS == "windows" {
		return "powershell.exe"
	}
	return "/bin/sh"
}

// Resolve folds the file over the defaults. An out-of-range value falls back
// to the default and produces one note, so a hand-edited file does not fail
// startup.
func (f File) Resolve(d Config) (Config, []string) {
	c := d
	var notes []string
	note := func(s string) { notes = append(notes, s) }

	if f.Listen != nil {
		if v, ok := validListen(*f.Listen); ok {
			c.Listen = v
		} else {
			note("listen " + strconv.Quote(*f.Listen) + " is not a host:port with a port from 1 to 65535, using " + d.Listen)
		}
	}
	c.Agents = resolveAgents(f.Agents, note)
	if f.Agent != nil {
		c.AgentID = *f.Agent
	}
	if _, ok := c.Agent(); !ok && c.AgentID != "" {
		note("agent " + strconv.Quote(c.AgentID) + " is not in the agent list")
		c.AgentID = ""
	}
	// The selection is an agent that can answer, and a disabled one cannot, so
	// it falls to the first that can. Nothing enabled leaves nothing selected,
	// which is the state a first run is in.
	if a, ok := c.Agent(); !ok || !a.Enabled {
		c.AgentID = firstEnabled(c.Agents)
	}
	if f.Permissions != nil {
		if ValidMode(*f.Permissions) {
			c.Mode = Mode(*f.Permissions)
		} else {
			note("permissions " + strconv.Quote(*f.Permissions) + " is not ask, allowlist or full, using ask")
		}
	}
	if f.Toolset != nil {
		if ValidToolset(*f.Toolset) {
			c.Toolset = Toolset(*f.Toolset)
		} else {
			note("toolset " + strconv.Quote(*f.Toolset) + " is not " + ToolsetNames + ", using full")
		}
	}
	c.Tools = slices.Clone(f.Tools)
	if c.Toolset == ToolsetCustom && len(c.Tools) == 0 {
		note("toolset custom names no tools, using full")
		c.Toolset = ToolsetFull
	}
	if f.CompactAt != nil {
		if *f.CompactAt >= 0.05 && *f.CompactAt <= 0.95 {
			c.CompactAt = *f.CompactAt
		} else {
			note("compact_at " + strconv.FormatFloat(*f.CompactAt, 'g', -1, 64) + " is outside 0.05 to 0.95, using 0.8")
		}
	}
	if f.Shell != nil {
		// A relative shell that names the platform default is the default already;
		// noting it would make every first-run file talk to itself.
		if filepath.IsAbs(*f.Shell) || *f.Shell == DefaultShell() {
			c.Shell = *f.Shell
		} else {
			note("shell " + strconv.Quote(*f.Shell) + " is not an absolute path, using " + DefaultShell())
			c.Shell = DefaultShell()
		}
	}
	if f.CommandTimeoutS != nil {
		if *f.CommandTimeoutS >= 1 && *f.CommandTimeoutS <= 3600 {
			c.CommandTimeout = time.Duration(*f.CommandTimeoutS) * time.Second
		} else {
			note("command_timeout_s " + strconv.Itoa(*f.CommandTimeoutS) + " is outside 1 to 3600, using 120")
		}
	}
	if f.BackgroundAfterS != nil {
		if *f.BackgroundAfterS >= 0 && *f.BackgroundAfterS <= 3600 {
			c.BackgroundAfter = time.Duration(*f.BackgroundAfterS) * time.Second
		} else {
			note("background_after_s " + strconv.Itoa(*f.BackgroundAfterS) + " is outside 0 to 3600, using 30")
		}
	}
	if f.OutputLimitBytes != nil {
		if *f.OutputLimitBytes >= 1024 && *f.OutputLimitBytes <= 4194304 {
			c.OutputLimitBytes = *f.OutputLimitBytes
		} else {
			note("output_limit_bytes " + strconv.Itoa(*f.OutputLimitBytes) + " is outside 1024 to 4194304, using 16384")
		}
	}
	if f.MaxToolCalls != nil {
		if *f.MaxToolCalls >= 0 && *f.MaxToolCalls <= 1000 {
			c.MaxToolCalls = *f.MaxToolCalls
		} else {
			note("max_tool_calls " + strconv.Itoa(*f.MaxToolCalls) + " is outside 0 to 1000, using 50")
		}
	}
	if f.SubagentWait != nil {
		c.SubagentWait = *f.SubagentWait
	}
	c.Search = resolveSearch(f.Search, d.Search, note)
	if f.Projects != nil {
		seen := map[string]bool{}
		var keep []string
		for _, p := range f.Projects {
			if !filepath.IsAbs(p) {
				note("project " + strconv.Quote(p) + " is not an absolute path, dropped")
				continue
			}
			clean := filepath.Clean(p)
			if seen[clean] {
				continue
			}
			seen[clean] = true
			keep = append(keep, clean)
		}
		c.Projects = keep
	}
	return c, notes
}

// File is the inverse of Resolve: every field written, so a saved file is a
// complete document and a later reader never guesses which defaults applied.
// A sampling value left to the server is the one thing not written, since
// there is no number to write.
func (c Config) File() File {
	listen, mode, compact := c.Listen, string(c.Mode), c.CompactAt
	toolset := string(c.Toolset)
	shell := c.Shell
	timeout, limit := int(c.CommandTimeout/time.Second), c.OutputLimitBytes
	after := int(c.BackgroundAfter / time.Second)
	maxCalls, agent := c.MaxToolCalls, c.AgentID
	subagentWait := c.SubagentWait
	sProvider, sMaxHits, sMaxChars := string(c.Search.Provider), c.Search.MaxHits, c.Search.MaxChars
	sTimeout, sPaused := int(c.Search.Timeout/time.Second), c.Search.Paused
	sAccounts := make([]FileSearchAccount, 0, len(c.Search.Accounts))
	for _, a := range c.Search.Accounts {
		name, url, key := string(a.Name), a.URL, a.Key
		sAccounts = append(sAccounts, FileSearchAccount{Name: &name, URL: &url, Key: &key})
	}
	block := FileSearch{
		Provider:  &sProvider,
		Paused:    &sPaused,
		MaxHits:   &sMaxHits,
		MaxChars:  &sMaxChars,
		TimeoutS:  &sTimeout,
		Providers: sAccounts,
	}
	projects := c.Projects
	if projects == nil {
		projects = []string{}
	}
	agents := make([]FileAgent, 0, len(c.Agents))
	for _, a := range c.Agents {
		id, name, url, key := a.ID, a.Name, a.URL, a.Key
		enabled := a.Enabled
		protocol, model, effort := string(a.Protocol), a.Model, string(a.Effort)
		preserve, instructions := a.PreserveReasoning, a.Instructions
		concurrency, description := a.Concurrency, a.Description
		agents = append(agents, FileAgent{
			ID:                &id,
			Name:              &name,
			Enabled:           &enabled,
			Calls:             cloneCalls(a.Calls),
			URL:               &url,
			Key:               &key,
			Protocol:          &protocol,
			Model:             &model,
			Effort:            &effort,
			PreserveReasoning: &preserve,
			Temperature:       clonef(a.Temperature),
			TopP:              clonef(a.TopP),
			TopK:              clonei(a.TopK),
			RepeatPenalty:     clonef(a.RepeatPenalty),
			MaxTokens:         clonei(a.MaxTokens),
			MaxContext:        clonei(a.MaxContext),
			Seed:              clonei(a.Seed),
			Concurrency:       &concurrency,
			Description:       &description,
			Instructions:      &instructions,
		})
	}
	return File{
		Listen:           &listen,
		Agents:           agents,
		Agent:            &agent,
		Permissions:      &mode,
		Toolset:          &toolset,
		Tools:            slices.Clone(c.Tools),
		CompactAt:        &compact,
		Shell:            &shell,
		CommandTimeoutS:  &timeout,
		BackgroundAfterS: &after,
		OutputLimitBytes: &limit,
		MaxToolCalls:     &maxCalls,
		SubagentWait:     &subagentWait,
		Search:           &block,
		Projects:         projects,
	}
}

// resolveAgents folds each file entry over the agent defaults. A bad value
// falls back and produces one note; only a repeated id costs the entry, since
// two agents that cannot be told apart cannot both be selected.
func resolveAgents(in []FileAgent, note func(string)) []Agent {
	if in == nil {
		return nil
	}
	seen := map[string]bool{}
	out := make([]Agent, 0, len(in))
	for _, f := range in {
		a := DefaultAgent()
		if f.Name != nil {
			a.Name = strings.TrimSpace(*f.Name)
		}
		if f.ID != nil {
			a.ID = strings.TrimSpace(*f.ID)
		}
		if a.ID == "" {
			a.ID = NewAgentID()
			note("agent " + strconv.Quote(a.Name) + " had no id, using " + a.ID)
		}
		if seen[a.ID] {
			note("agent " + strconv.Quote(a.Name) + " repeats id " + a.ID + ", dropped")
			continue
		}
		seen[a.ID] = true
		if a.Name == "" {
			a.Name = "Agent"
			note("agent " + a.ID + " has no name, using " + strconv.Quote(a.Name))
		}
		if f.Enabled != nil {
			a.Enabled = *f.Enabled
		}
		if f.Calls != nil {
			a.Calls = cloneCalls(f.Calls)
		}
		// A blank address is an agent still being filled in, not a bad value.
		if f.URL != nil && strings.TrimSpace(*f.URL) != "" {
			if v, ok := ValidAddress(*f.URL); ok {
				a.URL = v
			} else {
				note("agent " + strconv.Quote(a.Name) + " address " + strconv.Quote(*f.URL) + " is not an http or https URL with a host, clearing it")
			}
		}
		if f.Key != nil {
			a.Key = *f.Key
		}
		if f.Protocol != nil {
			if llm.ValidProtocol(*f.Protocol) {
				a.Protocol = Protocol(*f.Protocol)
			} else {
				note("agent " + strconv.Quote(a.Name) + " protocol " + strconv.Quote(*f.Protocol) + " is not " + llm.ProtocolNames() + ", using " + string(a.Protocol))
			}
		}
		if f.Model != nil {
			a.Model = *f.Model
		}
		if f.Effort != nil {
			if llm.ValidEffort(*f.Effort) {
				a.Effort = Effort(*f.Effort)
			} else {
				note("agent " + strconv.Quote(a.Name) + " effort " + strconv.Quote(*f.Effort) + " is not " + EffortNames + ", using medium")
			}
		}
		if f.PreserveReasoning != nil {
			a.PreserveReasoning = *f.PreserveReasoning
		}
		if f.Temperature != nil {
			if *f.Temperature >= 0 && *f.Temperature <= 2 {
				a.Temperature = clonef(f.Temperature)
			} else {
				note("agent " + strconv.Quote(a.Name) + " temperature " + strconv.FormatFloat(*f.Temperature, 'g', -1, 64) + " is outside 0 to 2, leaving it to the model server")
			}
		}
		if f.TopP != nil {
			if *f.TopP >= 0 && *f.TopP <= 1 {
				a.TopP = clonef(f.TopP)
			} else {
				note("agent " + strconv.Quote(a.Name) + " top_p " + strconv.FormatFloat(*f.TopP, 'g', -1, 64) + " is outside 0 to 1, leaving it to the model server")
			}
		}
		if f.TopK != nil {
			if *f.TopK >= 0 && *f.TopK <= 1000 {
				a.TopK = clonei(f.TopK)
			} else {
				note("agent " + strconv.Quote(a.Name) + " top_k " + strconv.Itoa(*f.TopK) + " is outside 0 to 1000, leaving it to the model server")
			}
		}
		if f.RepeatPenalty != nil {
			if *f.RepeatPenalty >= 0 && *f.RepeatPenalty <= 2 {
				a.RepeatPenalty = clonef(f.RepeatPenalty)
			} else {
				note("agent " + strconv.Quote(a.Name) + " repeat_penalty " + strconv.FormatFloat(*f.RepeatPenalty, 'g', -1, 64) + " is outside 0 to 2, leaving it to the model server")
			}
		}
		if f.MaxTokens != nil {
			if *f.MaxTokens >= 1 && *f.MaxTokens <= 1000000 {
				a.MaxTokens = clonei(f.MaxTokens)
			} else {
				note("agent " + strconv.Quote(a.Name) + " max_tokens " + strconv.Itoa(*f.MaxTokens) + " is outside 1 to 1000000, leaving it to the model server")
			}
		}
		if f.MaxContext != nil {
			if *f.MaxContext >= ContextFloor && *f.MaxContext <= ContextCeiling {
				a.MaxContext = clonei(f.MaxContext)
			} else {
				note("agent " + strconv.Quote(a.Name) + " max_context " + strconv.Itoa(*f.MaxContext) + " is outside " + strconv.Itoa(ContextFloor) + " to " + strconv.Itoa(ContextCeiling) + ", taking what the model server reports")
			}
		}
		if f.Seed != nil {
			a.Seed = clonei(f.Seed)
		}
		if f.Concurrency != nil {
			if *f.Concurrency >= 1 && *f.Concurrency <= MaxConcurrency {
				a.Concurrency = *f.Concurrency
			} else {
				note("agent " + strconv.Quote(a.Name) + " concurrency " + strconv.Itoa(*f.Concurrency) + " is outside 1 to " + strconv.Itoa(MaxConcurrency) + ", using " + strconv.Itoa(DefaultConcurrency))
			}
		}
		if f.Description != nil {
			a.Description = cutLine(*f.Description, MaxDescription)
		}
		if f.Instructions != nil {
			a.Instructions = strings.TrimSpace(*f.Instructions)
		}
		out = append(out, a)
	}
	for i := range out {
		out[i].Calls = dropUnknownCalls(out[i], seen, note)
	}
	return out
}

// dropUnknownCalls keeps the ids in a call list that name an agent, so a list
// written before an agent was removed does not count it.
func dropUnknownCalls(a Agent, known map[string]bool, note func(string)) []string {
	if a.Calls == nil {
		return nil
	}
	keep := make([]string, 0, len(a.Calls))
	for _, id := range a.Calls {
		if known[id] {
			keep = append(keep, id)
		} else {
			note("agent " + strconv.Quote(a.Name) + " calls unknown agent " + id + ", dropped")
		}
	}
	return keep
}

// resolveSearch folds the search block over the defaults. A bad value falls
// back and produces one note, and every provider keeps an account: a missing
// one is added with its default address and no key, so a file written before
// a provider existed gains its row on the next write.
func resolveSearch(f *FileSearch, d Search, note func(string)) Search {
	c := d
	if f == nil {
		return c
	}
	if f.Provider != nil {
		// Empty is off, not a bad value: the block stays in the file so the
		// accounts keep their keys.
		if *f.Provider == "" {
			c.Provider = ""
		} else if search.ValidName(*f.Provider) {
			c.Provider = search.Name(*f.Provider)
		} else {
			note("provider " + strconv.Quote(*f.Provider) + " is not in the list of allowed providers, leaving search off")
			c.Provider = ""
		}
	}
	if f.Paused != nil {
		c.Paused = *f.Paused
	}
	if f.MaxHits != nil {
		if *f.MaxHits >= 1 && *f.MaxHits <= MaxSearchMaxHits {
			c.MaxHits = *f.MaxHits
		} else {
			note("max_hits " + strconv.Itoa(*f.MaxHits) + " is outside 1 to " + strconv.Itoa(MaxSearchMaxHits) + ", using " + strconv.Itoa(DefaultSearchMaxHits))
			c.MaxHits = d.MaxHits
		}
	}
	if f.MaxChars != nil {
		if *f.MaxChars >= MinSearchMaxChars && *f.MaxChars <= MaxSearchMaxChars {
			c.MaxChars = *f.MaxChars
		} else {
			note("max_chars " + strconv.Itoa(*f.MaxChars) + " is outside " + strconv.Itoa(MinSearchMaxChars) + " to " + strconv.Itoa(MaxSearchMaxChars) + ", using " + strconv.Itoa(DefaultSearchMaxChars))
			c.MaxChars = d.MaxChars
		}
	}
	if f.TimeoutS != nil {
		if *f.TimeoutS >= 1 && *f.TimeoutS <= MaxSearchTimeoutS {
			c.Timeout = time.Duration(*f.TimeoutS) * time.Second
		} else {
			note("timeout_s " + strconv.Itoa(*f.TimeoutS) + " is outside 1 to " + strconv.Itoa(MaxSearchTimeoutS) + ", using " + strconv.Itoa(int(DefaultSearchTimeout/time.Second)))
			c.Timeout = d.Timeout
		}
	}

	accounts := make([]SearchAccount, 0, len(f.Providers))
	seen := map[string]bool{}
	for _, fa := range f.Providers {
		name := ""
		if fa.Name != nil {
			name = *fa.Name
		}
		if !search.ValidName(name) {
			note("search account " + strconv.Quote(name) + " is not in the list of allowed providers, dropped")
			continue
		}
		if seen[name] {
			note("search account " + strconv.Quote(name) + " appears twice, keeping the first")
			continue
		}
		seen[name] = true
		n := search.Name(name)
		a := SearchAccount{Name: n, URL: search.DefaultURL(n)}
		// An empty address is the default, not a bad value.
		if fa.URL != nil && strings.TrimSpace(*fa.URL) != "" {
			if v, ok := ValidAddress(*fa.URL); ok {
				a.URL = v
			} else {
				note("search account " + strconv.Quote(name) + " address " + strconv.Quote(*fa.URL) + " is not an http or https URL with a host, using " + a.URL)
			}
		}
		if fa.Key != nil {
			a.Key = *fa.Key
		}
		accounts = append(accounts, a)
	}
	for _, n := range search.Names {
		if !seen[string(n)] {
			accounts = append(accounts, SearchAccount{Name: n, URL: search.DefaultURL(n)})
		}
	}
	c.Accounts = accounts
	return c
}

var idEncoding = base32.NewEncoding("abcdefghijklmnopqrstuvwxyz234567").WithPadding(base32.NoPadding)

// NewAgentID mints an id for an agent. It is minted rather than taken from the
// name so that a rename moves nothing: not the selection, not a session, not
// a pooled client.
func NewAgentID() string {
	b := make([]byte, 10)
	rand.Read(b)
	return "agt_" + idEncoding.EncodeToString(b)[:16]
}

// cloneSearchAccounts copies the list, so a mutator that writes into one
// account cannot write through into the config it came from.
func cloneSearchAccounts(in []SearchAccount) []SearchAccount {
	if in == nil {
		return nil
	}
	return append([]SearchAccount(nil), in...)
}

// clonei copies an int behind a pointer, for the same reason clonef does.
func clonei(p *int) *int {
	if p == nil {
		return nil
	}
	v := *p
	return &v
}

// clonef copies a float behind a pointer, so a resolved config and the file
// it came from never share the value.
func clonef(p *float64) *float64 {
	if p == nil {
		return nil
	}
	v := *p
	return &v
}

// cloneCalls copies a call list for the same reason, and out of one a nil
// file value is read as no list rather than a dangling one.
func cloneCalls(in []string) []string {
	if in == nil {
		return nil
	}
	return append([]string(nil), in...)
}

func validListen(s string) (string, bool) {
	host, port, err := net.SplitHostPort(s)
	if err != nil {
		return "", false
	}
	n, err := strconv.Atoi(port)
	if err != nil || n < 1 || n > 65535 {
		return "", false
	}
	_ = host
	return s, true
}

// ValidAddress reports whether s is an address the harness can reach, and
// answers with it trimmed of the trailing slash a client would drop anyway.
func ValidAddress(s string) (string, bool) {
	u, err := url.Parse(s)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
		return "", false
	}
	return strings.TrimRight(s, "/"), true
}
