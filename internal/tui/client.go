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

// State is the opening read: projects, agents and the active configuration.
type State struct {
	Projects []string `json:"projects"`
	Agents   []Agent  `json:"agents"`
	Config   Config   `json:"config"`
}

type Agent struct {
	ID     string `json:"id"`
	Name   string `json:"name"`
	Effort string `json:"effort"`
}

type Config struct {
	Agent       string `json:"agent"`
	Permissions string `json:"permissions"`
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
	Text   string `json:"text"`
	Status string `json:"status"`
}

type Pending struct {
	ID          string `json:"id"`
	Tool        string `json:"tool"`
	Command     string `json:"command"`
	Prefix      string `json:"prefix"`
	Description string `json:"description"`
	Agent       string `json:"agent"`
}

type Question struct {
	ID    string `json:"id"`
	Index int    `json:"index"`
}

type Child struct {
	ID    string `json:"id"`
	Title string `json:"title"`
	Agent string `json:"agent"`
	State string `json:"state"`
}

type Steer struct {
	ID   string `json:"id"`
	Text string `json:"text"`
	From string `json:"from"`
}

// Snapshot is a whole session, which is how a page reloaded mid-turn starts.
type Snapshot struct {
	ID          string    `json:"id"`
	Project     string    `json:"project"`
	Model       string    `json:"model"`
	Title       string    `json:"title"`
	Mode        string    `json:"mode"`
	Effort      string    `json:"effort"`
	State       string    `json:"state"`
	Fill        int       `json:"fill"`
	NCtx        int       `json:"n_ctx"`
	Entries     []Entry   `json:"entries"`
	Todos       []Todo    `json:"todos"`
	Pending     []Pending `json:"pending"`
	Question    *Question `json:"question"`
	Steers      []Steer   `json:"steers"`
	Children    []Child   `json:"children"`
	LastSeq     int64     `json:"last_seq"`
	Reply       *Reply    `json:"reply"`
	Compactable bool      `json:"compactable"`
}

type Reply struct {
	Content   string     `json:"content"`
	Reasoning string     `json:"reasoning"`
	ToolCalls []ToolCall `json:"tool_calls"`
	AnswerNow bool       `json:"answer_now"`
}

func (c *Client) State(ctx context.Context) (State, error) {
	var s State
	err := c.do(ctx, http.MethodGet, "/state", nil, &s)
	return s, err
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

func (c *Client) Transcript(ctx context.Context, id string) (Snapshot, error) {
	var s Snapshot
	err := c.do(ctx, http.MethodGet, "/sessions/"+url.PathEscape(id), nil, &s)
	return s, err
}

// Send posts a message. A turn already running takes it as a steer.
func (c *Client) Send(ctx context.Context, id, text string) error {
	return c.do(ctx, http.MethodPost, "/sessions/"+url.PathEscape(id)+"/message", map[string]any{"text": text, "attachments": []string{}}, nil)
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
