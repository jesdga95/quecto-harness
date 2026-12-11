package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"slices"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

func init() {
	llm.Register(llm.Spec{
		Name: "basalt", Label: "Basalt", Hint: "A Basalt local inference server.", Order: 20,
		Sampling: []string{llm.SampleTemperature, llm.SampleTopP, llm.SampleTopK, llm.SampleRepeatPenalty, llm.SampleSeed},
		New:      func(c *llm.Client) llm.Backend { return newBasaltBackend(c) },
	})
}

// answerNowPath ends a running reply's thinking so it goes on to its answer.
const answerNowPath = "/v1/answer_now"

// Headers a Basalt server reads on a chat request. The session header keeps
// a conversation on the slot holding its cache; the request id names the
// request to an answer-now before any reply has arrived.
const (
	headerSession   = "X-Session-Id"
	headerRequestID = "X-Client-Request-Id"
)

// basaltBackend is a Basalt server. It speaks llama.cpp's protocol and keeps
// llama.cpp's /props fields, so it is that backend with three differences: it
// reads the features Basalt adds to /props, it names the session and the
// request on every chat request, and it can end a reply's thinking.
type basaltBackend struct {
	*llamaBackend
}

func newBasaltBackend(c *llm.Client) *basaltBackend {
	return &basaltBackend{&llamaBackend{c: c, read: readBasaltProps}}
}

// basaltProps is a /props response: llama.cpp's fields and the "basalt" key,
// whose capabilities are those of the model the response is about. Version
// may be null. Names not read here are ignored.
type basaltProps struct {
	propsBody
	Basalt *struct {
		Version      *string  `json:"version"`
		Capabilities []string `json:"capabilities"`
	} `json:"basalt"`
}

func readBasaltProps(c *llm.Client, ctx context.Context, op, model, u string) (propsBody, llm.Features, error) {
	var body basaltProps
	if err := c.GetJSON(ctx, op, model, u, nil, &body); err != nil {
		return propsBody{}, llm.Features{}, err
	}
	var f llm.Features
	if body.Basalt != nil {
		caps := body.Basalt.Capabilities
		f = llm.Features{
			AnswerNow: slices.Contains(caps, "answer_now"),
			Documents: slices.Contains(caps, "documents"),
			Video:     slices.Contains(caps, "video"),
		}
	}
	return body.propsBody, f, nil
}

// Chat streams one completion with llama.cpp's body and Basalt's headers.
// Basalt names a prompt too long for the slot either way the two APIs do.
func (b *basaltBackend) Chat(ctx context.Context, req llm.ChatRequest, on func(llm.Event) error) (llm.Result, error) {
	body, err := buildLlamaBody(req)
	if err != nil {
		return llm.Result{}, llm.BuildError(err)
	}
	h := http.Header{}
	if req.Session != "" {
		h.Set(headerSession, req.Session)
	}
	if req.RequestID != "" {
		h.Set(headerRequestID, req.RequestID)
	}
	res, err := b.c.Stream(ctx, chatPath, body, h, req.Model, newStreamState(), on)
	return res, llm.MarkOverflow(err, func(body string) bool { return llamaOverflow(body) || openAIOverflow(body) })
}

// AnswerNow asks the server to end the thinking of the request sent with
// requestID. A request no longer thinking, finished or unknown answers false
// with no error, since there is nothing left to end.
func (b *basaltBackend) AnswerNow(ctx context.Context, requestID string) (bool, error) {
	c := b.c
	body, err := json.Marshal(map[string]string{"request_id": requestID})
	if err != nil {
		return false, llm.BuildError(err)
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.BaseURL+answerNowPath, bytes.NewReader(body))
	if err != nil {
		return false, llm.Classify("answer now", c.BaseURL, "", 0, "", err)
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json")
	resp, err := c.Do(req)
	if err != nil {
		return false, llm.Classify("answer now", c.BaseURL, "", 0, "", err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 8<<10))
	switch resp.StatusCode {
	case http.StatusOK:
		return true, nil
	case http.StatusConflict, http.StatusNotFound, http.StatusBadRequest:
		return false, nil
	}
	return false, llm.Classify("answer now", c.BaseURL, "", resp.StatusCode, string(raw), nil)
}
