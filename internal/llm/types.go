package llm

import (
	"encoding/base64"
	"encoding/json"
)

type Message struct {
	Role    string `json:"role"`
	Content string `json:"content,omitempty"`
	// Parts carry a message the endpoint takes as an array rather than a
	// string, which is how an image travels. They replace Content when set.
	Parts []Part `json:"-"`
	// ReasoningContent is the thinking that came with an assistant message.
	// Sent back so the prompt matches what the model generated; a template
	// that cannot place it ignores it.
	ReasoningContent string     `json:"reasoning_content,omitempty"`
	ToolCalls        []ToolCall `json:"tool_calls,omitempty"`
	ToolCallID       string     `json:"tool_call_id,omitempty"`
	Name             string     `json:"name,omitempty"`
	// Replay is an assistant reply's Result.Replay. The backend that wrote it
	// sends it in place of the fields above; any other ignores it.
	Replay json.RawMessage `json:"-"`
}

// Part is one piece of a multimodal message: a run of text, or an image, a
// document or a video as a data URI. The JSON tags are the chat endpoint's.
type Part struct {
	Type     string    `json:"type"`
	Text     string    `json:"text,omitempty"`
	ImageURL *ImageURL `json:"image_url,omitempty"`
	File     *FileData `json:"file,omitempty"`
	VideoURL *ImageURL `json:"video_url,omitempty"`
}

type ImageURL struct {
	URL string `json:"url"`
}

// FileData is a document sent by value, under the name the model reads it by.
type FileData struct {
	Filename string `json:"filename"`
	FileData string `json:"file_data"`
}

func TextPart(text string) Part { return Part{Type: "text", Text: text} }

// ImagePart carries the bytes inline, which is the only shape the endpoint
// takes: it has no route to a file on this machine.
func ImagePart(mime string, data []byte) Part {
	return Part{Type: "image_url", ImageURL: &ImageURL{URL: dataURI(mime, data)}}
}

// DocumentPart carries a whole document inline. The server reads it again on
// every turn and gives the same text for the same bytes.
func DocumentPart(name, mime string, data []byte) Part {
	return Part{Type: "file", File: &FileData{Filename: name, FileData: dataURI(mime, data)}}
}

// VideoPart carries a whole video inline. Only a user message may hold one.
func VideoPart(mime string, data []byte) Part {
	return Part{Type: "video_url", VideoURL: &ImageURL{URL: dataURI(mime, data)}}
}

func dataURI(mime string, data []byte) string {
	return "data:" + mime + ";base64," + base64.StdEncoding.EncodeToString(data)
}

// MarshalJSON writes content as a string, or as the array of parts when the
// message carries one, which is the shape the endpoint takes for both.
func (m Message) MarshalJSON() ([]byte, error) {
	wire := struct {
		Role             string     `json:"role"`
		Content          any        `json:"content,omitempty"`
		ReasoningContent string     `json:"reasoning_content,omitempty"`
		ToolCalls        []ToolCall `json:"tool_calls,omitempty"`
		ToolCallID       string     `json:"tool_call_id,omitempty"`
		Name             string     `json:"name,omitempty"`
	}{
		Role: m.Role, ReasoningContent: m.ReasoningContent,
		ToolCalls: m.ToolCalls, ToolCallID: m.ToolCallID, Name: m.Name,
	}
	switch {
	case len(m.Parts) > 0:
		wire.Content = m.Parts
	case m.Content != "":
		wire.Content = m.Content
	}
	return json.Marshal(wire)
}

type ToolCall struct {
	ID       string       `json:"id"`
	Type     string       `json:"type"`
	Function FunctionCall `json:"function"`
}

type FunctionCall struct {
	Name      string `json:"name"`
	Arguments string `json:"arguments"`
}

type Tool struct {
	Type     string       `json:"type"`
	Function FunctionSpec `json:"function"`
}

type FunctionSpec struct {
	Name        string          `json:"name"`
	Description string          `json:"description"`
	Parameters  json.RawMessage `json:"parameters"`
}

// Effort is the thinking level. Auto and off are the harness's own; low,
// medium and high are the names chat templates agree on, and xhigh is the
// level above them. Each backend turns it into fields of its own request.
type Effort string

const (
	// Auto sends no thinking field at all. That is not the same as off: the
	// template decides.
	EffortAuto   Effort = "auto"
	EffortOff    Effort = "off"
	EffortLow    Effort = "low"
	EffortMedium Effort = "medium"
	EffortHigh   Effort = "high"
	// XHigh is above high. A server that does not take the name refuses the
	// request, which is the model server's answer to give.
	EffortXHigh Effort = "xhigh"
)

// ValidEffort reports whether s is one of the six levels.
func ValidEffort(s string) bool {
	switch Effort(s) {
	case EffortAuto, EffortOff, EffortLow, EffortMedium, EffortHigh, EffortXHigh:
		return true
	}
	return false
}

// ChatRequest is the harness-level request. Each backend renders it into its
// own wire body, so a caller never names a protocol field.
type ChatRequest struct {
	Model    string
	Messages []Message
	Tools    []Tool
	Effort   Effort
	// PreserveReasoning asks the template to keep thinking from earlier turns
	// in the prompt rather than dropping it.
	PreserveReasoning bool
	// Sampling. A nil field is left out of the body, so the server's own
	// default stands, and a backend whose protocol has no such field drops it.
	Temperature   *float64
	TopP          *float64
	Seed          *int
	TopK          *int
	RepeatPenalty *float64
	Caps          Caps
	// MaxTokens caps the generation. Zero leaves it to the server, which is
	// what a turn wants; a request sent only for its usage report sets it to 1.
	MaxTokens int
	// Session and RequestID name the conversation and the request. Only a
	// backend whose server reads them sends them.
	Session   string
	RequestID string
}

// Usage is what one request reports it spent. PromptTokens counts the cached
// part too. CachedTokens is nil where the server did not say, which is not the
// same as a cache that held nothing.
type Usage struct {
	PromptTokens     int  `json:"prompt_tokens"`
	CompletionTokens int  `json:"completion_tokens"`
	TotalTokens      int  `json:"total_tokens"`
	CachedTokens     *int `json:"cached_tokens,omitempty"`
}

type Timings struct {
	PromptN            int
	PromptPerSecond    float64
	PredictedN         int
	PredictedPerSecond float64
	CacheN             int
}
