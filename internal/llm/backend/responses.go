package backend

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"maps"
	"slices"
	"strings"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

// responsesBackend speaks the OpenAI responses endpoint. It lists models the
// same way an OpenAI-compatible server does, and differs entirely in how a
// turn is asked for: the conversation travels as a flat list of input items
// rather than as messages, and the reply arrives as named events rather than
// as completion chunks.
//
// No probe resolves to this backend. An address serving it also serves the
// chat endpoint and the same model list, so which of the two the harness
// should use is a choice, not a discovery.
func init() {
	llm.Register(llm.Spec{
		Name: "responses", Label: "Responses", Hint: "The OpenAI Responses API.", Order: 40,
		Sampling: []string{llm.SampleTemperature, llm.SampleTopP},
		New:      func(c *llm.Client) llm.Backend { return &responsesBackend{c: c} },
	})
}

// responsesPath is the endpoint OpenAI moved generation to.
const responsesPath = "/v1/responses"

type responsesBackend struct{ c *llm.Client }

// Detect reports the protocol it was told to speak. The model list is the
// only thing to ask for, and it says nothing about which endpoint generates.
func (b *responsesBackend) Detect(ctx context.Context) (llm.Info, error) {
	models, err := b.Models(ctx)
	if err != nil {
		return llm.Info{Mode: llm.ModeUnknown}, err
	}
	info := llm.Info{Mode: llm.ModeList}
	if len(models) == 1 {
		info.Model, info.NCtx = models[0].ID, models[0].CtxHint
	}
	return info, nil
}

func (b *responsesBackend) Models(ctx context.Context) ([]llm.Model, error) {
	return listOpenAIModels(ctx, b.c)
}

// Prepare has nothing to start, so it reports what the model list says and
// returns.
func (b *responsesBackend) Prepare(ctx context.Context, model string) (llm.Ready, error) {
	p, err := b.Props(ctx, model)
	if err != nil {
		return llm.Ready{}, err
	}
	return p.Ready("models"), nil
}

func (b *responsesBackend) Props(ctx context.Context, model string) (llm.Props, error) {
	return openAIProps(ctx, b.c, model)
}

// Chat streams one turn. The reply is decoded by responsesState, since the
// frames this endpoint sends are named events rather than completion chunks.
func (b *responsesBackend) Chat(ctx context.Context, req llm.ChatRequest, on func(llm.Event) error) (llm.Result, error) {
	origin := replayOrigin(b.c.BaseURL, b.c.Token, req.Model)
	req.Messages = ownReplays(req.Messages, origin)
	body, err := buildResponsesBody(req)
	if err != nil {
		return llm.Result{}, llm.BuildError(err)
	}
	st := newResponsesState()
	st.origin = origin
	res, err := b.c.Stream(ctx, responsesPath, body, nil, req.Model, st, on)
	return res, llm.MarkOverflow(err, openAIOverflow)
}

// buildResponsesBody renders the wire request. Thinking travels as an effort
// on a reasoning object; the levels are the API's own apart from off, which
// is its "none". Auto sends no reasoning object, which for a model that
// reasons by default is not the same as off.
//
// A summary is asked for whenever thinking is. This endpoint never returns the
// thinking itself: the reasoning items it sends back are opaque, and a summary
// is the only readable form of it there is. Some accounts and models produce
// none even when asked, and the turn is no worse for it.
//
// The turn is never stored: store is false and every item is sent again each
// time, so the harness holds the conversation and the endpoint holds nothing.
func buildResponsesBody(req llm.ChatRequest) ([]byte, error) {
	instructions, input := toResponsesInput(req.Messages)
	body := map[string]any{
		"model":  req.Model,
		"input":  input,
		"stream": true,
		"store":  false,
	}
	if instructions != "" {
		body["instructions"] = instructions
	}
	if len(req.Tools) > 0 {
		body["tools"] = toResponsesTools(req.Tools)
		body["tool_choice"] = "auto"
	}
	// The cap is named for the output rather than for the completion, and it
	// counts the thinking a reasoning model does before it answers.
	if req.MaxTokens > 0 {
		body["max_output_tokens"] = req.MaxTokens
	}
	if req.Temperature != nil {
		body["temperature"] = *req.Temperature
	}
	if req.TopP != nil {
		body["top_p"] = *req.TopP
	}
	switch req.Effort {
	case llm.EffortAuto:
	case llm.EffortOff:
		body["reasoning"] = map[string]any{"effort": "none"}
	default:
		body["reasoning"] = map[string]any{"effort": string(req.Effort), "summary": "auto"}
		// The client manages the history, so the thinking has to come back in
		// a form that can be sent again.
		body["include"] = []string{"reasoning.encrypted_content"}
	}
	return json.Marshal(body)
}

// toResponsesTools flattens a tool. This endpoint puts the name and the
// schema on the tool itself rather than inside a function object.
func toResponsesTools(tools []llm.Tool) []map[string]any {
	out := make([]map[string]any, 0, len(tools))
	for _, t := range tools {
		out = append(out, map[string]any{
			"type":        "function",
			"name":        t.Function.Name,
			"description": t.Function.Description,
			"parameters":  t.Function.Parameters,
		})
	}
	return out
}

// toResponsesInput turns the conversation into the flat list of items this
// endpoint takes, and lifts the system message out of it: the endpoint has a
// field of its own for that and no system role in the list.
//
// A call and its result are items in their own right rather than parts of an
// assistant and a tool message, so an assistant turn that both spoke and
// called becomes two items.
func toResponsesInput(msgs []llm.Message) (string, []map[string]any) {
	var instructions strings.Builder
	items := make([]map[string]any, 0, len(msgs))
	for _, m := range msgs {
		switch m.Role {
		case "system":
			if instructions.Len() > 0 {
				instructions.WriteString("\n\n")
			}
			instructions.WriteString(m.Content)
		case "tool":
			items = append(items, map[string]any{
				"type":    "function_call_output",
				"call_id": m.ToolCallID,
				"output":  userContent(m),
			})
		case "assistant":
			items = append(items, assistantItems(m)...)
		default:
			items = append(items, map[string]any{"role": m.Role, "content": userContent(m)})
		}
	}
	return instructions.String(), items
}

// assistantItems is one reply as items: its text, then its calls, with the
// recorded thinking where it stood among them. The text and the calls always
// come from the message, so what goes back is what the session holds, whatever
// the record says.
func assistantItems(m llm.Message) []map[string]any {
	var out, held []map[string]any
	add := func(item map[string]any) {
		out = append(append(out, held...), item)
		held = nil
	}
	rest := m.Content
	addText := func(n int) {
		if n > 0 {
			add(map[string]any{
				"role":    "assistant",
				"content": []map[string]any{{"type": "output_text", "text": rest[:n]}},
			})
			rest = rest[n:]
		}
	}
	sent := make([]bool, len(m.ToolCalls))
	addCall := func(i int) {
		if tc := m.ToolCalls[i]; !sent[i] {
			sent[i] = true
			add(map[string]any{
				"type":      "function_call",
				"call_id":   tc.ID,
				"name":      tc.Function.Name,
				"arguments": tc.Function.Arguments,
			})
		}
	}
	slots := readReplay(m.Replay).Slots
	recorded := 0
	for _, slot := range slots {
		recorded += slot.Text
	}
	if recorded > len(m.Content) {
		// The record is of a longer text, so where the thinking stood in this
		// one is unknown.
		slots = nil
	}
	for _, slot := range slots {
		switch {
		case slot.Reasoning != nil:
			held = append(held, slot.Reasoning)
		case slot.Call != "":
			for i := range m.ToolCalls {
				if m.ToolCalls[i].ID == slot.Call {
					addCall(i)
				}
			}
		default:
			addText(slot.Text)
		}
	}
	// What the record does not place follows it. Thinking that nothing comes
	// after is left out, since the endpoint takes it only ahead of an item.
	addText(len(rest))
	for i := range m.ToolCalls {
		addCall(i)
	}
	return out
}

// responsesReplay is what this backend records of a reply that thought: the
// reasoning items as the endpoint sent them, and where the text and the calls
// stood among them. Origin is who can read the items back.
type responsesReplay struct {
	Protocol string       `json:"protocol"`
	Origin   string       `json:"origin"`
	Slots    []replaySlot `json:"slots"`
}

// replaySlot is one output item: a reasoning item, a call by its id, or so many
// bytes of the text.
type replaySlot struct {
	Reasoning map[string]any `json:"reasoning,omitempty"`
	Call      string         `json:"call,omitempty"`
	Text      int            `json:"text,omitempty"`
}

// readReplay is a reply's record, or an empty one when there is none or
// another backend wrote it.
func readReplay(raw json.RawMessage) responsesReplay {
	var r responsesReplay
	if len(raw) == 0 || json.Unmarshal(raw, &r) != nil || r.Protocol != "responses" {
		return responsesReplay{}
	}
	return r
}

// replayOrigin names the server, the account and the model a reply came from
// without holding any of them. Encrypted thinking is only readable there.
func replayOrigin(url, token, model string) string {
	sum := sha256.Sum256([]byte(url + "\x00" + token + "\x00" + model))
	return hex.EncodeToString(sum[:8])
}

// ownReplays is the messages without the records another origin wrote, so a
// conversation moved to another server or model sends its text and calls alone.
func ownReplays(msgs []llm.Message, origin string) []llm.Message {
	out := slices.Clone(msgs)
	for i := range out {
		if len(out[i].Replay) > 0 && readReplay(out[i].Replay).Origin != origin {
			out[i].Replay = nil
		}
	}
	return out
}

// userContent is the text of a message, or its parts. A call's output takes
// the same parts as a message does. The part types are this endpoint's own:
// text, image_url, file and video_url are input_text, input_image, input_file
// and input_video here.
func userContent(m llm.Message) any {
	if len(m.Parts) == 0 {
		return m.Content
	}
	out := make([]map[string]any, 0, len(m.Parts))
	for _, p := range m.Parts {
		switch {
		case p.Type == "text":
			out = append(out, map[string]any{"type": "input_text", "text": p.Text})
		case p.ImageURL != nil:
			out = append(out, map[string]any{"type": "input_image", "image_url": p.ImageURL.URL})
		case p.File != nil:
			out = append(out, map[string]any{"type": "input_file", "filename": p.File.Filename, "file_data": p.File.FileData})
		case p.VideoURL != nil:
			out = append(out, map[string]any{"type": "input_video", "video_url": p.VideoURL.URL})
		}
	}
	return out
}

// responsesState folds a responses stream into a Result. The endpoint names
// every frame, so there is no accumulating of deltas by index: an item is
// announced, its fragments arrive, and it is closed.
//
// A call has two ids. The item id is what its argument fragments carry, the
// call id is what the result has to be sent back under, and the closing
// summary names only the second. Calls are gathered under the call id, with
// byItem carrying the first to the second, so a stream and its summary
// describing the same call produce one call rather than two.
type responsesState struct {
	res       llm.Result
	content   strings.Builder
	reasoning strings.Builder
	acc       map[string]*partial
	byItem    map[string]string
	order     []string
	fail      *llm.Error
	// slots are the closed output items by their place in the reply.
	slots  map[int]replaySlot
	origin string
	// told are the items whose thinking came as fragments, so the closing frame
	// does not add it twice. A fragment that names no item is under -1.
	told map[int]bool
}

func newResponsesState() *responsesState {
	return &responsesState{acc: map[string]*partial{}, byItem: map[string]string{}, slots: map[int]replaySlot{}, told: map[int]bool{}}
}

func (s *responsesState) Drop() { s.res.Dropped++ }

func (s *responsesState) Failure() error {
	if s.fail == nil {
		return nil
	}
	return s.fail
}

// responseEvent is one named frame. Only the fields the harness reads are
// named; the endpoint sends a good deal more.
type responseEvent struct {
	Type       string          `json:"type"`
	Index      *int            `json:"output_index"`
	Delta      *string         `json:"delta"`
	ItemID     *string         `json:"item_id"`
	Item       *responseItem   `json:"item"`
	Response   *responseObject `json:"response"`
	Message    *string         `json:"message"`
	Code       *string         `json:"code"`
	OutputText *string         `json:"text"`
}

type responseItem struct {
	ID        *string `json:"id"`
	Type      *string `json:"type"`
	CallID    *string `json:"call_id"`
	Name      *string `json:"name"`
	Arguments *string `json:"arguments"`
}

// recordItem keeps one closed output item for the record of the reply. A place
// already filled stays as it is: the closing frame of an item is the one that
// carries its encrypted form. Thinking that came with neither that nor its text
// cannot be sent again, since nothing was stored under its id.
func (s *responsesState) recordItem(at int, raw json.RawMessage, on func(llm.Event) error) error {
	type part struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	var item struct {
		Type      string  `json:"type"`
		CallID    string  `json:"call_id"`
		Encrypted *string `json:"encrypted_content"`
		Content   []part  `json:"content"`
		Summary   []part  `json:"summary"`
	}
	if _, ok := s.slots[at]; ok || json.Unmarshal(raw, &item) != nil {
		return nil
	}
	text := ""
	for _, c := range item.Content {
		if item.Type != "message" || c.Type == "output_text" {
			text += c.Text
		}
	}
	switch item.Type {
	case "message":
		s.slots[at] = replaySlot{Text: len(text)}
	case "function_call":
		if item.CallID != "" {
			s.slots[at] = replaySlot{Call: item.CallID}
		}
	case "reasoning":
		var whole map[string]any
		if (deref(item.Encrypted) != "" || text != "") && json.Unmarshal(raw, &whole) == nil {
			s.slots[at] = replaySlot{Reasoning: whole}
		}
		if text == "" {
			for _, c := range item.Summary {
				text += c.Text
			}
		}
		if text != "" && !s.told[at] && !s.told[-1] {
			s.told[at] = true
			s.reasoning.WriteString(text)
			return emit(on, llm.Event{Kind: llm.EventReasoning, Text: text})
		}
	}
	return nil
}

// replay is the record of a reply that thought. One that did not is rebuilt
// the same from its text and calls, so it needs none.
func (s *responsesState) replay() json.RawMessage {
	r := responsesReplay{Protocol: "responses", Origin: s.origin}
	thought := false
	for _, at := range slices.Sorted(maps.Keys(s.slots)) {
		r.Slots = append(r.Slots, s.slots[at])
		thought = thought || s.slots[at].Reasoning != nil
	}
	if !thought {
		return nil
	}
	out, err := json.Marshal(r)
	if err != nil {
		return nil
	}
	return out
}

type responseObject struct {
	Status            *string          `json:"status"`
	Output            []responseOutput `json:"output"`
	Usage             *responsesUsage  `json:"usage"`
	IncompleteDetails *struct {
		Reason *string `json:"reason"`
	} `json:"incomplete_details"`
	Error *struct {
		Message *string `json:"message"`
		Code    *string `json:"code"`
	} `json:"error"`
}

type responseOutput struct {
	raw       json.RawMessage
	Type      *string `json:"type"`
	CallID    *string `json:"call_id"`
	Name      *string `json:"name"`
	Arguments *string `json:"arguments"`
	Content   []struct {
		Type *string `json:"type"`
		Text *string `json:"text"`
	} `json:"content"`
}

// UnmarshalJSON keeps the item as it came beside the fields read here, since
// thinking is sent back whole.
func (o *responseOutput) UnmarshalJSON(raw []byte) error {
	type fields responseOutput
	if err := json.Unmarshal(raw, (*fields)(o)); err != nil {
		return err
	}
	o.raw = slices.Clone(raw)
	return nil
}

type responsesUsage struct {
	InputTokens        *int `json:"input_tokens"`
	InputTokensDetails *struct {
		CachedTokens *int `json:"cached_tokens"`
	} `json:"input_tokens_details"`
	OutputTokens *int `json:"output_tokens"`
	TotalTokens  *int `json:"total_tokens"`
}

func (u *responsesUsage) toUsage() *llm.Usage {
	if u == nil {
		return nil
	}
	out := &llm.Usage{
		PromptTokens:     deref(u.InputTokens),
		CompletionTokens: deref(u.OutputTokens),
		TotalTokens:      deref(u.TotalTokens),
	}
	if u.InputTokensDetails != nil {
		out.CachedTokens = u.InputTokensDetails.CachedTokens
	}
	return out
}

// udispatch decodes one named frame. The endpoint closes the stream with a
// completed, failed or incomplete response rather than with a sentinel, so
// there is no [DONE] to wait for.
func (s *responsesState) Dispatch(payload []byte, on func(llm.Event) error) (bool, error) {
	text := strings.TrimSpace(string(payload))
	if text == "[DONE]" {
		return true, nil
	}
	if !strings.HasPrefix(text, "{") {
		s.Drop()
		return false, nil
	}
	var e responseEvent
	if err := json.Unmarshal([]byte(text), &e); err != nil {
		s.Drop()
		return false, nil
	}
	s.res.Chunks++
	if e.Type == "response.output_item.done" && e.Index != nil {
		var closed struct {
			Item json.RawMessage `json:"item"`
		}
		if json.Unmarshal([]byte(text), &closed) == nil {
			if err := s.recordItem(*e.Index, closed.Item, on); err != nil {
				return true, err
			}
		}
	}
	return s.apply(&e, on)
}

func (s *responsesState) apply(e *responseEvent, on func(llm.Event) error) (bool, error) {
	switch e.Type {
	case "response.output_text.delta":
		t := deref(e.Delta)
		if t == "" {
			return false, nil
		}
		s.content.WriteString(t)
		return false, emit(on, llm.Event{Kind: llm.EventContent, Text: t})

	// Thinking arrives as a summary, and only when the account may see one, or
	// as its text from a server that sends that. Either is the reasoning of the
	// turn.
	case "response.reasoning_summary_text.delta", "response.reasoning_text.delta":
		t := deref(e.Delta)
		if t == "" {
			return false, nil
		}
		if e.Index != nil {
			s.told[*e.Index] = true
		} else {
			s.told[-1] = true
		}
		s.reasoning.WriteString(t)
		return false, emit(on, llm.Event{Kind: llm.EventReasoning, Text: t})

	case "response.output_item.added", "response.output_item.done":
		if e.Item == nil || deref(e.Item.Type) != "function_call" {
			return false, nil
		}
		// Both frames carry the whole item, so the closing one fills anything
		// the fragments never brought.
		key, p := s.open(deref(e.ItemID), deref(e.Item.ID), deref(e.Item.CallID))
		appendOnce(&p.id, fallback(deref(e.Item.CallID), key))
		appendOnce(&p.name, deref(e.Item.Name))
		if p.args.Len() == 0 {
			p.args.WriteString(deref(e.Item.Arguments))
		}
		return false, nil

	case "response.function_call_arguments.delta":
		key, p := s.open(deref(e.ItemID), "", "")
		args := deref(e.Delta)
		p.args.WriteString(args)
		return false, emit(on, llm.Event{Kind: llm.EventToolCall, Index: s.indexOf(key),
			ID: p.id.String(), Name: p.name.String(), Arguments: args})

	case "response.completed", "response.incomplete":
		return true, s.finish(e.Response, on)

	case "response.failed", "error":
		msg := deref(e.Message)
		if e.Response != nil && e.Response.Error != nil {
			msg = deref(e.Response.Error.Message)
		}
		s.fail = &llm.Error{Kind: llm.KindUpstream, Op: "chat",
			Message: "The model server failed: " + fallback(msg, "no reason given")}
		return true, nil
	}
	return false, nil
}

// finish reads the closing frame: the usage of the turn, why it stopped, and
// any item the deltas did not carry.
func (s *responsesState) finish(r *responseObject, on func(llm.Event) error) error {
	if r == nil {
		return nil
	}
	// The text comes in fragments, or whole here when none were sent.
	if s.content.Len() == 0 {
		for _, o := range r.Output {
			for _, c := range o.Content {
				if deref(c.Type) == "output_text" && deref(c.Text) != "" {
					s.content.WriteString(deref(c.Text))
					if err := emit(on, llm.Event{Kind: llm.EventContent, Text: deref(c.Text)}); err != nil {
						return err
					}
				}
			}
		}
	}
	for i, o := range r.Output {
		if err := s.recordItem(i, o.raw, on); err != nil {
			return err
		}
		if deref(o.Type) != "function_call" {
			continue
		}
		key, p := s.open("", "", deref(o.CallID))
		appendOnce(&p.id, fallback(deref(o.CallID), key))
		appendOnce(&p.name, deref(o.Name))
		if p.args.Len() == 0 {
			p.args.WriteString(deref(o.Arguments))
		}
	}
	// A turn that stopped short says so on the response rather than on a
	// choice, and the endpoint's name for running out of room is the limit's.
	reason := llm.FinishStop
	if len(s.acc) > 0 {
		reason = llm.FinishToolCalls
	}
	if r.IncompleteDetails != nil && deref(r.IncompleteDetails.Reason) != "" {
		reason = deref(r.IncompleteDetails.Reason)
		if reason == "max_output_tokens" {
			reason = llm.FinishLength
		}
	}
	s.res.FinishReason = reason
	if err := emit(on, llm.Event{Kind: llm.EventFinish, FinishReason: reason}); err != nil {
		return err
	}
	if u := r.Usage.toUsage(); u != nil {
		s.res.Usage = u
		return emit(on, llm.Event{Kind: llm.EventUsage, Usage: u})
	}
	return nil
}

// uwhole reads a reply from a server that ignored stream:true, which is one
// response object holding every item at once.
func (s *responsesState) Whole(raw []byte, on func(llm.Event) error) error {
	var r responseObject
	if err := json.Unmarshal(raw, &r); err != nil {
		s.Drop()
		return nil
	}
	s.res.Chunks++
	return s.finish(&r, on)
}

// open is the accumulator for one call, under the call id when it is known
// and under the item id until it is. A frame naming both binds the two, so a
// later frame naming either finds what the other one started.
func (s *responsesState) open(itemID, altItemID, callID string) (string, *partial) {
	item := fallback(itemID, altItemID)
	key := callID
	if key == "" {
		key = s.byItem[item]
	}
	if key == "" {
		key = item
	}
	if item != "" && s.byItem[item] == "" {
		s.byItem[item] = key
		// The fragments arrived before the call id did, so what they were
		// gathered under becomes what the call is known by.
		if p := s.acc[item]; p != nil && item != key {
			s.rekey(item, key)
		}
	}
	if p := s.acc[key]; p != nil {
		return key, p
	}
	p := &partial{}
	s.acc[key] = p
	s.order = append(s.order, key)
	return key, p
}

// rekey moves an accumulator from the item id it was started under to the
// call id, keeping its place in the order.
func (s *responsesState) rekey(from, to string) {
	s.acc[to] = s.acc[from]
	delete(s.acc, from)
	for i, k := range s.order {
		if k == from {
			s.order[i] = to
		}
	}
}

func (s *responsesState) indexOf(itemID string) int {
	for i, k := range s.order {
		if k == itemID {
			return i
		}
	}
	return 0
}

func (s *responsesState) Result() llm.Result {
	res := s.res
	res.Content, res.Reasoning = s.content.String(), s.reasoning.String()
	res.ToolCalls = nil
	for i, key := range s.order {
		p := s.acc[key]
		name := p.name.String()
		if name == "" {
			res.Dropped++
			continue
		}
		id := p.id.String()
		if id == "" {
			id = fmt.Sprintf("call_%d", i)
		}
		res.ToolCalls = append(res.ToolCalls, llm.ToolCall{
			ID: id, Type: "function",
			Function: llm.FunctionCall{Name: name, Arguments: p.args.String()},
		})
	}
	res.Replay = s.replay()
	return res
}

// AnswerNow has nothing to ask: the OpenAI API cannot end a reply's thinking.
func (b *responsesBackend) AnswerNow(context.Context, string) (bool, error) {
	return false, nil
}
