package backend

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"testing"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

// Each protocol sends exactly the sampling fields it lists, which is what the
// agent settings offer for it.
func TestProtocolsSendTheSamplingTheyList(t *testing.T) {
	temp, topP, penalty := 0.5, 0.9, 1.1
	topK, seed := 40, 7
	req := llm.ChatRequest{Model: "m", MaxTokens: 10, Messages: []llm.Message{{Role: "user", Content: "hi"}},
		Temperature: &temp, TopP: &topP, TopK: &topK, RepeatPenalty: &penalty, Seed: &seed}
	all := []string{llm.SampleTemperature, llm.SampleTopP, llm.SampleTopK, llm.SampleRepeatPenalty, llm.SampleSeed}

	for _, spec := range llm.Protocols() {
		t.Run(string(spec.Name), func(t *testing.T) {
			var body map[string]any
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				raw, _ := io.ReadAll(r.Body)
				_ = json.Unmarshal(raw, &body)
				http.Error(w, "{}", http.StatusInternalServerError)
			}))
			defer srv.Close()
			_, _ = llm.New(srv.URL, "", spec.Name).Chat(context.Background(), req, nil)
			if body == nil {
				t.Fatal("no request was sent")
			}
			for _, f := range all {
				_, sent := body[f]
				if listed := slices.Contains(spec.Sampling, f); sent != listed {
					t.Errorf("%s sent = %v, listed = %v", f, sent, listed)
				}
			}
		})
	}
}
