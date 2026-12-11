package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	. "github.com/jesdga95/quecto-harness/internal/llm"
)

// anthropicServer answers from captures of the real API: a model list in two
// pages, one model entry, a 404 for any other, and the given reply to a turn.
// It records the last chat request.
func anthropicServer(t *testing.T, stream []byte, got *http.Header, sent *[]byte) *httptest.Server {
	t.Helper()
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("anthropic-version") == "" {
			http.Error(w, `{"type":"error","error":{"type":"invalid_request_error","message":"anthropic-version: header is required"}}`, 400)
			return
		}
		switch after := r.URL.Query().Get("after_id"); {
		case r.URL.Path == "/v1/models" && after == "":
			writeFixture(t, w, "anthropic-models-1.json")
		case r.URL.Path == "/v1/models" && after == "claude-sonnet-5-5":
			writeFixture(t, w, "anthropic-models-2.json")
		case r.URL.Path == "/v1/models":
			fmt.Fprint(w, `{"data":[],"has_more":false,"first_id":null,"last_id":null}`)
		case r.URL.Path == "/v1/models/claude-haiku-5-5":
			writeFixture(t, w, "anthropic-model.json")
		case strings.HasPrefix(r.URL.Path, "/v1/models/"):
			w.WriteHeader(http.StatusNotFound)
			w.Write(readFixture(t, "anthropic-notfound.json"))
		case r.URL.Path == "/v1/messages":
			if got != nil {
				*got = r.Header.Clone()
			}
			if sent != nil {
				*sent, _ = io.ReadAll(r.Body)
			}
			w.Header().Set("Content-Type", "text/event-stream")
			w.Write(stream)
		default:
			http.NotFound(w, r)
		}
	}))
}

// framesOf writes frames as a stream, for the cases no capture covers.
func framesOf(frames ...string) []byte {
	return []byte(strings.Join(frames, "\n\n") + "\n\n")
}

func TestAnthropicModelsFollowThePages(t *testing.T) {
	srv := anthropicServer(t, nil, nil, nil)
	defer srv.Close()
	models, err := New(srv.URL, "k", protocolAnthropic).Models(context.Background())
	if err != nil {
		t.Fatalf("models: %v", err)
	}
	var ids []string
	for _, m := range models {
		ids = append(ids, m.ID)
	}
	if strings.Join(ids, " ") != "claude-fable-5-2 claude-haiku-5-5 claude-sonnet-5-5 claude-opus-5-5 claude-fable-5-1 claude-opus-5" {
		t.Fatalf("models = %v, want both pages in order", ids)
	}
	haiku := models[1]
	if haiku.CtxHint != 1000000 || haiku.Status != StatusLoaded || strings.Join(haiku.Modalities, ",") != "text,image" {
		t.Errorf("haiku = %+v", haiku)
	}
}

func TestAnthropicUnknownModel(t *testing.T) {
	srv := anthropicServer(t, nil, nil, nil)
	defer srv.Close()
	_, err := New(srv.URL, "k", protocolAnthropic).Prepare(context.Background(), "claude-nope")
	if Kind(err) != KindNotFound {
		t.Fatalf("kind = %q, err = %v", Kind(err), err)
	}
}

// The capture is a turn that thought, then called a tool.
func TestAnthropicChatDecodesATurn(t *testing.T) {
	var header http.Header
	var sent []byte
	srv := anthropicServer(t, readFixture(t, "anthropic-stream.txt"), &header, &sent)
	defer srv.Close()

	var args strings.Builder
	res, err := New(srv.URL, "sk-ant-test", protocolAnthropic).Chat(context.Background(),
		ChatRequest{Model: "claude-haiku-5-5", Messages: []Message{{Role: "user", Content: "hi"}}, Effort: EffortHigh},
		func(e Event) error {
			if e.Kind == EventToolCall {
				if e.Index != 0 {
					t.Errorf("call event index = %d", e.Index)
				}
				args.WriteString(e.Arguments)
			}
			return nil
		})
	if err != nil {
		t.Fatalf("chat: %v", err)
	}
	if !strings.Contains(res.Reasoning, "1591") {
		t.Errorf("reasoning = %q", res.Reasoning)
	}
	if res.FinishReason != FinishToolCalls {
		t.Errorf("finish = %q, want %q", res.FinishReason, FinishToolCalls)
	}
	if len(res.ToolCalls) != 1 || res.ToolCalls[0].Function.Name != "read" ||
		!strings.Contains(res.ToolCalls[0].Function.Arguments, "/tmp/1591.txt") ||
		!strings.HasPrefix(res.ToolCalls[0].ID, "toolu_") {
		t.Errorf("calls = %+v", res.ToolCalls)
	}
	if res.ToolCalls[0].Function.Arguments != args.String() {
		t.Errorf("fragments %q do not add up to %q", args.String(), res.ToolCalls[0].Function.Arguments)
	}
	u := res.Usage
	if u == nil || u.PromptTokens != 398 || u.CompletionTokens != 233 || u.CachedTokens == nil || *u.CachedTokens != 0 {
		t.Errorf("usage = %+v", u)
	}
	if res.Dropped != 0 {
		t.Errorf("dropped = %d", res.Dropped)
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
		srv := anthropicServer(t, framesOf(
			`data: {"type":"message_start","message":{"usage":{"input_tokens":1}}}`,
			`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}`,
			`data: {"type":"message_delta","delta":{"stop_reason":"`+reason+`"},"usage":{"output_tokens":1}}`,
			`data: {"type":"message_stop"}`,
		), nil, nil)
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

// TestLiveAnthropic runs a turn that thinks and calls a tool, then sends the
// call, its record and its result back, against the real API. It is skipped
// unless QH_ANTHROPIC_KEY is set; QH_CAPTURE_DIR keeps every response body.
func TestLiveAnthropic(t *testing.T) {
	key := os.Getenv("QH_ANTHROPIC_KEY")
	if key == "" {
		t.Skip("QH_ANTHROPIC_KEY is not set")
	}
	model := fallback(os.Getenv("QH_ANTHROPIC_MODEL"), "claude-haiku-5-5")
	c := New("https://api.anthropic.com", key, protocolAnthropic)
	if dir := os.Getenv("QH_CAPTURE_DIR"); dir != "" {
		c.HTTP = &http.Client{Transport: capture{dir: dir, next: http.DefaultTransport}}
	}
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
		{Role: "user", Content: "Work out 37*43 step by step, then read /tmp/<result>.txt with your tool."},
	}
	res, err := c.Chat(ctx, ChatRequest{Model: model, Messages: msgs, Tools: tools, Effort: EffortHigh}, nil)
	if err != nil {
		t.Fatalf("turn 1: %v", err)
	}
	t.Logf("turn 1: finish=%q calls=%+v usage=%+v thought=%d bytes, recorded=%d bytes",
		res.FinishReason, res.ToolCalls, res.Usage, len(res.Reasoning), len(res.Replay))
	if len(res.ToolCalls) != 1 {
		t.Fatalf("turn 1 tool calls = %d", len(res.ToolCalls))
	}
	msgs = append(msgs,
		Message{Role: "assistant", Content: res.Content, ToolCalls: res.ToolCalls, Replay: res.Replay},
		Message{Role: "tool", ToolCallID: res.ToolCalls[0].ID, Content: "The answer checks out."})
	res2, err := c.Chat(ctx, ChatRequest{Model: model, Messages: msgs, Tools: tools, Effort: EffortHigh}, nil)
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
	srv := anthropicServer(t, readFixture(t, "anthropic-stream.txt"), nil, nil)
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
	if rec.Protocol != "anthropic" || len(rec.Content) < 2 {
		t.Fatalf("replay = %s", res.Replay)
	}
	first, last := rec.Content[0], rec.Content[len(rec.Content)-1]
	sig, _ := first["signature"].(string)
	if first["type"] != "thinking" || sig == "" || first["thinking"] != res.Reasoning {
		t.Errorf("thinking block = %v", first)
	}
	if in, _ := last["input"].(map[string]any); last["type"] != "tool_use" || in["path"] != "/tmp/1591.txt" {
		t.Errorf("tool block = %v", last)
	}

	raw, err := buildAnthropicBody(ChatRequest{Model: "m", Messages: []Message{
		{Role: "user", Content: "hi"},
		{Role: "assistant", Content: "rebuilt", ToolCalls: res.ToolCalls, Replay: res.Replay},
		{Role: "tool", ToolCallID: res.ToolCalls[0].ID, Content: "The answer checks out."},
	}}, 10)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(raw), sig) || strings.Contains(string(raw), "rebuilt") {
		t.Errorf("body = %s, want the recorded reply in place of the rebuilt one", raw)
	}
}

// A reply that did not think needs no record, since it rebuilds the same.
func TestAnthropicRecordsNothingWithoutThinking(t *testing.T) {
	srv := anthropicServer(t, framesOf(
		`data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"x"}}`,
		`data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}`,
		`data: {"type":"message_stop"}`,
	), nil, nil)
	defer srv.Close()
	res, err := New(srv.URL, "", protocolAnthropic).Chat(context.Background(), ChatRequest{Model: "m", MaxTokens: 10}, nil)
	if err != nil || res.Replay != nil {
		t.Errorf("replay = %s, err = %v", res.Replay, err)
	}
}

// capture writes every response body it carries to a numbered file in dir,
// which is how the fixtures above are taken from the real API.
type capture struct {
	dir  string
	next http.RoundTripper
}

var captured atomic.Int32

func (c capture) RoundTrip(r *http.Request) (*http.Response, error) {
	resp, err := c.next.RoundTrip(r)
	if err != nil {
		return resp, err
	}
	body, err := io.ReadAll(resp.Body)
	resp.Body.Close()
	if err != nil {
		return nil, err
	}
	name := fmt.Sprintf("%02d-%s.txt", captured.Add(1), strings.ReplaceAll(strings.Trim(r.URL.Path, "/"), "/", "-"))
	if err := os.WriteFile(filepath.Join(c.dir, name), body, 0o600); err != nil {
		return nil, err
	}
	resp.Body = io.NopCloser(bytes.NewReader(body))
	return resp, nil
}

// A model that cannot think less offers no off, and one that can does.
func TestAnthropicModelsSayWhichEffortsTheyTake(t *testing.T) {
	srv := anthropicServer(t, nil, nil, nil)
	defer srv.Close()
	models, err := New(srv.URL, "k", protocolAnthropic).Models(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	got := map[string]string{}
	for _, m := range models {
		var names []string
		for _, e := range m.Efforts {
			names = append(names, string(e))
		}
		got[m.ID] = strings.Join(names, " ")
	}
	if got["claude-haiku-5-5"] != "auto off low medium high xhigh" {
		t.Errorf("haiku = %q", got["claude-haiku-5-5"])
	}
	if got["claude-opus-5-5"] != "auto low medium high xhigh" {
		t.Errorf("opus = %q", got["claude-opus-5-5"])
	}
}

// A refusal that says when to come back carries the wait, and one that comes
// mid-stream as overload reads the same as one that came as a status.
func TestAnthropicBusy(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Retry-After", "12")
		w.WriteHeader(http.StatusTooManyRequests)
		fmt.Fprint(w, `{"type":"error","error":{"type":"rate_limit_error","message":"Number of request tokens has exceeded your rate limit"}}`)
	}))
	defer srv.Close()
	_, err := New(srv.URL, "", protocolAnthropic).Chat(context.Background(), ChatRequest{Model: "m", MaxTokens: 10}, nil)
	var le *Error
	if Kind(err) != KindBusy || !errors.As(err, &le) || le.RetryAfter != 12*time.Second {
		t.Fatalf("err = %#v", err)
	}

	mid := anthropicServer(t, framesOf(
		`data: {"type":"message_start","message":{"usage":{"input_tokens":1}}}`,
		`data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}`,
	), nil, nil)
	defer mid.Close()
	_, err = New(mid.URL, "", protocolAnthropic).Chat(context.Background(), ChatRequest{Model: "m", MaxTokens: 10}, nil)
	if Kind(err) != KindBusy {
		t.Fatalf("mid-stream kind = %q, err = %v", Kind(err), err)
	}
}
