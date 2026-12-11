package backend

import "github.com/jesdga95/quecto-harness/internal/llm"

// The names each backend registers under, for the tests that build a client.
const (
	protocolLlama     llm.Protocol = "llamacpp"
	protocolBasalt    llm.Protocol = "basalt"
	protocolChat      llm.Protocol = "chat"
	protocolResponses llm.Protocol = "responses"
	protocolAnthropic llm.Protocol = "anthropic"
)
