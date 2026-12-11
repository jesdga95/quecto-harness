package backend

import (
	"context"
	"encoding/json"
	"net/url"
	"strconv"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

func init() {
	llm.Register(llm.Spec{
		Name: "llamacpp", Label: "llama.cpp", Hint: "A llama.cpp server, one model or a router.",
		Order: 10, Default: true,
		Sampling: []string{llm.SampleTemperature, llm.SampleTopP, llm.SampleTopK, llm.SampleRepeatPenalty, llm.SampleSeed},
		New:      func(c *llm.Client) llm.Backend { return &llamaBackend{c: c} },
	})
}

// propsPath is the properties endpoint. Without query parameters it reports
// the server; with a model named it reports that model.
const propsPath = "/props"

// llamaBackend is a llama.cpp server, holding one model or routing to many.
// read decodes one /props response; a server that adds fields of its own to
// that response brings its own reader and keeps the rest.
type llamaBackend struct {
	c    *llm.Client
	read propsReader
}

// propsReader performs one /props GET and returns the llama.cpp fields and
// whatever the server adds beyond them.
type propsReader func(c *llm.Client, ctx context.Context, op, model, u string) (propsBody, llm.Features, error)

// readProps reads llama.cpp's own response, which adds nothing.
func readProps(c *llm.Client, ctx context.Context, op, model, u string) (propsBody, llm.Features, error) {
	var body propsBody
	err := c.GetJSON(ctx, op, model, u, nil, &body)
	return body, llm.Features{}, err
}

func (b *llamaBackend) props(ctx context.Context, op, model, u string) (propsBody, llm.Features, error) {
	if b.read == nil {
		return readProps(b.c, ctx, op, model, u)
	}
	return b.read(b.c, ctx, op, model, u)
}

// propsBody is one /props response, server-wide or model-scoped. Every scalar
// is a pointer, since a field the build does not send must stay distinct from
// the same field sent as zero.
type propsBody struct {
	Role                      *string         `json:"role"`
	ModelsAutoload            *bool           `json:"models_autoload"`
	ModelAlias                *string         `json:"model_alias"`
	BuildInfo                 *string         `json:"build_info"`
	TotalSlots                *int            `json:"total_slots"`
	IsSleeping                *bool           `json:"is_sleeping"`
	ChatTemplateCaps          map[string]bool `json:"chat_template_caps"`
	DefaultGenerationSettings *struct {
		NCtx *int `json:"n_ctx"`
	} `json:"default_generation_settings"`
}

// Detect reads /props with no query parameters, so it can never load a model.
// Anything but role "router" is a single-model server.
func (b *llamaBackend) Detect(ctx context.Context) (llm.Info, error) {
	body, _, err := b.props(ctx, "detect", "", b.c.BaseURL+propsPath)
	if err != nil {
		return llm.Info{Mode: llm.ModeUnknown}, err
	}
	info := llm.Info{Mode: llm.ModeSingle, Build: deref(body.BuildInfo)}
	if deref(body.Role) == "router" {
		info.Mode = llm.ModeRouter
		info.Autoload = deref(body.ModelsAutoload)
		return info, nil
	}
	info.Model = deref(body.ModelAlias)
	if body.DefaultGenerationSettings != nil {
		info.NCtx = deref(body.DefaultGenerationSettings.NCtx)
	}
	return info, nil
}

// Props reads one model's properties. The request carries autoload=false, so
// a model that is not loaded answers 4xx rather than being started.
func (b *llamaBackend) Props(ctx context.Context, model string) (llm.Props, error) {
	body, features, err := b.props(ctx, "props", model, modelURL(b.c.BaseURL, propsPath, model, false))
	if err != nil {
		return llm.Props{}, err
	}
	return fromPropsBody(body, features), nil
}

// Prepare makes a model answerable and reports what it answers.
//
// A router holds models unloaded, and nothing about a model can be read until
// it is loaded: the chat template is inside the model file. So this is the one
// request allowed to name a model with autoload on. A single-model server has
// nothing to load and this is a read.
//
// The model is ready when it returns, so a session never has to shape its
// first request around an answer it does not have yet.
func (b *llamaBackend) Prepare(ctx context.Context, model string) (llm.Ready, error) {
	body, features, err := b.props(ctx, "prepare", "", b.c.BaseURL+propsPath)
	if err != nil {
		return llm.Ready{}, err
	}
	if deref(body.Role) != "router" {
		// The server holds one model and it is already up, so the properties
		// it just sent are that model's.
		return fromPropsBody(body, features).Ready("props"), nil
	}
	if model == "" {
		return llm.Ready{}, &llm.Error{Kind: llm.KindBadRequest, Op: "prepare",
			Message: "No model was named: pick one from the model list"}
	}

	autoload := true
	models, err := b.Models(ctx)
	if err == nil {
		for _, m := range models {
			if m.ID == model && m.Status == llm.StatusLoaded {
				autoload = false
			}
		}
	}
	scoped, features, err := b.props(ctx, "prepare", model, modelURL(b.c.BaseURL, propsPath, model, autoload))
	if err != nil {
		return llm.Ready{}, err
	}
	return fromPropsBody(scoped, features).Ready("props"), nil
}

type llamaModelsBody struct {
	Data []llamaModelEntry `json:"data"`
}

type llamaModelEntry struct {
	ID     *string `json:"id"`
	Status *struct {
		Value    *string  `json:"value"`
		Failed   *bool    `json:"failed"`
		ExitCode *int     `json:"exit_code"`
		Args     []string `json:"args"`
	} `json:"status"`
	Architecture *struct {
		InputModalities []string `json:"input_modalities"`
	} `json:"architecture"`
	Meta *struct {
		NCtx *int `json:"n_ctx"`
	} `json:"meta"`
}

// Models lists what the server has. It sends no query parameters, so it
// cannot load anything.
func (b *llamaBackend) Models(ctx context.Context) ([]llm.Model, error) {
	var body llamaModelsBody
	if err := b.c.GetJSON(ctx, "models", "", b.c.BaseURL+modelsPath, nil, &body); err != nil {
		return nil, err
	}
	out := make([]llm.Model, 0, len(body.Data))
	for _, e := range body.Data {
		id := deref(e.ID)
		if id == "" {
			continue
		}
		m := llm.Model{ID: id, Status: llm.StatusUnloaded}
		if e.Status != nil {
			if v := deref(e.Status.Value); v != "" {
				m.Status = llm.ModelStatus(v)
			}
			m.Failed = deref(e.Status.Failed)
			m.ExitCode = deref(e.Status.ExitCode)
		}
		if e.Architecture != nil {
			m.Modalities = e.Architecture.InputModalities
		}
		if e.Meta != nil && deref(e.Meta.NCtx) > 0 {
			m.CtxHint, m.CtxSource = deref(e.Meta.NCtx), "meta"
		} else if e.Status != nil {
			if hint := ctxFromArgs(e.Status.Args); hint > 0 {
				m.CtxHint, m.CtxSource = hint, "args"
			}
		}
		out = append(out, m)
	}
	return out, nil
}

// Chat streams one completion, with the fields llama.cpp adds to the request:
// a reasoning format it can parse back out, and the template arguments that
// carry thinking settings.
func (b *llamaBackend) Chat(ctx context.Context, req llm.ChatRequest, on func(llm.Event) error) (llm.Result, error) {
	body, err := buildLlamaBody(req)
	if err != nil {
		return llm.Result{}, llm.BuildError(err)
	}
	res, err := b.c.Stream(ctx, chatPath, body, nil, req.Model, newStreamState(), on)
	return res, llm.MarkOverflow(err, llamaOverflow)
}

// AnswerNow has nothing to ask: llama.cpp cannot end a reply's thinking.
func (b *llamaBackend) AnswerNow(context.Context, string) (bool, error) {
	return false, nil
}

// llamaOverflow recognises llama.cpp's refusal of a prompt longer than the
// slot's context, which it names by error type.
func llamaOverflow(body string) bool {
	return errorField(body, "type") == "exceed_context_size_error"
}

// modelURL builds a model-scoped GET. autoload says whether the server may
// start the model to answer, so every caller states which it is asking for.
// Only Prepare passes true; naming a model with autoload on is what turns a
// read into a load.
func modelURL(base, path, model string, autoload bool) string {
	if model == "" {
		return base + path
	}
	q := url.Values{}
	q.Set("model", model)
	q.Set("autoload", strconv.FormatBool(autoload))
	return base + path + "?" + q.Encode()
}

// fromPropsBody reduces one /props response, scoped or not, to the fields the
// harness reads.
func fromPropsBody(body propsBody, features llm.Features) llm.Props {
	p := llm.Props{
		Model:      deref(body.ModelAlias),
		TotalSlots: deref(body.TotalSlots),
		Build:      deref(body.BuildInfo),
		Sleeping:   deref(body.IsSleeping),
		Features:   features,
	}
	if body.DefaultGenerationSettings != nil {
		p.NCtx = deref(body.DefaultGenerationSettings.NCtx)
	}
	if body.ChatTemplateCaps != nil {
		p.Caps = llm.Caps{
			Known:             true,
			ToolCalls:         body.ChatTemplateCaps["supports_tool_calls"],
			ParallelToolCalls: body.ChatTemplateCaps["supports_parallel_tool_calls"],
			ReasoningEffort:   body.ChatTemplateCaps["supports_reasoning_effort"],
			SystemRole:        body.ChatTemplateCaps["supports_system_role"],
			PreserveReasoning: body.ChatTemplateCaps["supports_preserve_reasoning"],
		}
	}
	return p
}

// ctxFromArgs divides the launch context size by the slot count, which is
// what one conversation actually gets. Zero when the args did not say.
func ctxFromArgs(args []string) int {
	ctxSize, parallel := 0, 1
	for i := 0; i < len(args)-1; i++ {
		switch args[i] {
		case "--ctx-size", "-c":
			if n, err := strconv.Atoi(args[i+1]); err == nil && n > 0 {
				ctxSize = n
			}
		case "--parallel", "-np":
			if n, err := strconv.Atoi(args[i+1]); err == nil && n > 0 {
				parallel = n
			}
		}
	}
	if ctxSize == 0 {
		return 0
	}
	return ctxSize / parallel
}

// budget is the fallback for a template that cannot take a named effort
// level. High and xhigh are both -1, which llama.cpp reads as unbounded:
// there is nothing above unbounded left to ask such a template for.
var budget = map[llm.Effort]int{
	llm.EffortLow: 2048, llm.EffortMedium: 8192, llm.EffortHigh: -1, llm.EffortXHigh: -1,
}

// applyEffort writes the thinking fields. Omitting the field and setting it
// to a level the template did not ask for are different requests. A template
// that knows none of the three names refuses the request rather than guessing,
// which is the model server's answer to give.
func applyEffort(body, kwargs map[string]any, e llm.Effort, caps llm.Caps) {
	switch {
	case e == llm.EffortAuto:
	case e == llm.EffortOff:
		body["reasoning_budget"] = 0
		kwargs["enable_thinking"] = false
	case caps.Known && caps.ReasoningEffort:
		body["reasoning_effort"] = string(e)
	default:
		if b, ok := budget[e]; ok {
			body["reasoning_budget"] = b
		}
	}
}

// applyPreserve names the kwarg that keeps earlier thinking in the prompt. It
// is sent only where the capability says the template acts on it, which is the
// only case where the value changes anything.
func applyPreserve(kwargs map[string]any, preserve bool, caps llm.Caps) {
	if caps.Known && caps.PreserveReasoning {
		kwargs["preserve_reasoning"] = preserve
	}
}

// buildLlamaBody renders the wire request. It is a map because the field set
// is conditional, and a map also marshals with sorted keys for the tests.
func buildLlamaBody(req llm.ChatRequest) ([]byte, error) {
	body := baseBody(req)
	body["reasoning_format"] = "deepseek"
	// top_k and repeat_penalty are this server's, and the OpenAI API defines
	// neither, so they are built here rather than in the shared body.
	if req.TopK != nil {
		body["top_k"] = *req.TopK
	}
	if req.RepeatPenalty != nil {
		body["repeat_penalty"] = *req.RepeatPenalty
	}
	kwargs := map[string]any{}
	applyEffort(body, kwargs, req.Effort, req.Caps)
	applyPreserve(kwargs, req.PreserveReasoning, req.Caps)
	if len(kwargs) > 0 {
		body["chat_template_kwargs"] = kwargs
	}
	return json.Marshal(body)
}
