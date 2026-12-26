package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

const (
	thought  = `{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"Look."}],"encrypted_content":"abc"}`
	thought2 = `{"type":"reasoning","id":"rs_2","summary":[],"encrypted_content":"def"}`
	said     = `{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"Reading."}]}`
	called   = `{"type":"function_call","id":"fc_1","call_id":"call_1","name":"read","arguments":"{}"}`
)

func closing(at int, item string) string {
	return fmt.Sprintf(`{"type":"response.output_item.done","output_index":%d,"item":%s}`, at, item)
}

func completed(items ...string) string {
	return `{"type":"response.completed","response":{"output":[` + strings.Join(items, ",") + `]}}`
}

// replied folds the frames of one reply into the message a session sends back.
func replied(t *testing.T, frames ...string) llm.Message {
	t.Helper()
	s := newResponsesState()
	for _, f := range frames {
		if _, err := s.Dispatch([]byte(f), nil); err != nil {
			t.Fatal(err)
		}
	}
	res := s.Result()
	return llm.Message{Role: "assistant", Content: res.Content, ToolCalls: res.ToolCalls, Replay: res.Replay}
}

// itemsSent names the items a message goes back as, in order.
func itemsSent(m llm.Message) string {
	var out []string
	_, items := toResponsesInput([]llm.Message{m})
	for _, item := range items {
		switch {
		case item["type"] == "reasoning":
			out = append(out, fmt.Sprint(item["id"], "=", item["encrypted_content"]))
		case item["type"] == "function_call":
			out = append(out, item["call_id"].(string))
		default:
			out = append(out, item["content"].([]map[string]any)[0]["text"].(string))
		}
	}
	return strings.Join(out, " ")
}

func TestResponsesSendsThinkingBackWhereItStood(t *testing.T) {
	text := `{"type":"response.output_text.delta","delta":"Reading."}`
	call2 := strings.ReplaceAll(called, "_1", "_2")
	for name, tc := range map[string]struct {
		frames []string
		want   string
	}{
		"in the order sent":           {[]string{closing(0, thought), text, closing(1, said), closing(2, called), completed()}, "rs_1=abc Reading. call_1"},
		"closed out of order":         {[]string{text, closing(2, called), closing(1, said), closing(0, thought), completed()}, "rs_1=abc Reading. call_1"},
		"thinking between calls":      {[]string{closing(0, thought), closing(1, called), closing(2, thought2), closing(3, call2), completed()}, "rs_1=abc call_1 rs_2=def call_2"},
		"a call closed twice":         {[]string{closing(0, thought), closing(1, called), closing(1, called), completed()}, "rs_1=abc call_1"},
		"a call in the summary alone": {[]string{closing(0, thought), completed(thought, called)}, "rs_1=abc call_1"},
		"all in the summary":          {[]string{completed(thought, called)}, "rs_1=abc call_1"},
		"a summary without its encrypted form": {[]string{closing(0, thought),
			completed(`{"type":"reasoning","id":"rs_1","summary":[]}`, called)}, "rs_1=abc call_1"},
		"text cut before it closed": {[]string{closing(0, thought), text,
			`{"type":"response.incomplete","response":{"output":[],"incomplete_details":{"reason":"max_output_tokens"}}}`}, "rs_1=abc Reading."},
		"nothing after the thinking": {[]string{text, closing(0, said), closing(1, thought), completed()}, "Reading."},
		"thinking between two texts": {[]string{closing(0, thought), text, closing(1, said), closing(2, thought2), text, closing(3, said), closing(4, called), completed()},
			"rs_1=abc Reading. rs_2=def Reading. call_1"},
		"a record longer than the text": {[]string{closing(0, thought), closing(1, said), closing(2, called), completed()}, "call_1"},
		"an id with nothing to read":    {[]string{closing(0, `{"type":"reasoning","id":"rs_1","summary":[],"content":[{}]}`), text, closing(1, said), completed()}, "Reading."},
	} {
		if got := itemsSent(replied(t, tc.frames...)); got != tc.want {
			t.Errorf("%s: sent %q, want %q", name, got, tc.want)
		}
	}
}

func TestResponsesKeepsThinkingSentAsText(t *testing.T) {
	item := `{"type":"reasoning","id":"rs_1","summary":[],"content":[{"type":"reasoning_text","text":"Look."}]}`
	streamed := newResponsesState()
	for _, f := range []string{`{"type":"response.reasoning_text.delta","delta":"Look."}`, closing(0, item), completed(item, called)} {
		if _, err := streamed.Dispatch([]byte(f), nil); err != nil {
			t.Fatal(err)
		}
	}
	late := newResponsesState()
	if _, err := late.Dispatch([]byte(completed(item, called)), nil); err != nil {
		t.Fatal(err)
	}
	whole := newResponsesState()
	if err := whole.Whole([]byte(`{"output":[`+item+`,`+called+`]}`), nil); err != nil {
		t.Fatal(err)
	}
	for name, s := range map[string]*responsesState{"streamed": streamed, "closing frame alone": late, "whole": whole} {
		res := s.Result()
		if res.Reasoning != "Look." || len(readReplay(res.Replay).Slots) != 2 {
			t.Errorf("%s: reasoning %q, record %s", name, res.Reasoning, res.Replay)
		}
	}
}

func TestResponsesTakesTheTextFromTheClosingFrameOnce(t *testing.T) {
	delta := `{"type":"response.output_text.delta","delta":"Reading."}`
	for name, frames := range map[string][]string{
		"closing frame alone": {completed(thought, said)},
		"fragments too":       {delta, closing(1, said), completed(thought, said)},
	} {
		if m := replied(t, frames...); m.Content != "Reading." {
			t.Errorf("%s: content %q", name, m.Content)
		}
	}
}

func TestResponsesRecordsNothingWithoutThinking(t *testing.T) {
	if m := replied(t, closing(0, called), completed(called)); m.Replay != nil {
		t.Fatalf("recorded %s", m.Replay)
	}
}

// A conversation can move to another server, account or model, and none of
// them can read what the last one encrypted.
func TestResponsesSendsThinkingOnlyWhereItCameFrom(t *testing.T) {
	var body string
	serve := func() *httptest.Server {
		srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			raw, _ := io.ReadAll(r.Body)
			body = string(raw)
			w.Header().Set("Content-Type", "text/event-stream")
			fmt.Fprintf(w, "data: %s\n\ndata: %s\n\n", closing(0, thought), completed(thought, called))
		}))
		t.Cleanup(srv.Close)
		return srv
	}
	one, two := serve(), serve()
	ask := func(url, key, model string, msgs ...llm.Message) llm.Result {
		t.Helper()
		b := &responsesBackend{c: llm.New(url, key, "responses")}
		res, err := b.Chat(context.Background(), llm.ChatRequest{Model: model, Messages: msgs, Effort: llm.EffortHigh},
			func(llm.Event) error { return nil })
		if err != nil {
			t.Fatal(err)
		}
		return res
	}
	res := ask(one.URL, "key-a", "m")
	if !strings.Contains(body, "reasoning.encrypted_content") {
		t.Errorf("the encrypted form was not asked for: %s", body)
	}
	if strings.Contains(string(res.Replay), "key-a") {
		t.Errorf("the record holds the key: %s", res.Replay)
	}
	m := llm.Message{Role: "assistant", ToolCalls: res.ToolCalls, Replay: res.Replay}
	for name, tc := range map[string]struct {
		url, key, model string
		want            bool
	}{
		"same":    {one.URL, "key-a", "m", true},
		"server":  {two.URL, "key-a", "m", false},
		"account": {one.URL, "key-b", "m", false},
		"model":   {one.URL, "key-a", "n", false},
	} {
		ask(tc.url, tc.key, tc.model, m)
		if got := strings.Contains(body, "rs_1"); got != tc.want || !strings.Contains(body, "call_1") {
			t.Errorf("%s: thinking sent = %v, want %v: %s", name, got, tc.want, body)
		}
	}
	other := llm.Message{Role: "assistant", Content: "Hi", Replay: json.RawMessage(`{"protocol":"anthropic","content":[{"type":"text","text":"Other"}]}`)}
	if got := itemsSent(other); got != "Hi" {
		t.Errorf("another backend's record was sent: %q", got)
	}
}
