package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"strconv"
	"strings"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

// The OpenAI chat completions wire format, which llama.cpp, Basalt and any
// OpenAI-compatible server share: the model list, the request body, and the
// stream of completion chunks.
const (
	modelsPath = "/v1/models"
	chatPath   = "/v1/chat/completions"
)

type openAIModelsBody struct {
	Data []openAIModelEntry `json:"data"`
}

// openAIModelEntry is one entry of GET /v1/models. Only id is standard; the
// two context fields are what self-hosted servers put there, and a server
// that sends neither leaves the window unknown.
type openAIModelEntry struct {
	ID            *string `json:"id"`
	MaxModelLen   *int    `json:"max_model_len"`
	ContextLength *int    `json:"context_length"`
}

// listOpenAIModels reads GET /v1/models, which is the one route every server
// speaking either OpenAI protocol has, and is shared by both backends.
func listOpenAIModels(ctx context.Context, c *llm.Client) ([]llm.Model, error) {
	var body openAIModelsBody
	if err := c.GetJSON(ctx, "models", "", c.BaseURL+modelsPath, nil, &body); err != nil {
		return nil, err
	}
	out := make([]llm.Model, 0, len(body.Data))
	for _, e := range body.Data {
		id := deref(e.ID)
		if id == "" {
			continue
		}
		m := llm.Model{ID: id, Status: llm.StatusLoaded}
		if n := derefOr(e.MaxModelLen, deref(e.ContextLength)); n > 0 {
			m.CtxHint, m.CtxSource = n, "models"
		}
		out = append(out, m)
	}
	return out, nil
}

// openAIProps reports the one model property the model list carries, the
// context window, and leaves the rest unknown.
func openAIProps(ctx context.Context, c *llm.Client, model string) (llm.Props, error) {
	models, err := listOpenAIModels(ctx, c)
	if err != nil {
		return llm.Props{}, err
	}
	if model == "" {
		return llm.Props{}, &llm.Error{Kind: llm.KindBadRequest, Op: "props",
			Message: "No model was named: pick one from the model list"}
	}
	for _, m := range models {
		if m.ID == model {
			return llm.Props{Model: m.ID, NCtx: m.CtxHint}, nil
		}
	}
	return llm.Props{}, &llm.Error{Kind: llm.KindNotFound, Op: "props",
		Message: "Model " + strconv.Quote(model) + " is not on " + c.BaseURL + ": pick another from the model list"}
}

// openAIOverflow recognises the OpenAI API's refusal of a request longer than
// the model's window, which both of its endpoints name by error code.
func openAIOverflow(body string) bool {
	return errorField(body, "code") == "context_length_exceeded"
}

// chunk is one decoded SSE payload. Every scalar with a meaningful zero is a
// pointer so that absent and zero stay distinct.
type chunk struct {
	ID      *string  `json:"id"`
	Object  *string  `json:"object"`
	Model   *string  `json:"model"`
	Choices []choice `json:"choices"`
	Usage   *usage   `json:"usage"`
	Timings *timings `json:"timings"`
	Error   *apiErr  `json:"error"`
}

type choice struct {
	Index        *int    `json:"index"`
	Delta        *delta  `json:"delta"`
	Message      *delta  `json:"message"`
	FinishReason *string `json:"finish_reason"`
}

type delta struct {
	Role             *string         `json:"role"`
	Content          *string         `json:"content"`
	ReasoningContent *string         `json:"reasoning_content"`
	Reasoning        *string         `json:"reasoning"`
	ToolCalls        []deltaToolCall `json:"tool_calls"`
}

type deltaToolCall struct {
	Index    *int    `json:"index"`
	ID       *string `json:"id"`
	Type     *string `json:"type"`
	Function *struct {
		Name      *string `json:"name"`
		Arguments *string `json:"arguments"`
	} `json:"function"`
}

type usage struct {
	PromptTokens        *int `json:"prompt_tokens"`
	CompletionTokens    *int `json:"completion_tokens"`
	TotalTokens         *int `json:"total_tokens"`
	PromptTokensDetails *struct {
		CachedTokens *int `json:"cached_tokens"`
	} `json:"prompt_tokens_details"`
}

type timings struct {
	CacheN             *int     `json:"cache_n"`
	PromptN            *int     `json:"prompt_n"`
	PromptPerSecond    *float64 `json:"prompt_per_second"`
	PredictedN         *int     `json:"predicted_n"`
	PredictedPerSecond *float64 `json:"predicted_per_second"`
}

type apiErr struct {
	Code    *int    `json:"code"`
	Message *string `json:"message"`
	Type    *string `json:"type"`
}

func (u *usage) toUsage() *llm.Usage {
	if u == nil {
		return nil
	}
	out := &llm.Usage{
		PromptTokens:     deref(u.PromptTokens),
		CompletionTokens: deref(u.CompletionTokens),
		TotalTokens:      deref(u.TotalTokens),
	}
	if u.PromptTokensDetails != nil {
		out.CachedTokens = u.PromptTokensDetails.CachedTokens
	}
	if out.TotalTokens == 0 {
		out.TotalTokens = out.PromptTokens + out.CompletionTokens
	}
	return out
}

func (t *timings) toTimings() *llm.Timings {
	if t == nil {
		return nil
	}
	return &llm.Timings{
		PromptN:            deref(t.PromptN),
		PromptPerSecond:    deref(t.PromptPerSecond),
		PredictedN:         deref(t.PredictedN),
		PredictedPerSecond: deref(t.PredictedPerSecond),
		CacheN:             deref(t.CacheN),
	}
}

// baseBody is the request every server takes: the fields the OpenAI chat API
// defines and nothing else. Each backend adds what its own protocol wants. It
// is a map because the field set is conditional, and a map also marshals with
// sorted keys for the tests.
func baseBody(req llm.ChatRequest) map[string]any {
	body := map[string]any{
		"model":          req.Model,
		"messages":       req.Messages,
		"tool_choice":    "auto",
		"stream":         true,
		"stream_options": map[string]any{"include_usage": true},
	}
	if len(req.Tools) > 0 {
		body["tools"] = req.Tools
	}
	if req.MaxTokens > 0 {
		body["max_tokens"] = req.MaxTokens
	}
	if req.Temperature != nil {
		body["temperature"] = *req.Temperature
	}
	if req.TopP != nil {
		body["top_p"] = *req.TopP
	}
	if req.Seed != nil {
		body["seed"] = *req.Seed
	}
	return body
}

// The text of a reply is gathered in builders and copied into the result once,
// since appending to a string copies all of it on every token.
type streamState struct {
	res       llm.Result
	content   strings.Builder
	reasoning strings.Builder
	acc       map[int]*partial
	order     []int
	lastIdx   int
	fail      *llm.Error
	done      bool
}

func newStreamState() *streamState {
	return &streamState{acc: map[int]*partial{}, lastIdx: -1}
}

func (s *streamState) Drop() { s.res.Dropped++ }

func (s *streamState) Failure() error {
	if s.fail == nil {
		return nil
	}
	return s.fail
}

// uwhole reads a single completion object, which is what a server that ignored
// stream:true sends.
func (s *streamState) Whole(raw []byte, on func(llm.Event) error) error {
	var ch chunk
	if err := json.Unmarshal(raw, &ch); err != nil {
		s.Drop()
		return nil
	}
	return s.apply(&ch, on)
}

// udispatch decodes one buffered payload. It reports whether the stream is
// finished, which is either [DONE] or a mid-stream error object.
func (s *streamState) Dispatch(payload []byte, on func(llm.Event) error) (bool, error) {
	text := strings.TrimSpace(string(payload))
	if text == "[DONE]" {
		return true, nil
	}
	if !strings.HasPrefix(text, "{") {
		s.res.Dropped++
		return false, nil
	}
	var ch chunk
	if err := json.Unmarshal([]byte(text), &ch); err != nil {
		s.res.Dropped++
		return false, nil
	}
	if err := s.apply(&ch, on); err != nil {
		return true, err
	}
	if s.fail != nil {
		return true, nil
	}
	return false, nil
}

// apply emits the events of one decoded chunk in stream order: reasoning,
// content, tool-call fragments, finish reason, usage, timings.
func (s *streamState) apply(ch *chunk, on func(llm.Event) error) error {
	if ch.Error != nil {
		s.fail = &llm.Error{Kind: llm.KindUpstream, Op: "chat", Status: deref(ch.Error.Code),
			Message: "The model server failed: " + fallback(deref(ch.Error.Message), "no reason given")}
		return nil
	}
	s.res.Chunks++

	if len(ch.Choices) > 0 {
		c := ch.Choices[0]
		d := c.Delta
		if d == nil {
			d = c.Message
		}
		if d != nil {
			reasoning := deref(d.ReasoningContent)
			if reasoning == "" {
				reasoning = deref(d.Reasoning)
			}
			if reasoning != "" {
				s.reasoning.WriteString(reasoning)
				if err := emit(on, llm.Event{Kind: llm.EventReasoning, Text: reasoning}); err != nil {
					return err
				}
			}
			if content := deref(d.Content); content != "" {
				s.content.WriteString(content)
				if err := emit(on, llm.Event{Kind: llm.EventContent, Text: content}); err != nil {
					return err
				}
			}
			for _, tc := range d.ToolCalls {
				if err := s.applyToolCall(tc, on); err != nil {
					return err
				}
			}
		}
		if fr := deref(c.FinishReason); fr != "" {
			s.res.FinishReason = fr
			if err := emit(on, llm.Event{Kind: llm.EventFinish, FinishReason: fr}); err != nil {
				return err
			}
		}
	}

	if u := ch.Usage.toUsage(); u != nil {
		s.res.Usage = u
		if err := emit(on, llm.Event{Kind: llm.EventUsage, Usage: u}); err != nil {
			return err
		}
	}
	if t := ch.Timings.toTimings(); t != nil {
		s.res.Timings = t
		if err := emit(on, llm.Event{Kind: llm.EventTimings, Timings: t}); err != nil {
			return err
		}
	}
	return nil
}

// applyToolCall folds one fragment into the accumulator. An absent index
// means the server streams a single call without them, so the last index
// seen is reused.
func (s *streamState) applyToolCall(tc deltaToolCall, on func(llm.Event) error) error {
	idx := s.lastIdx
	if tc.Index != nil {
		idx = *tc.Index
	} else if idx < 0 {
		idx = 0
	}
	s.lastIdx = idx

	p := s.acc[idx]
	if p == nil {
		p = &partial{}
		s.acc[idx] = p
		s.order = append(s.order, idx)
	}
	appendOnce(&p.id, deref(tc.ID))
	var args string
	if tc.Function != nil {
		appendOnce(&p.name, deref(tc.Function.Name))
		args = deref(tc.Function.Arguments)
		p.args.WriteString(args)
	}
	return emit(on, llm.Event{Kind: llm.EventToolCall, Index: idx,
		ID: p.id.String(), Name: p.name.String(), Arguments: args})
}

func (s *streamState) Result() llm.Result {
	res := s.res
	res.Content, res.Reasoning = s.content.String(), s.reasoning.String()
	res.ToolCalls = nil
	for _, idx := range s.order {
		p := s.acc[idx]
		name := p.name.String()
		if name == "" {
			res.Dropped++
			continue
		}
		id := p.id.String()
		if id == "" {
			id = fmt.Sprintf("call_%d", idx)
		}
		res.ToolCalls = append(res.ToolCalls, llm.ToolCall{
			ID:       id,
			Type:     "function",
			Function: llm.FunctionCall{Name: name, Arguments: p.args.String()},
		})
	}
	return res
}
