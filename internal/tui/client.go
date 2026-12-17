// Package tui operates a harness from a terminal. It speaks the harness HTTP
// API and its server-sent events, so it reads and writes nothing directly.
package tui

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
)

const apiBase = "/api"

// APIError is a reply the harness refused. Message is written for the reader.
type APIError struct {
	Status  int
	Message string
}

func (e *APIError) Error() string { return e.Message }

// Client is one harness server. Every model call goes through the bearer
// token, since a cookie is a browser thing.
type Client struct {
	base  string
	token string
	hc    *http.Client
}

// NewClient builds a client for a base URL such as http://127.0.0.1:7331.
func NewClient(base, token string) *Client {
	return &Client{base: strings.TrimRight(base, "/"), token: token, hc: &http.Client{}}
}

func (c *Client) do(ctx context.Context, method, path string, body, out any) error {
	var r io.Reader
	if body != nil {
		raw, err := json.Marshal(body)
		if err != nil {
			return fmt.Errorf("Encode the request: %w", err)
		}
		r = bytes.NewReader(raw)
	}
	req, err := http.NewRequestWithContext(ctx, method, c.base+apiBase+path, r)
	if err != nil {
		return fmt.Errorf("Build the request: %w", err)
	}
	req.Header.Set("Authorization", "Bearer "+c.token)
	req.Header.Set("Accept", "application/json")
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	res, err := c.hc.Do(req)
	if err != nil {
		return fmt.Errorf("The harness is not reachable at %s", c.base)
	}
	defer res.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(res.Body, 8<<20))
	if res.StatusCode < 200 || res.StatusCode > 299 {
		return failure(res.StatusCode, raw)
	}
	if out == nil || len(raw) == 0 {
		return nil
	}
	if err := json.Unmarshal(raw, out); err != nil {
		return fmt.Errorf("Read %s: the harness sent a reply that is not JSON: %w", path, err)
	}
	return nil
}

func failure(status int, raw []byte) error {
	switch status {
	case http.StatusUnauthorized:
		return &APIError{Status: status, Message: "Not authorized: check the state token"}
	case http.StatusBadGateway, http.StatusServiceUnavailable, http.StatusGatewayTimeout:
		return &APIError{Status: status, Message: "The harness is not reachable"}
	}
	var body struct {
		Error string `json:"error"`
	}
	if json.Unmarshal(raw, &body) == nil && body.Error != "" {
		return &APIError{Status: status, Message: body.Error}
	}
	return &APIError{Status: status, Message: fmt.Sprintf("%d %s", status, http.StatusText(status))}
}

// State is the opening read: projects, agents, models and the active configuration.
type State struct {
	Projects  []string       `json:"projects"`
	Agents    []Agent        `json:"agents"`
	Models    []ModelInfo    `json:"models"`
	Protocols []ProtocolInfo `json:"protocols"`
	Config    Config         `json:"config"`
	Version   string         `json:"version"`
}

type ProtocolInfo struct {
	Name    string `json:"name"`
	Label   string `json:"label"`
	Hint    string `json:"hint"`
	Default bool   `json:"default"`
}

type Agent struct {
	ID                string   `json:"id"`
	Name              string   `json:"name"`
	Enabled           bool     `json:"enabled"`
	Calls             []string `json:"calls"`
	URL               string   `json:"url"`
	Key               string   `json:"key"`
	Protocol          string   `json:"protocol"`
	Model             string   `json:"model"`
	Effort            string   `json:"effort"`
	PreserveReasoning bool     `json:"preserve_reasoning"`
	Temperature       *float64 `json:"temperature"`
	TopP              *float64 `json:"top_p"`
	TopK              *int     `json:"top_k"`
	RepeatPenalty     *float64 `json:"repeat_penalty"`
	MaxTokens         *int     `json:"max_tokens"`
	MaxContext        *int     `json:"max_context"`
	Seed              *int     `json:"seed"`
	Concurrency       int      `json:"concurrency"`
	Description       string   `json:"description"`
	Instructions      string   `json:"instructions"`
}

type AgentProbe struct {
	Mode        string      `json:"mode"`
	Build       string      `json:"build"`
	Autoload    bool        `json:"autoload"`
	DetectError string      `json:"detect_error"`
	Models      []ModelInfo `json:"models"`
	ModelsError string      `json:"models_error"`
}

type MCPProbeTool struct {
	Name        string `json:"name"`
	Description string `json:"description"`
}

type MCPProbe struct {
	OK     bool   `json:"ok"`
	Error  string `json:"error"`
	Server struct {
		Name     string `json:"name"`
		Version  string `json:"version"`
		Protocol string `json:"protocol"`
	} `json:"server"`
	Tools []MCPProbeTool `json:"tools"`
	Notes []string       `json:"notes"`
}

type ModelInfo struct {
	ID      string   `json:"id"`
	Status  string   `json:"status"`
	CtxHint int      `json:"ctx_hint"`
	Efforts []string `json:"efforts"`
}

type Config struct {
	Agent            string   `json:"agent"`
	Permissions      string   `json:"permissions"`
	Toolset          string   `json:"toolset"`
	Tools            []string `json:"tools"`
	CompactAt        float64  `json:"compact_at"`
	Shell            string   `json:"shell"`
	CommandTimeoutS  int      `json:"command_timeout_s"`
	BackgroundAfterS int      `json:"background_after_s"`
	OutputLimitBytes int      `json:"output_limit_bytes"`
	MaxToolCalls     int      `json:"max_tool_calls"`
	SubagentWait     bool     `json:"subagent_wait"`
	Listen           string   `json:"listen"`
}

// Session is one conversation as the list shows it.
type Session struct {
	ID       string `json:"id"`
	Project  string `json:"project"`
	Title    string `json:"title"`
	Updated  string `json:"updated"`
	Parent   string `json:"parent"`
	State    string `json:"state"`
	Messages int    `json:"messages"`
}

// Entry is one stored transcript row, as the snapshot sends it.
type Entry struct {
	Seq         int              `json:"seq"`
	Kind        string           `json:"kind"`
	Content     string           `json:"content"`
	Reasoning   string           `json:"reasoning"`
	ToolCalls   []ToolCall       `json:"tool_calls"`
	ToolCallID  string           `json:"tool_call_id"`
	ToolName    string           `json:"tool_name"`
	ExitCode    *int             `json:"exit_code"`
	Truncated   bool             `json:"truncated"`
	Permission  *PermissionEntry `json:"permission"`
	Attachments []Attachment     `json:"attachments"`
	From        string           `json:"from"`
	At          time.Time        `json:"at"`
	Meta        map[string]any   `json:"meta"`
}

type ToolCall struct {
	ID       string   `json:"id"`
	Index    int      `json:"index"`
	Function Function `json:"function"`
}

type Function struct {
	Name      string `json:"name"`
	Arguments string `json:"arguments"`
}

type PermissionEntry struct {
	ID       string `json:"id"`
	Tool     string `json:"tool"`
	Command  string `json:"command"`
	Decision string `json:"decision"`
	Prefix   string `json:"prefix"`
	Reason   string `json:"reason"`
}

type Attachment struct {
	Path    string `json:"path"`
	Kind    string `json:"kind"`
	Bytes   int    `json:"bytes"`
	Refused string `json:"refused"`
}

type Todo struct {
	Content string `json:"content"`
	Text    string `json:"text"`
	Status  string `json:"status"`
}

func (t Todo) label() string {
	if t.Content != "" {
		return t.Content
	}
	return t.Text
}

type Pending struct {
	ID          string `json:"id"`
	Tool        string `json:"tool"`
	Command     string `json:"command"`
	Prefix      string `json:"prefix"`
	Description string `json:"description"`
	Agent       string `json:"agent"`
}

type QuestionOption struct {
	Label       string `json:"label"`
	Description string `json:"description,omitempty"`
}

type Question struct {
	ID      string           `json:"id"`
	CallID  string           `json:"call_id"`
	Index   int              `json:"index"`
	Text    string           `json:"question"`
	Options []QuestionOption `json:"options"`
	Multi   bool             `json:"multi_select"`
}

type Child struct {
	ID    string `json:"id"`
	Title string `json:"title"`
	Agent string `json:"agent"`
	State string `json:"state"`
}

type Steer struct {
	ID          string       `json:"id"`
	Text        string       `json:"text"`
	From        string       `json:"from"`
	Attachments []Attachment `json:"attachments,omitempty"`
}

// Breakdown is the per-category token count reported on a session.
type Breakdown struct {
	System   int `json:"system"`
	Rules    int `json:"rules"`
	Tools    int `json:"tools"`
	Messages int `json:"messages"`
}

// Snapshot is a whole session, which is how a page reloaded mid-turn starts.
type Snapshot struct {
	ID          string     `json:"id"`
	Project     string     `json:"project"`
	Model       string     `json:"model"`
	Title       string     `json:"title"`
	Mode        string     `json:"mode"`
	Effort      string     `json:"effort"`
	Toolset     string     `json:"toolset"`
	State       string     `json:"state"`
	Fill        int        `json:"fill"`
	NCtx        int        `json:"n_ctx"`
	Breakdown   *Breakdown `json:"breakdown"`
	Entries     []Entry    `json:"entries"`
	Todos       []Todo     `json:"todos"`
	Pending     []Pending  `json:"pending"`
	Question    *Question  `json:"question"`
	Steers      []Steer    `json:"steers"`
	Children    []Child    `json:"children"`
	LastSeq     int64      `json:"last_seq"`
	Reply       *Reply     `json:"reply"`
	Compactable bool       `json:"compactable"`
}

type Reply struct {
	Content   string     `json:"content"`
	Reasoning string     `json:"reasoning"`
	ToolCalls []ToolCall `json:"tool_calls"`
	AnswerNow bool       `json:"answer_now"`
}

// GitInfo is the working tree summary returned by GET /api/git.
type GitInfo struct {
	Available bool       `json:"available"`
	Repo      bool       `json:"repo"`
	Status    *GitStatus `json:"status"`
}

type GitStatus struct {
	Branch   string    `json:"branch"`
	Detached bool      `json:"detached"`
	Head     string    `json:"head"`
	Ahead    int       `json:"ahead"`
	Behind   int       `json:"behind"`
	Staged   []GitFile `json:"staged"`
	Unstaged []GitFile `json:"unstaged"`
}

type GitFile struct {
	Path    string `json:"path"`
	State   string `json:"state"`
	Added   int    `json:"added"`
	Removed int    `json:"removed"`
}

type GitCommit struct {
	Hash    string `json:"hash"`
	Subject string `json:"subject"`
	Author  string `json:"author"`
	When    string `json:"when"`
}

// MCPServer is one MCP entry returned by GET /api/mcp.
type MCPServer struct {
	Name      string            `json:"name"`
	Enabled   bool              `json:"enabled"`
	Transport string            `json:"transport"`
	Command   string            `json:"command"`
	Args      []string          `json:"args"`
	Env       map[string]string `json:"env"`
	Cwd       string            `json:"cwd"`
	URL       string            `json:"url"`
	Headers   map[string]string `json:"headers"`
	TimeoutS  int               `json:"timeout_s"`
	ReadOnly  bool              `json:"read_only"`
	Allow     []string          `json:"allow"`
	Disabled  []string          `json:"disabled_tools"`
	Problem   string            `json:"problem"`
	State     string            `json:"state"`
	Error     string            `json:"error"`
	Tools     []string          `json:"tools"`
	Running   int               `json:"running"`
}

// BackgroundProc is one background shell process in a session.
type BackgroundProc struct {
	ID       string `json:"id"`
	Command  string `json:"command"`
	Status   string `json:"status"`
	ExitCode *int   `json:"exit_code"`
}

// ToolsDebug is the tool list returned by GET /api/tools.
type ToolsDebug struct {
	Tools  []ToolSpec          `json:"tools"`
	Sent   map[string][]string `json:"sent"`
	Linked [][]string          `json:"linked"`
}

type ToolSpec struct {
	Name   string `json:"name"`
	Tokens int    `json:"tokens"`
}

func (c *Client) State(ctx context.Context) (State, error) {
	var s State
	err := c.do(ctx, http.MethodGet, "/state", nil, &s)
	return s, err
}

func (c *Client) Models(ctx context.Context, refresh bool) ([]ModelInfo, error) {
	path := "/models"
	if refresh {
		path += "?refresh=1"
	}
	var out struct {
		Models []ModelInfo `json:"models"`
	}
	err := c.do(ctx, http.MethodGet, path, nil, &out)
	return out.Models, err
}

func (c *Client) SelectAgent(ctx context.Context, id string) error {
	return c.do(ctx, http.MethodPost, "/agents/"+url.PathEscape(id)+"/select", map[string]any{}, nil)
}

func (c *Client) CreateAgent(ctx context.Context, body map[string]any) (Agent, error) {
	var out struct {
		Saved Agent `json:"saved"`
	}
	err := c.do(ctx, http.MethodPost, "/agents", body, &out)
	return out.Saved, err
}

func (c *Client) UpdateAgent(ctx context.Context, id string, patch map[string]any) (Agent, error) {
	var out struct {
		Saved Agent `json:"saved"`
	}
	err := c.do(ctx, http.MethodPut, "/agents/"+url.PathEscape(id), patch, &out)
	return out.Saved, err
}

func (c *Client) DeleteAgent(ctx context.Context, id string) error {
	return c.do(ctx, http.MethodDelete, "/agents/"+url.PathEscape(id), nil, nil)
}

func (c *Client) ProbeAgent(ctx context.Context, id string) (AgentProbe, error) {
	var out AgentProbe
	err := c.do(ctx, http.MethodPost, "/agents/probe?refresh=1", map[string]any{"agent": id}, &out)
	return out, err
}

func (c *Client) UpdateAgentModel(ctx context.Context, id, model string) error {
	return c.do(ctx, http.MethodPut, "/agents/"+url.PathEscape(id), map[string]any{"model": model}, nil)
}

func (c *Client) UpdateAgentMaxContext(ctx context.Context, id string, maxCtx *int) error {
	return c.do(ctx, http.MethodPut, "/agents/"+url.PathEscape(id), map[string]any{"max_context": maxCtx}, nil)
}

func (c *Client) UpdateConfig(ctx context.Context, patch map[string]any) (Config, error) {
	var out struct {
		Config Config `json:"config"`
	}
	err := c.do(ctx, http.MethodPut, "/config", patch, &out)
	return out.Config, err
}

func (c *Client) AddProject(ctx context.Context, path string) ([]string, error) {
	var out struct {
		Projects []string `json:"projects"`
	}
	err := c.do(ctx, http.MethodPost, "/projects", map[string]string{"path": path}, &out)
	return out.Projects, err
}

func (c *Client) Allowlist(ctx context.Context, project string) ([]string, error) {
	var out struct {
		Prefixes []string `json:"prefixes"`
	}
	err := c.do(ctx, http.MethodGet, "/allowlist?"+url.Values{"project": {project}}.Encode(), nil, &out)
	return out.Prefixes, err
}

func (c *Client) RemoveAllow(ctx context.Context, project, prefix string) ([]string, error) {
	var out struct {
		Prefixes []string `json:"prefixes"`
	}
	err := c.do(ctx, http.MethodDelete, "/allowlist", map[string]string{"project": project, "prefix": prefix}, &out)
	return out.Prefixes, err
}

func (c *Client) GitStatus(ctx context.Context, project string) (GitInfo, error) {
	var out GitInfo
	err := c.do(ctx, http.MethodGet, "/git?"+url.Values{"project": {project}}.Encode(), nil, &out)
	return out, err
}

func (c *Client) GitPatch(ctx context.Context, project string) (string, error) {
	var out struct {
		Patch string `json:"patch"`
	}
	err := c.do(ctx, http.MethodGet, "/git/patch?"+url.Values{"project": {project}}.Encode(), nil, &out)
	return out.Patch, err
}

func (c *Client) GitLog(ctx context.Context, project string) ([]GitCommit, error) {
	var out struct {
		Commits []GitCommit `json:"commits"`
	}
	err := c.do(ctx, http.MethodGet, "/git/log?"+url.Values{"project": {project}}.Encode(), nil, &out)
	return out.Commits, err
}

func (c *Client) MCP(ctx context.Context) ([]MCPServer, error) {
	var out struct {
		Servers []MCPServer `json:"servers"`
	}
	err := c.do(ctx, http.MethodGet, "/mcp", nil, &out)
	return out.Servers, err
}

func (c *Client) SetMCP(ctx context.Context, servers []MCPServer) ([]MCPServer, error) {
	var out struct {
		Servers []MCPServer `json:"servers"`
	}
	err := c.do(ctx, http.MethodPut, "/mcp", map[string]any{"servers": servers}, &out)
	return out.Servers, err
}

func (c *Client) ProbeMCP(ctx context.Context, srv MCPServer) (MCPProbe, error) {
	var out MCPProbe
	body := map[string]any{
		"name":           srv.Name,
		"enabled":        srv.Enabled,
		"transport":      srv.Transport,
		"command":        srv.Command,
		"args":           srv.Args,
		"env":            srv.Env,
		"cwd":            srv.Cwd,
		"url":            srv.URL,
		"headers":        srv.Headers,
		"timeout_s":      srv.TimeoutS,
		"read_only":      srv.ReadOnly,
		"allow":          srv.Allow,
		"disabled_tools": srv.Disabled,
	}
	err := c.do(ctx, http.MethodPost, "/mcp/probe", body, &out)
	return out, err
}

func (c *Client) Processes(ctx context.Context, sessionID string) ([]BackgroundProc, error) {
	var out struct {
		Processes []BackgroundProc `json:"processes"`
	}
	err := c.do(ctx, http.MethodGet, "/sessions/"+url.PathEscape(sessionID)+"/processes", nil, &out)
	return out.Processes, err
}

func (c *Client) StopProcess(ctx context.Context, sessionID, procID string) error {
	return c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(sessionID)+"/processes/"+url.PathEscape(procID)+"/stop", map[string]any{}, nil)
}

func (c *Client) ProcessOutput(ctx context.Context, sessionID, procID string) (string, error) {
	var out struct {
		Output string `json:"output"`
	}
	err := c.do(ctx, http.MethodGet, "/sessions/"+url.PathEscape(sessionID)+"/processes/"+url.PathEscape(procID)+"/output", nil, &out)
	return out.Output, err
}

func (c *Client) Tools(ctx context.Context) (ToolsDebug, error) {
	var out ToolsDebug
	err := c.do(ctx, http.MethodGet, "/tools", nil, &out)
	return out, err
}

func (c *Client) Memory(ctx context.Context) ([]string, string, error) {
	var out struct {
		Notes   []string `json:"notes"`
		Problem string   `json:"problem"`
	}
	err := c.do(ctx, http.MethodGet, "/memory", nil, &out)
	return out.Notes, out.Problem, err
}

func (c *Client) Sessions(ctx context.Context, project string) ([]Session, error) {
	var out struct {
		Sessions []Session `json:"sessions"`
	}
	err := c.do(ctx, http.MethodGet, "/sessions?"+url.Values{"project": {project}}.Encode(), nil, &out)
	return out.Sessions, err
}

func (c *Client) NewSession(ctx context.Context, project string) (Session, error) {
	var s Session
	err := c.do(ctx, http.MethodPost, "/sessions", map[string]string{"project": project}, &s)
	return s, err
}

func (c *Client) DeleteSession(ctx context.Context, id string) error {
	return c.do(ctx, http.MethodDelete, "/sessions/"+url.PathEscape(id), nil, nil)
}

func (c *Client) Transcript(ctx context.Context, id string) (Snapshot, error) {
	var s Snapshot
	err := c.do(ctx, http.MethodGet, "/sessions/"+url.PathEscape(id), nil, &s)
	return s, err
}

// SendResult reports whether POST /api/sessions/{id}/message started a turn or
// queued the message behind a running turn.
type SendResult struct {
	Queued bool    `json:"queued"`
	Steers []Steer `json:"steers"`
}

// Send posts a message with optional local file attachments. A turn already
// running queues it as a steer and returns Queued=true with the live queue.
func (c *Client) Send(ctx context.Context, id, text string, attachments ...string) (SendResult, error) {
	if attachments == nil {
		attachments = []string{}
	}
	var out SendResult
	err := c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(id)+"/message", map[string]any{"text": text, "attachments": attachments}, &out)
	return out, err
}

func (c *Client) DeleteSteer(ctx context.Context, sessionID, steerID string) ([]Steer, error) {
	var out struct {
		Steers []Steer `json:"steers"`
	}
	err := c.do(ctx, http.MethodDelete, "/sessions/"+url.PathEscape(sessionID)+"/steers/"+url.PathEscape(steerID), nil, &out)
	return out.Steers, err
}

func (c *Client) MoveSteer(ctx context.Context, sessionID, steerID string, dir int) ([]Steer, error) {
	var out struct {
		Steers []Steer `json:"steers"`
	}
	err := c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(sessionID)+"/steers/"+url.PathEscape(steerID)+"/move", map[string]int{"dir": dir}, &out)
	return out.Steers, err
}

func (c *Client) SendSteerNow(ctx context.Context, sessionID, steerID string) (bool, error) {
	var out struct {
		Cut bool `json:"cut"`
	}
	err := c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(sessionID)+"/steers/"+url.PathEscape(steerID)+"/now", map[string]any{}, &out)
	return out.Cut, err
}

// PasteUpload stores pasted image or file bytes in the harness's local uploads
// directory (~/.quecto-harness/uploads) and returns the saved path.
func (c *Client) PasteUpload(ctx context.Context, name string, data []byte) (string, error) {
	var out struct {
		Path string `json:"path"`
	}
	err := c.do(ctx, http.MethodPost, "/fs/paste", map[string]string{
		"name": name,
		"data": encodeBase64(data),
	}, &out)
	return out.Path, err
}

func (c *Client) Resend(ctx context.Context, id string, seq int64) error {
	return c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(id)+"/resend", map[string]any{"seq": seq}, nil)
}

func (c *Client) Stop(ctx context.Context, id string) error {
	return c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(id)+"/stop", map[string]any{}, nil)
}

func (c *Client) Compact(ctx context.Context, id string) error {
	return c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(id)+"/compact", map[string]any{}, nil)
}

func (c *Client) AnswerNow(ctx context.Context, id string) (bool, error) {
	var out struct {
		OK bool `json:"ok"`
	}
	err := c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(id)+"/answer-now", map[string]any{}, &out)
	return out.OK, err
}

// Decision answers a permission card. Prefix is sent for always alone.
func (c *Client) Decide(ctx context.Context, id, decision, prefix, reason string) error {
	body := map[string]any{"decision": decision}
	if decision == "always" {
		body["prefix"] = prefix
	}
	if reason != "" {
		body["reason"] = reason
	}
	return c.do(ctx, http.MethodPost, "/permissions/"+url.PathEscape(id), body, nil)
}

func (c *Client) Answer(ctx context.Context, id string, options []int, text string) error {
	return c.do(ctx, http.MethodPost, "/questions/"+url.PathEscape(id), map[string]any{"options": options, "text": text}, nil)
}

func (c *Client) SetMode(ctx context.Context, id, mode string) error {
	return c.do(ctx, http.MethodPut, "/sessions/"+url.PathEscape(id)+"/mode", map[string]string{"mode": mode}, nil)
}

func (c *Client) SetEffort(ctx context.Context, id, effort string) error {
	return c.do(ctx, http.MethodPut, "/sessions/"+url.PathEscape(id)+"/effort", map[string]string{"effort": effort}, nil)
}

func (c *Client) Rename(ctx context.Context, id, title string) error {
	return c.do(ctx, http.MethodPut, "/sessions/"+url.PathEscape(id), map[string]string{"title": title}, nil)
}

// Events opens one session's stream from a frame. The caller closes the reply.
func (c *Client) Events(ctx context.Context, id string, from int64) (io.ReadCloser, error) {
	u := c.base + apiBase + "/events?session=" + url.QueryEscape(id) + "&from=" + strconv.FormatInt(from, 10)
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, u, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("Authorization", "Bearer "+c.token)
	req.Header.Set("Accept", "text/event-stream")
	req.Header.Set("Last-Event-ID", strconv.FormatInt(from, 10))
	res, err := c.hc.Do(req)
	if err != nil {
		return nil, err
	}
	if res.StatusCode != http.StatusOK {
		defer res.Body.Close()
		raw, _ := io.ReadAll(io.LimitReader(res.Body, 8<<10))
		return nil, failure(res.StatusCode, raw)
	}
	return res.Body, nil
}
