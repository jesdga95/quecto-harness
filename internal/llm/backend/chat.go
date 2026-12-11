package backend

import (
	"context"
	"encoding/json"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

func init() {
	llm.Register(llm.Spec{
		Name: "chat", Label: "Chat", Hint: "Any OpenAI-compatible chat completions endpoint.", Order: 30,
		Sampling: []string{llm.SampleTemperature, llm.SampleTopP, llm.SampleSeed},
		New:      func(c *llm.Client) llm.Backend { return &openAIBackend{c: c} },
	})
}

// openAIBackend is any server that speaks the OpenAI chat API and nothing
// more: one model list, one chat endpoint, no way to ask what a model is
// doing. Everything the harness would read from /props is either taken from
// the model list or left unknown.
type openAIBackend struct{ c *llm.Client }

// Detect asks for the model list, which is the only thing every such server
// has. A list of one names the model the server holds.
func (b *openAIBackend) Detect(ctx context.Context) (llm.Info, error) {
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

// Models lists what the server offers. Every model it names can answer, so
// none of them is reported as waiting to be loaded.
func (b *openAIBackend) Models(ctx context.Context) ([]llm.Model, error) {
	return listOpenAIModels(ctx, b.c)
}

// Prepare has nothing to start, so it reports what the model list says and
// returns. The chat template is the server's business, so no capability is
// claimed and the request goes out with the fields the API defines.
func (b *openAIBackend) Prepare(ctx context.Context, model string) (llm.Ready, error) {
	p, err := b.Props(ctx, model)
	if err != nil {
		return llm.Ready{}, err
	}
	return p.Ready("models"), nil
}

// Props reports the one model property such a server publishes, the context
// window, and leaves the rest unknown.
func (b *openAIBackend) Props(ctx context.Context, model string) (llm.Props, error) {
	return openAIProps(ctx, b.c, model)
}

// Chat streams one completion using only fields the OpenAI API defines.
func (b *openAIBackend) Chat(ctx context.Context, req llm.ChatRequest, on func(llm.Event) error) (llm.Result, error) {
	body, err := buildOpenAIBody(req)
	if err != nil {
		return llm.Result{}, llm.BuildError(err)
	}
	res, err := b.c.Stream(ctx, chatPath, body, nil, req.Model, newStreamState(), on)
	return res, llm.MarkOverflow(err, openAIOverflow)
}

// buildOpenAIBody renders the wire request. Thinking travels as
// reasoning_effort, the field the API has for it, with "none" for off. A
// server that does not take the field, or does not take the level, refuses
// the request and says so.
func buildOpenAIBody(req llm.ChatRequest) ([]byte, error) {
	body := baseBody(req)
	switch req.Effort {
	case llm.EffortAuto:
	case llm.EffortOff:
		body["reasoning_effort"] = "none"
	default:
		body["reasoning_effort"] = string(req.Effort)
	}
	return json.Marshal(body)
}

// AnswerNow has nothing to ask: the OpenAI API cannot end a reply's thinking.
func (b *openAIBackend) AnswerNow(context.Context, string) (bool, error) {
	return false, nil
}
