package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"

	. "github.com/jesdga95/quecto-harness/internal/llm"
)

// anthropicServer serves a two-page model list and one model entry, and
// answers a turn with frames. It records the last chat request.
func anthropicServer(t *testing.T, frames []string, got *http.Header, sent *[]byte) *httptest.Server {
	t.Helper()
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("anthropic-version") == "" {
			http.Error(w, `{"type":"error","error":{"type":"invalid_request_error","message":"anthropic-version: header is required"}}`, 400)
			return
		}
		switch {
		case r.URL.Path == "/v1/models" && r.URL.Query().Get("after_id") == "":
			fmt.Fprint(w, `{"data":[{"id":"claude-opus-5-5","max_input_tokens":1000000,"max_tokens":128000,"capabilities":{"image_input":{"supported":true}}}],"has_more":true,"last_id":"claude-opus-5-5"}`)
		case r.URL.Path == "/v1/models":
			fmt.Fprint(w, `{"data":[{"id":"claude-haiku-5-5","max_input_tokens":200000,"max_tokens":64000}],"has_more":false,"last_id":"claude-haiku-5-5"}`)
		case r.URL.Path == "/v1/models/claude-opus-5-5":
			fmt.Fprint(w, `{"id":"claude-opus-5-5","max_input_tokens":1000000,"max_tokens":128000}`)
		case r.URL.Path == "/v1/messages":
			if got != nil {
				*got = r.Header.Clone()
			}
			if sent != nil {
				*sent, _ = io.ReadAll(r.Body)
			}
			w.Header().Set("Content-Type", "text/event-stream")
			for _, f := range frames {
				fmt.Fprint(w, f+"\n\n")
			}
		default:
			http.NotFound(w, r)
		}
	}))
}

func TestAnthropicModelsFollowThePages(t *testing.T) {
	srv := anthropicServer(t, nil, nil, nil)
	defer srv.Close()
	models, err := New(srv.URL, "k", protocolAnthropic).Models(context.Background())
	if err != nil {
		t.Fatalf("models: %v", err)
	}
	if len(models) != 2 || models[0].ID != "claude-opus-5-5" || models[1].ID != "claude-haiku-5-5" {
		t.Fatalf("models = %+v, want both pages", models)
	}
	if models[0].CtxHint != 1000000 || models[0].Status != StatusLoaded {
		t.Errorf("first = %+v", models[0])
	}
	if strings.Join(models[0].Modalities, ",") != "text,image" || strings.Join(models[1].Modalities, ",") != "text" {
		t.Errorf("modalities = %v and %v", models[0].Modalities, models[1].Modalities)
	}
}

var anthropicTurn = []string{
	`event: message_start` + "\n" + `data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"usage":{"input_tokens":10,"cache_read_input_tokens":90,"cache_creation_input_tokens":0,"output_tokens":1}}}`,
	`event: content_block_start` + "\n" + `data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}`,
	`event: content_block_delta` + "\n" + `data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Read it."}}`,
	`event: content_block_delta` + "\n" + `data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}`,
	`event: content_block_stop` + "\n" + `data: {"type":"content_block_stop","index":0}`,
	`event: ping` + "\n" + `data: {"type":"ping"}`,
	`event: content_block_start` + "\n" + `data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}`,
	`event: content_block_delta` + "\n" + `data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Reading."}}`,
	`event: content_block_stop` + "\n" + `data: {"type":"content_block_stop","index":1}`,
	`event: content_block_start` + "\n" + `data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"read","input":{}}}`,
	`event: content_block_delta` + "\n" + `data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}`,
	`event: content_block_delta` + "\n" + `data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"/etc/hosts\"}"}}`,
	`event: content_block_stop` + "\n" + `data: {"type":"content_block_stop","index":2}`,
	`event: message_delta` + "\n" + `data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}}`,
	`event: message_stop` + "\n" + `data: {"type":"message_stop"}`,
}

func TestAnthropicChatDecodesATurn(t *testing.T) {
	var header http.Header
	var sent []byte
	srv := anthropicServer(t, anthropicTurn, &header, &sent)
	defer srv.Close()

	var calls []Event
	res, err := New(srv.URL, "sk-ant-test", protocolAnthropic).Chat(context.Background(),
		ChatRequest{Model: "claude-opus-5-5", Messages: []Message{{Role: "user", Content: "hi"}}, Effort: EffortHigh},
		func(e Event) error {
			if e.Kind == EventToolCall {
				calls = append(calls, e)
			}
			return nil
		})
	if err != nil {
		t.Fatalf("chat: %v", err)
	}
	if res.Reasoning != "Read it." || res.Content != "Reading." {
		t.Errorf("reasoning = %q, content = %q", res.Reasoning, res.Content)
	}
	if res.FinishReason != FinishToolCalls {
		t.Errorf("finish = %q, want %q", res.FinishReason, FinishToolCalls)
	}
	if len(res.ToolCalls) != 1 || res.ToolCalls[0].ID != "toolu_1" || res.ToolCalls[0].Function.Name != "read" ||
		res.ToolCalls[0].Function.Arguments != `{"path":"/etc/hosts"}` {
		t.Errorf("calls = %+v", res.ToolCalls)
	}
	if len(calls) != 3 || calls[0].Index != 0 || calls[2].Arguments != `"/etc/hosts"}` {
		t.Errorf("call events = %+v", calls)
	}
	u := res.Usage
	if u == nil || u.PromptTokens != 100 || u.CompletionTokens != 42 || u.CachedTokens == nil || *u.CachedTokens != 90 {
		t.Errorf("usage = %+v", u)
	}

	if header.Get("x-api-key") != "sk-ant-test" || header.Get("Authorization") != "" {
		t.Errorf("credentials: x-api-key %q, Authorization %q", header.Get("x-api-key"), header.Get("Authorization"))
	}
	var body map[string]any
	if err := json.Unmarshal(sent, &body); err != nil {
		t.Fatal(err)
	}
	if body["max_tokens"] != 128000.0 {
		t.Errorf("max_tokens = %v, want the model's own limit", body["max_tokens"])
	}
	if oc, _ := body["output_config"].(map[string]any); oc["effort"] != "high" {
		t.Errorf("output_config = %v", body["output_config"])
	}
	if th, _ := body["thinking"].(map[string]any); th["type"] != "adaptive" {
		t.Errorf("thinking = %v", body["thinking"])
	}
}

func TestAnthropicFinishReasons(t *testing.T) {
	for reason, want := range map[string]string{"end_turn": FinishStop, "max_tokens": FinishLength, "refusal": "refusal"} {
		srv := anthropicServer(t, []string{
			`data: {"type":"message_start","message":{"usage":{"input_tokens":1}}}`,
			`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}`,
			`data: {"type":"message_delta","delta":{"stop_reason":"` + reason + `"},"usage":{"output_tokens":1}}`,
			`data: {"type":"message_stop"}`,
		}, nil, nil)
		res, err := New(srv.URL, "", protocolAnthropic).Chat(context.Background(),
			ChatRequest{Model: "m", MaxTokens: 10}, nil)
		srv.Close()
		if err != nil || res.FinishReason != want {
			t.Errorf("%s: finish = %q, err = %v, want %q", reason, res.FinishReason, err, want)
		}
	}
}

// The conversation is rendered the way the API takes it: the system prompt in
// its own field, results of parallel calls in one user message, no sampling
// fields, and thinking from earlier turns left out.
func TestAnthropicBody(t *testing.T) {
	temp, topK := 0.2, 40
	raw, err := buildAnthropicBody(ChatRequest{
		Model: "m", Temperature: &temp, TopK: &topK, Effort: EffortAuto,
		Tools: []Tool{{Type: "function", Function: FunctionSpec{Name: "read", Description: "Read",
			Parameters: json.RawMessage(`{"type":"object"}`)}}},
		Messages: []Message{
			{Role: "system", Content: "Be terse."},
			{Role: "user", Parts: []Part{TextPart("look"), ImagePart("image/png", []byte{1, 2})}},
			{Role: "assistant", ReasoningContent: "hmm", ToolCalls: []ToolCall{
				{ID: "a", Function: FunctionCall{Name: "read", Arguments: `{"path":"x"}`}},
				{ID: "b", Function: FunctionCall{Name: "read", Arguments: ``}},
			}},
			{Role: "tool", ToolCallID: "a", Content: "one"},
			{Role: "tool", ToolCallID: "b", Content: "two"},
			{Role: "user", Content: "go on"},
		},
	}, 100)
	if err != nil {
		t.Fatal(err)
	}
	var body struct {
		System   string           `json:"system"`
		Messages []map[string]any `json:"messages"`
		Tools    []map[string]any `json:"tools"`
		Thinking any              `json:"thinking"`
		Temp     any              `json:"temperature"`
		TopK     any              `json:"top_k"`
	}
	if err := json.Unmarshal(raw, &body); err != nil {
		t.Fatal(err)
	}
	if body.System != "Be terse." || body.Thinking != nil || body.Temp != nil || body.TopK != nil {
		t.Errorf("system %q, thinking %v, temperature %v, top_k %v", body.System, body.Thinking, body.Temp, body.TopK)
	}
	if body.Tools[0]["input_schema"] == nil {
		t.Errorf("tool = %v", body.Tools[0])
	}
	if len(body.Messages) != 3 {
		t.Fatalf("messages = %d, want user, assistant, user: %s", len(body.Messages), raw)
	}
	user, _ := body.Messages[0]["content"].([]any)
	if img, _ := user[1].(map[string]any); img["type"] != "image" {
		t.Errorf("image block = %v", user[1])
	}
	asst, _ := body.Messages[1]["content"].([]any)
	if len(asst) != 2 || strings.Contains(string(raw), "hmm") {
		t.Errorf("assistant = %v", asst)
	}
	if second, _ := asst[1].(map[string]any); fmt.Sprint(second["input"]) != "map[]" {
		t.Errorf("empty arguments went as %v", second["input"])
	}
	last, _ := body.Messages[2]["content"].([]any)
	if len(last) != 3 {
		t.Errorf("results and text = %v, want two results and the text in one message", last)
	}
}

func TestAnthropicRecognisesOverflow(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(400)
		fmt.Fprint(w, `{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 1000001 tokens > 1000000 maximum"}}`)
	}))
	defer srv.Close()
	_, err := New(srv.URL, "", protocolAnthropic).Chat(context.Background(), ChatRequest{Model: "m", MaxTokens: 10}, nil)
	if Kind(err) != KindOverflow {
		t.Fatalf("kind = %q, err = %v", Kind(err), err)
	}
}

// TestLiveAnthropic runs a turn with a tool call and its result against the
// real API. It is skipped unless QH_ANTHROPIC_KEY is set.
func TestLiveAnthropic(t *testing.T) {
	key := os.Getenv("QH_ANTHROPIC_KEY")
	if key == "" {
		t.Skip("QH_ANTHROPIC_KEY is not set")
	}
	model := fallback(os.Getenv("QH_ANTHROPIC_MODEL"), "claude-haiku-5-5")
	c := New("https://api.anthropic.com", key, protocolAnthropic)
	ctx := context.Background()

	if _, err := c.Prepare(ctx, model); err != nil {
		t.Fatalf("prepare: %v", err)
	}
	tools := []Tool{{Type: "function", Function: FunctionSpec{
		Name: "read", Description: "Read a file",
		Parameters: json.RawMessage(`{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}`),
	}}}
	msgs := []Message{
		{Role: "system", Content: "You are a terse coding agent."},
		{Role: "user", Content: "Read /etc/hosts with your tool."},
	}
	res, err := c.Chat(ctx, ChatRequest{Model: model, Messages: msgs, Tools: tools, Effort: EffortLow}, nil)
	if err != nil {
		t.Fatalf("turn 1: %v", err)
	}
	t.Logf("turn 1: finish=%q calls=%+v usage=%+v", res.FinishReason, res.ToolCalls, res.Usage)
	if len(res.ToolCalls) != 1 {
		t.Fatalf("turn 1 tool calls = %d", len(res.ToolCalls))
	}
	msgs = append(msgs,
		Message{Role: "assistant", Content: res.Content, ToolCalls: res.ToolCalls},
		Message{Role: "tool", ToolCallID: res.ToolCalls[0].ID, Content: "127.0.0.1 localhost"})
	res2, err := c.Chat(ctx, ChatRequest{Model: model, Messages: msgs, Tools: tools, Effort: EffortLow}, nil)
	if err != nil {
		t.Fatalf("turn 2: %v", err)
	}
	t.Logf("turn 2: finish=%q content=%q usage=%+v", res2.FinishReason, res2.Content, res2.Usage)
	if res2.Content == "" {
		t.Fatal("turn 2 said nothing")
	}
}

// A reply that thought is recorded block for block, signature included, and
// the record goes back as the assistant message in place of a rebuilt one.
func TestAnthropicReplaysAReplyThatThought(t *testing.T) {
	srv := anthropicServer(t, anthropicTurn, nil, nil)
	defer srv.Close()
	res, err := New(srv.URL, "", protocolAnthropic).Chat(context.Background(),
		ChatRequest{Model: "m", MaxTokens: 10}, nil)
	if err != nil {
		t.Fatalf("chat: %v", err)
	}
	var rec struct {
		Protocol string           `json:"protocol"`
		Content  []map[string]any `json:"content"`
	}
	if err := json.Unmarshal(res.Replay, &rec); err != nil {
		t.Fatalf("replay %s: %v", res.Replay, err)
	}
	if rec.Protocol != "anthropic" || len(rec.Content) != 3 {
		t.Fatalf("replay = %s", res.Replay)
	}
	if rec.Content[0]["type"] != "thinking" || rec.Content[0]["signature"] != "sig" || rec.Content[0]["thinking"] != "Read it." {
		t.Errorf("thinking block = %v", rec.Content[0])
	}
	if in, _ := rec.Content[2]["input"].(map[string]any); in["path"] != "/etc/hosts" {
		t.Errorf("tool block = %v", rec.Content[2])
	}

	raw, err := buildAnthropicBody(ChatRequest{Model: "m", Messages: []Message{
		{Role: "user", Content: "hi"},
		{Role: "assistant", Content: "rebuilt", ToolCalls: res.ToolCalls, Replay: res.Replay},
		{Role: "tool", ToolCallID: "toolu_1", Content: "127.0.0.1 localhost"},
	}}, 10)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(raw), `"signature":"sig"`) || strings.Contains(string(raw), "rebuilt") {
		t.Errorf("body = %s, want the recorded reply in place of the rebuilt one", raw)
	}
}

// A reply that did not think needs no record, since it rebuilds the same.
func TestAnthropicRecordsNothingWithoutThinking(t *testing.T) {
	srv := anthropicServer(t, []string{
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}`,
		`data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}`,
		`data: {"type":"message_stop"}`,
	}, nil, nil)
	defer srv.Close()
	res, err := New(srv.URL, "", protocolAnthropic).Chat(context.Background(), ChatRequest{Model: "m", MaxTokens: 10}, nil)
	if err != nil || res.Replay != nil {
		t.Errorf("replay = %s, err = %v", res.Replay, err)
	}
}
