package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"strconv"
	"strings"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

func init() {
	llm.Register(llm.Spec{
		Name: "anthropic", Label: "Anthropic", Hint: "The Anthropic Messages API.", Order: 50,
		Auth: func(h http.Header, key string) { h.Set("x-api-key", key) },
		New:  func(c *llm.Client) llm.Backend { return &anthropicBackend{c: c} },
	})
}

// The Messages API, and the version of it every request names. This version
// takes no sampling fields, so temperature, top_p and top_k are never sent.
const (
	messagesPath     = "/v1/messages"
	anthropicVersion = "2026-10-21"
)

// anthropicBackend speaks the Anthropic Messages API. The model list carries
// each model's window and output limit, the conversation travels as content
// blocks with the system prompt in a field of its own, and the reply arrives
// as named block events.
type anthropicBackend struct{ c *llm.Client }

func anthropicHeader() http.Header {
	h := http.Header{}
	h.Set("anthropic-version", anthropicVersion)
	return h
}

// anthropicModel is one entry of GET /v1/models, or the body of
// GET /v1/models/{id}.
type anthropicModel struct {
	ID             *string `json:"id"`
	MaxInputTokens *int    `json:"max_input_tokens"`
	MaxTokens      *int    `json:"max_tokens"`
	Capabilities   *struct {
		ImageInput *supported `json:"image_input"`
		Thinking   *struct {
			Types *struct {
				Disabled *supported `json:"disabled"`
			} `json:"types"`
		} `json:"thinking"`
		Effort map[string]json.RawMessage `json:"effort"`
	} `json:"capabilities"`
}

// supported is a leaf of the capability tree.
type supported struct {
	Supported *bool `json:"supported"`
}

func (s *supported) yes() bool { return s != nil && deref(s.Supported) }

// efforts are the harness's levels the model takes, read from its
// capabilities: off where thinking can be disabled, and each named level the
// effort tree supports. Nil when the entry carries no capabilities.
func (m anthropicModel) efforts() []llm.Effort {
	c := m.Capabilities
	if c == nil || c.Thinking == nil || c.Effort == nil {
		return nil
	}
	out := []llm.Effort{llm.EffortAuto}
	if c.Thinking.Types != nil && c.Thinking.Types.Disabled.yes() {
		out = append(out, llm.EffortOff)
	}
	for _, e := range []llm.Effort{llm.EffortLow, llm.EffortMedium, llm.EffortHigh, llm.EffortXHigh} {
		var leaf supported
		if json.Unmarshal(c.Effort[string(e)], &leaf) == nil && leaf.yes() {
			out = append(out, e)
		}
	}
	return out
}

func (m anthropicModel) toModel() llm.Model {
	out := llm.Model{ID: deref(m.ID), Status: llm.StatusLoaded}
	if n := deref(m.MaxInputTokens); n > 0 {
		out.CtxHint, out.CtxSource = n, "models"
	}
	out.Modalities = []string{"text"}
	if m.Capabilities != nil && m.Capabilities.ImageInput.yes() {
		out.Modalities = append(out.Modalities, "image")
	}
	out.Efforts = m.efforts()
	return out
}

// maxModelPages bounds how far the model list is followed, so a server that
// always says there is more cannot hold the request forever.
const maxModelPages = 20

// Models lists every model the key may use, following the pages the list is
// served in. Every model can answer, so none is reported as waiting to load.
func (b *anthropicBackend) Models(ctx context.Context) ([]llm.Model, error) {
	var out []llm.Model
	after := ""
	for range maxModelPages {
		q := url.Values{}
		q.Set("limit", "1000")
		if after != "" {
			q.Set("after_id", after)
		}
		var page struct {
			Data    []anthropicModel `json:"data"`
			HasMore *bool            `json:"has_more"`
			LastID  *string          `json:"last_id"`
		}
		if err := b.c.GetJSON(ctx, "models", "", b.c.BaseURL+modelsPath+"?"+q.Encode(), anthropicHeader(), &page); err != nil {
			return nil, err
		}
		for _, m := range page.Data {
			if deref(m.ID) != "" {
				out = append(out, m.toModel())
			}
		}
		after = deref(page.LastID)
		if !deref(page.HasMore) || after == "" {
			break
		}
	}
	return out, nil
}

// Detect asks for the model list, which is all the API says about itself.
func (b *anthropicBackend) Detect(ctx context.Context) (llm.Info, error) {
	if _, err := b.Models(ctx); err != nil {
		return llm.Info{Mode: llm.ModeUnknown}, err
	}
	return llm.Info{Mode: llm.ModeList}, nil
}

// model reads one model's entry. Naming a model here loads nothing.
func (b *anthropicBackend) model(ctx context.Context, op, model string) (anthropicModel, error) {
	if model == "" {
		return anthropicModel{}, &llm.Error{Kind: llm.KindBadRequest, Op: op,
			Message: "No model was named: pick one from the model list"}
	}
	var m anthropicModel
	err := b.c.GetJSON(ctx, op, model, b.c.BaseURL+modelsPath+"/"+url.PathEscape(model), anthropicHeader(), &m)
	return m, err
}

// Props reports the context window. The chat template is the API's business,
// so no capability is claimed.
func (b *anthropicBackend) Props(ctx context.Context, model string) (llm.Props, error) {
	m, err := b.model(ctx, "props", model)
	if err != nil {
		return llm.Props{}, err
	}
	return llm.Props{Model: fallback(deref(m.ID), model), NCtx: deref(m.MaxInputTokens)}, nil
}

// Prepare has nothing to start, so it reports what the model entry says.
func (b *anthropicBackend) Prepare(ctx context.Context, model string) (llm.Ready, error) {
	p, err := b.Props(ctx, model)
	if err != nil {
		return llm.Ready{}, err
	}
	return p.Ready("models"), nil
}

// Chat streams one turn. The API requires an output limit, so a request that
// sets none takes the model's own, read from its entry.
func (b *anthropicBackend) Chat(ctx context.Context, req llm.ChatRequest, on func(llm.Event) error) (llm.Result, error) {
	limit := req.MaxTokens
	if limit <= 0 {
		m, err := b.model(ctx, "chat", req.Model)
		if err != nil {
			return llm.Result{}, err
		}
		if limit = deref(m.MaxTokens); limit <= 0 {
			return llm.Result{}, &llm.Error{Kind: llm.KindBadRequest, Op: "chat",
				Message: "Model " + strconv.Quote(req.Model) + " has no output limit on " + b.c.BaseURL + ": set Max tokens in the agent settings"}
		}
	}
	body, err := buildAnthropicBody(req, limit)
	if err != nil {
		return llm.Result{}, llm.BuildError(err)
	}
	res, err := b.c.Stream(ctx, messagesPath, body, anthropicHeader(), req.Model, newAnthropicState(), on)
	return res, llm.MarkOverflow(err, anthropicOverflow)
}

// anthropicOverflow recognises the API's refusal of a prompt longer than the
// model's window, which it states only in the message.
func anthropicOverflow(body string) bool {
	return strings.Contains(errorField(body, "message"), "prompt is too long")
}

// AnswerNow has nothing to ask: the API cannot end a reply's thinking.
func (b *anthropicBackend) AnswerNow(context.Context, string) (bool, error) {
	return false, nil
}

// buildAnthropicBody renders the wire request. Thinking is adaptive with a
// readable summary, and its depth is the effort; off asks for none, and a
// model that cannot think less refuses the request. Auto sends neither field.
// The whole prompt is marked for caching, so each turn reads the turns before
// it from the cache.
func buildAnthropicBody(req llm.ChatRequest, maxTokens int) ([]byte, error) {
	system, msgs := toAnthropicMessages(req.Messages)
	body := map[string]any{
		"model":         req.Model,
		"max_tokens":    maxTokens,
		"messages":      msgs,
		"stream":        true,
		"cache_control": map[string]any{"type": "ephemeral"},
	}
	if system != "" {
		body["system"] = system
	}
	if len(req.Tools) > 0 {
		tools := make([]map[string]any, 0, len(req.Tools))
		for _, t := range req.Tools {
			tools = append(tools, map[string]any{
				"name":         t.Function.Name,
				"description":  t.Function.Description,
				"input_schema": t.Function.Parameters,
			})
		}
		body["tools"] = tools
		body["tool_choice"] = map[string]any{"type": "auto"}
	}
	switch req.Effort {
	case llm.EffortAuto:
	case llm.EffortOff:
		body["thinking"] = map[string]any{"type": "disabled"}
	default:
		body["thinking"] = map[string]any{"type": "adaptive", "display": "summarized"}
		body["output_config"] = map[string]any{"effort": string(req.Effort)}
	}
	return json.Marshal(body)
}

// toAnthropicMessages lifts the system messages into the system field and
// turns the rest into content blocks. A tool result is a block of a user
// message, so consecutive results and the user text after them share one.
// An assistant reply this backend recorded is sent as recorded, which is the
// only way its thinking goes back: the API takes thinking only with the
// signature it was produced under.
func toAnthropicMessages(msgs []llm.Message) (string, []map[string]any) {
	var system strings.Builder
	var out []map[string]any
	add := func(role string, blocks []any) {
		if len(blocks) == 0 {
			return
		}
		if n := len(out); n > 0 && out[n-1]["role"] == role {
			out[n-1]["content"] = append(out[n-1]["content"].([]any), blocks...)
			return
		}
		out = append(out, map[string]any{"role": role, "content": blocks})
	}
	for _, m := range msgs {
		switch m.Role {
		case "system":
			if system.Len() > 0 {
				system.WriteString("\n\n")
			}
			system.WriteString(m.Content)
		case "tool":
			add("user", []any{map[string]any{
				"type":        "tool_result",
				"tool_use_id": m.ToolCallID,
				"content":     anthropicContent(m),
			}})
		case "assistant":
			if recorded := replayedBlocks(m.Replay); len(recorded) > 0 {
				add("assistant", recorded)
				continue
			}
			var blocks []any
			if m.Content != "" {
				blocks = append(blocks, map[string]any{"type": "text", "text": m.Content})
			}
			for _, tc := range m.ToolCalls {
				blocks = append(blocks, map[string]any{
					"type":  "tool_use",
					"id":    tc.ID,
					"name":  tc.Function.Name,
					"input": toolInput(tc.Function.Arguments),
				})
			}
			add("assistant", blocks)
		default:
			add("user", anthropicContent(m))
		}
	}
	return system.String(), out
}

// toolInput is a call's arguments as the object the API expects. Arguments
// that are not a JSON object are sent as an empty one.
func toolInput(args string) json.RawMessage {
	trimmed := strings.TrimSpace(args)
	var obj map[string]json.RawMessage
	if json.Unmarshal([]byte(trimmed), &obj) != nil || obj == nil {
		return json.RawMessage("{}")
	}
	return json.RawMessage(trimmed)
}

// anthropicContent is a message as content blocks. Images and PDFs travel as
// base64 sources; a part the API has no block for is left out.
func anthropicContent(m llm.Message) []any {
	if len(m.Parts) == 0 {
		if m.Content == "" {
			return nil
		}
		return []any{map[string]any{"type": "text", "text": m.Content}}
	}
	var out []any
	for _, p := range m.Parts {
		switch {
		case p.Type == "text":
			if p.Text != "" {
				out = append(out, map[string]any{"type": "text", "text": p.Text})
			}
		case p.ImageURL != nil:
			if mime, data, ok := splitDataURI(p.ImageURL.URL); ok {
				out = append(out, map[string]any{"type": "image",
					"source": map[string]any{"type": "base64", "media_type": mime, "data": data}})
			}
		case p.File != nil:
			if mime, data, ok := splitDataURI(p.File.FileData); ok && mime == "application/pdf" {
				out = append(out, map[string]any{"type": "document", "title": p.File.Filename,
					"source": map[string]any{"type": "base64", "media_type": mime, "data": data}})
			}
		}
	}
	return out
}

// splitDataURI reads "data:<mime>;base64,<data>".
func splitDataURI(uri string) (mime, data string, ok bool) {
	rest, found := strings.CutPrefix(uri, "data:")
	if !found {
		return "", "", false
	}
	head, data, found := strings.Cut(rest, ",")
	mime, enc, _ := strings.Cut(head, ";")
	if !found || enc != "base64" || mime == "" {
		return "", "", false
	}
	return mime, data, true
}

// anthropicReplay is what this backend records of a reply that thought: every
// content block as the API sent it, signatures included. The protocol name
// keeps another backend's record from being read as one.
type anthropicReplay struct {
	Protocol string            `json:"protocol"`
	Content  []json.RawMessage `json:"content"`
}

// replayedBlocks is the recorded content of a reply, or nil when the record
// is absent or was not written by this backend.
func replayedBlocks(raw json.RawMessage) []any {
	if len(raw) == 0 {
		return nil
	}
	var r anthropicReplay
	if json.Unmarshal(raw, &r) != nil || r.Protocol != "anthropic" {
		return nil
	}
	out := make([]any, 0, len(r.Content))
	for _, b := range r.Content {
		out = append(out, b)
	}
	return out
}

// recorded is one content block as it is gathered from the stream. A block
// type this backend does not take apart is kept as it opened.
type recorded struct {
	kind      string
	raw       json.RawMessage
	text      strings.Builder
	thinking  strings.Builder
	signature strings.Builder
	input     strings.Builder
	id, name  string
	data      string
	start     json.RawMessage
}

func (r *recorded) block() any {
	switch r.kind {
	case "text":
		return map[string]any{"type": "text", "text": r.text.String()}
	case "thinking":
		return map[string]any{"type": "thinking", "thinking": r.thinking.String(), "signature": r.signature.String()}
	case "redacted_thinking":
		return map[string]any{"type": "redacted_thinking", "data": r.data}
	case "tool_use":
		in := r.input.String()
		if strings.TrimSpace(in) == "" {
			in = string(r.start)
		}
		return map[string]any{"type": "tool_use", "id": r.id, "name": r.name, "input": toolInput(in)}
	}
	return r.raw
}

// anthropicState folds a Messages stream into a Result. Every block is opened
// at an index, filled by deltas and closed; a tool call is a block of its own,
// numbered among the calls in the order they open.
type anthropicState struct {
	res       llm.Result
	content   strings.Builder
	reasoning strings.Builder
	calls     map[int]int
	acc       []*partial
	usage     llm.Usage
	cached    *int
	sawUsage  bool
	fail      *llm.Error
	blocks    map[int]*recorded
	order     []int
	thought   bool
}

func newAnthropicState() *anthropicState {
	return &anthropicState{calls: map[int]int{}, blocks: map[int]*recorded{}}
}

func (s *anthropicState) Drop() { s.res.Dropped++ }

func (s *anthropicState) Failure() error {
	if s.fail == nil {
		return nil
	}
	return s.fail
}

type anthropicEvent struct {
	Type         *string            `json:"type"`
	Index        *int               `json:"index"`
	Message      *anthropicMessage  `json:"message"`
	ContentBlock *anthropicBlock    `json:"content_block"`
	Delta        *anthropicDelta    `json:"delta"`
	Usage        *anthropicUsage    `json:"usage"`
	Error        *anthropicErrorObj `json:"error"`
}

type anthropicMessage struct {
	Content    []anthropicBlock `json:"content"`
	StopReason *string          `json:"stop_reason"`
	Usage      *anthropicUsage  `json:"usage"`
}

type anthropicBlock struct {
	Type      *string         `json:"type"`
	ID        *string         `json:"id"`
	Name      *string         `json:"name"`
	Text      *string         `json:"text"`
	Thinking  *string         `json:"thinking"`
	Signature *string         `json:"signature"`
	Data      *string         `json:"data"`
	Input     json.RawMessage `json:"input"`
}

type anthropicDelta struct {
	Type        *string `json:"type"`
	Text        *string `json:"text"`
	Thinking    *string `json:"thinking"`
	PartialJSON *string `json:"partial_json"`
	Signature   *string `json:"signature"`
	StopReason  *string `json:"stop_reason"`
}

type anthropicUsage struct {
	InputTokens              *int `json:"input_tokens"`
	OutputTokens             *int `json:"output_tokens"`
	CacheReadInputTokens     *int `json:"cache_read_input_tokens"`
	CacheCreationInputTokens *int `json:"cache_creation_input_tokens"`
}

type anthropicErrorObj struct {
	Type    *string `json:"type"`
	Message *string `json:"message"`
}

// Dispatch decodes one frame. The stream ends with message_stop, or with an
// error event.
func (s *anthropicState) Dispatch(payload []byte, on func(llm.Event) error) (bool, error) {
	text := strings.TrimSpace(string(payload))
	if !strings.HasPrefix(text, "{") {
		s.Drop()
		return false, nil
	}
	var e anthropicEvent
	if err := json.Unmarshal([]byte(text), &e); err != nil {
		s.Drop()
		return false, nil
	}
	s.res.Chunks++
	if deref(e.Type) == "content_block_start" {
		var raw struct {
			ContentBlock json.RawMessage `json:"content_block"`
		}
		_ = json.Unmarshal([]byte(text), &raw)
		s.record(deref(e.Index), raw.ContentBlock)
	}
	return s.apply(&e, on)
}

// record opens the copy of one block that the reply's record is built from.
func (s *anthropicState) record(index int, raw json.RawMessage) {
	var b anthropicBlock
	if json.Unmarshal(raw, &b) != nil {
		return
	}
	r := &recorded{kind: deref(b.Type), raw: raw, id: deref(b.ID), name: deref(b.Name),
		data: deref(b.Data), start: b.Input}
	r.text.WriteString(deref(b.Text))
	r.thinking.WriteString(deref(b.Thinking))
	r.signature.WriteString(deref(b.Signature))
	if r.kind == "thinking" || r.kind == "redacted_thinking" {
		s.thought = true
	}
	if _, seen := s.blocks[index]; !seen {
		s.order = append(s.order, index)
	}
	s.blocks[index] = r
}

func (s *anthropicState) apply(e *anthropicEvent, on func(llm.Event) error) (bool, error) {
	switch deref(e.Type) {
	case "message_start":
		if e.Message != nil {
			s.addUsage(e.Message.Usage)
		}
	case "content_block_start":
		if e.ContentBlock != nil {
			return false, s.block(deref(e.Index), *e.ContentBlock, on)
		}
	case "content_block_delta":
		if e.Delta != nil {
			return false, s.delta(deref(e.Index), *e.Delta, on)
		}
	case "message_delta":
		s.addUsage(e.Usage)
		if e.Delta != nil && deref(e.Delta.StopReason) != "" {
			return false, s.finish(deref(e.Delta.StopReason), on)
		}
	case "message_stop":
		return true, s.emitUsage(on)
	case "error":
		msg, kind := "", ""
		if e.Error != nil {
			msg, kind = deref(e.Error.Message), deref(e.Error.Type)
		}
		s.fail = &llm.Error{Kind: llm.KindUpstream, Op: "chat",
			Message: "The model server failed: " + fallback(msg, "no reason given")}
		if kind == "overloaded_error" || kind == "rate_limit_error" {
			s.fail.Kind = llm.KindBusy
			s.fail.Message = "The model server is overloaded: send the message again in a moment (" + fallback(msg, "overloaded") + ")"
		}
		return true, nil
	}
	return false, nil
}

// block opens one content block. A block that arrives whole, as in a reply
// that was not streamed, carries its text or its input here.
func (s *anthropicState) block(index int, b anthropicBlock, on func(llm.Event) error) error {
	switch deref(b.Type) {
	case "text":
		return s.text(deref(b.Text), on)
	case "thinking":
		return s.think(deref(b.Thinking), on)
	case "tool_use":
		n := len(s.acc)
		s.calls[index] = n
		p := &partial{}
		s.acc = append(s.acc, p)
		p.id.WriteString(deref(b.ID))
		p.name.WriteString(deref(b.Name))
		args := ""
		if in := strings.TrimSpace(string(b.Input)); in != "" && in != "{}" && in != "null" {
			args = in
			p.args.WriteString(args)
		}
		return emit(on, llm.Event{Kind: llm.EventToolCall, Index: n,
			ID: p.id.String(), Name: p.name.String(), Arguments: args})
	}
	return nil
}

func (s *anthropicState) delta(index int, d anthropicDelta, on func(llm.Event) error) error {
	if r := s.blocks[index]; r != nil {
		r.text.WriteString(deref(d.Text))
		r.thinking.WriteString(deref(d.Thinking))
		r.signature.WriteString(deref(d.Signature))
		r.input.WriteString(deref(d.PartialJSON))
	}
	switch deref(d.Type) {
	case "text_delta":
		return s.text(deref(d.Text), on)
	case "thinking_delta":
		return s.think(deref(d.Thinking), on)
	case "input_json_delta":
		n, ok := s.calls[index]
		if !ok {
			s.Drop()
			return nil
		}
		p := s.acc[n]
		frag := deref(d.PartialJSON)
		p.args.WriteString(frag)
		return emit(on, llm.Event{Kind: llm.EventToolCall, Index: n,
			ID: p.id.String(), Name: p.name.String(), Arguments: frag})
	}
	return nil
}

func (s *anthropicState) text(t string, on func(llm.Event) error) error {
	if t == "" {
		return nil
	}
	s.content.WriteString(t)
	return emit(on, llm.Event{Kind: llm.EventContent, Text: t})
}

func (s *anthropicState) think(t string, on func(llm.Event) error) error {
	if t == "" {
		return nil
	}
	s.reasoning.WriteString(t)
	return emit(on, llm.Event{Kind: llm.EventReasoning, Text: t})
}

// finish records why the reply stopped, in the harness's names where the API
// has one for the same thing.
func (s *anthropicState) finish(reason string, on func(llm.Event) error) error {
	switch reason {
	case "end_turn", "stop_sequence":
		reason = llm.FinishStop
	case "max_tokens":
		reason = llm.FinishLength
	case "tool_use":
		reason = llm.FinishToolCalls
	}
	s.res.FinishReason = reason
	return emit(on, llm.Event{Kind: llm.EventFinish, FinishReason: reason})
}

// addUsage folds one usage report in. The input counts arrive when the
// message opens and the output count when it closes; a later value for the
// same count replaces the earlier one. The prompt counts the cached part too.
func (s *anthropicState) addUsage(u *anthropicUsage) {
	if u == nil {
		return
	}
	s.sawUsage = true
	if u.InputTokens != nil || u.CacheReadInputTokens != nil || u.CacheCreationInputTokens != nil {
		s.usage.PromptTokens = deref(u.InputTokens) + deref(u.CacheReadInputTokens) + deref(u.CacheCreationInputTokens)
	}
	if u.CacheReadInputTokens != nil {
		n := *u.CacheReadInputTokens
		s.cached = &n
	}
	if u.OutputTokens != nil {
		s.usage.CompletionTokens = *u.OutputTokens
	}
}

func (s *anthropicState) emitUsage(on func(llm.Event) error) error {
	if !s.sawUsage {
		return nil
	}
	u := s.usage
	u.CachedTokens = s.cached
	u.TotalTokens = u.PromptTokens + u.CompletionTokens
	s.res.Usage = &u
	return emit(on, llm.Event{Kind: llm.EventUsage, Usage: &u})
}

// Whole reads a reply from a server that ignored stream:true, which is one
// message holding every block.
func (s *anthropicState) Whole(raw []byte, on func(llm.Event) error) error {
	var m anthropicMessage
	if err := json.Unmarshal(raw, &m); err != nil {
		s.Drop()
		return nil
	}
	var blocks struct {
		Content []json.RawMessage `json:"content"`
	}
	_ = json.Unmarshal(raw, &blocks)
	for i, b := range blocks.Content {
		s.record(i, b)
	}
	s.res.Chunks++
	for i, b := range m.Content {
		if err := s.block(i, b, on); err != nil {
			return err
		}
	}
	s.addUsage(m.Usage)
	if r := deref(m.StopReason); r != "" {
		if err := s.finish(r, on); err != nil {
			return err
		}
	}
	return s.emitUsage(on)
}

func (s *anthropicState) Result() llm.Result {
	res := s.res
	res.Content, res.Reasoning = s.content.String(), s.reasoning.String()
	res.ToolCalls = nil
	for i, p := range s.acc {
		name := p.name.String()
		if name == "" {
			res.Dropped++
			continue
		}
		id := p.id.String()
		if id == "" {
			id = fmt.Sprintf("call_%d", i)
		}
		args := p.args.String()
		if strings.TrimSpace(args) == "" {
			args = "{}"
		}
		res.ToolCalls = append(res.ToolCalls, llm.ToolCall{
			ID: id, Type: "function",
			Function: llm.FunctionCall{Name: name, Arguments: args},
		})
	}
	res.Replay = s.replay()
	return res
}

// replay is the record of a reply that thought. One that did not is rebuilt
// the same from its text and calls, so it needs none.
func (s *anthropicState) replay() json.RawMessage {
	if !s.thought {
		return nil
	}
	r := anthropicReplay{Protocol: "anthropic"}
	for _, i := range s.order {
		b, err := json.Marshal(s.blocks[i].block())
		if err != nil {
			return nil
		}
		r.Content = append(r.Content, b)
	}
	out, err := json.Marshal(r)
	if err != nil {
		return nil
	}
	return out
}
