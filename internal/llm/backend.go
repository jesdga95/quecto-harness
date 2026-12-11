package llm

import (
	"context"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"sync"
)

// Backend is one protocol a model server speaks. Everything above this
// package works in these six calls and never learns which kind of server
// answered.
//
// Prepare carries the whole of "this model has to be ready before we can talk
// to it". A server that keeps everything loaded returns what it knows and
// does nothing else, and no caller can tell the difference.
type Backend interface {
	Detect(ctx context.Context) (Info, error)
	Models(ctx context.Context) ([]Model, error)
	Prepare(ctx context.Context, model string) (Ready, error)
	Props(ctx context.Context, model string) (Props, error)
	Chat(ctx context.Context, req ChatRequest, on func(Event) error) (Result, error)
	AnswerNow(ctx context.Context, requestID string) (bool, error)
}

// Mode is how a server holds its models. A router loads them on demand, a
// single server holds one, and a list server answers for every model it lists.
type Mode string

const (
	ModeUnknown Mode = "unknown"
	ModeRouter  Mode = "router"
	ModeSingle  Mode = "single"
	ModeList    Mode = "list"
)

// Protocol is the wire protocol an address speaks. It is named rather than
// found: several of them answer the same model list at the same address, so
// no probe can tell them apart.
type Protocol string

// The sampling fields of a ChatRequest, by the name a Spec lists them under.
const (
	SampleTemperature   = "temperature"
	SampleTopP          = "top_p"
	SampleTopK          = "top_k"
	SampleRepeatPenalty = "repeat_penalty"
	SampleSeed          = "seed"
)

// Spec is one protocol as the harness offers it. Label and Hint are what the
// agent settings show, and Sampling names the sampling fields its requests
// carry; the rest are dropped. Auth sets the credential headers on every
// request, and a nil Auth sends the key as a bearer token. Order places the
// protocol in the list, and Default marks the one a new agent starts with.
type Spec struct {
	Name     Protocol
	Label    string
	Hint     string
	Sampling []string
	Order    int
	Default  bool
	Auth     func(h http.Header, key string)
	New      func(c *Client) Backend
}

var (
	regMu    sync.RWMutex
	registry = map[Protocol]Spec{}
)

// Register adds a protocol. It is called from the init function of the file
// that implements it, and a name registered twice is a programming error.
func Register(s Spec) {
	regMu.Lock()
	defer regMu.Unlock()
	if _, dup := registry[s.Name]; dup {
		panic("llm: protocol " + string(s.Name) + " registered twice")
	}
	registry[s.Name] = s
}

func lookup(p Protocol) (Spec, bool) {
	regMu.RLock()
	defer regMu.RUnlock()
	s, ok := registry[p]
	return s, ok
}

// Protocols lists every registered protocol in its order.
func Protocols() []Spec {
	regMu.RLock()
	out := make([]Spec, 0, len(registry))
	for _, s := range registry {
		out = append(out, s)
	}
	regMu.RUnlock()
	slices.SortFunc(out, func(a, b Spec) int {
		if a.Order != b.Order {
			return a.Order - b.Order
		}
		return strings.Compare(string(a.Name), string(b.Name))
	})
	return out
}

// ValidProtocol reports whether s names a registered protocol.
func ValidProtocol(s string) bool {
	_, ok := lookup(Protocol(s))
	return ok
}

// DefaultProtocol is the protocol a new agent starts with: the one marked
// Default, or the first in order when none is.
func DefaultProtocol() Protocol {
	all := Protocols()
	for _, s := range all {
		if s.Default {
			return s.Name
		}
	}
	if len(all) > 0 {
		return all[0].Name
	}
	return ""
}

// ProtocolNames lists the registered names for a message about a rejected
// value, as "a, b or c".
func ProtocolNames() string {
	var names []string
	for _, s := range Protocols() {
		names = append(names, string(s.Name))
	}
	switch len(names) {
	case 0:
		return "a registered protocol"
	case 1:
		return names[0]
	}
	return strings.Join(names[:len(names)-1], ", ") + " or " + names[len(names)-1]
}

// Info is what one probe tells us about the server as a whole. Autoload is
// router-only; Build is set by a server that reports one; Model and NCtx are
// set by a server that holds exactly one model.
type Info struct {
	Mode     Mode
	Build    string
	Autoload bool
	Model    string
	NCtx     int
}

// backend is the protocol this address speaks. It costs nothing to build and
// holds nothing, so there is no memo to go stale and no probe to pay for.
func (c *Client) backend() Backend {
	s, ok := lookup(c.Protocol)
	if !ok || s.New == nil {
		return unknownBackend{c}
	}
	return s.New(c)
}

// unknownBackend answers for a protocol nothing registered, which every call
// reports as a bad request rather than as a server failure.
type unknownBackend struct{ c *Client }

func (b unknownBackend) err() error {
	return &Error{Kind: KindBadRequest, Op: "protocol",
		Message: "Protocol " + strconv.Quote(string(b.c.Protocol)) + " is not " + ProtocolNames() + ": pick another in the agent settings"}
}

func (b unknownBackend) Detect(context.Context) (Info, error) {
	return Info{Mode: ModeUnknown}, b.err()
}
func (b unknownBackend) Models(context.Context) ([]Model, error)        { return nil, b.err() }
func (b unknownBackend) Prepare(context.Context, string) (Ready, error) { return Ready{}, b.err() }
func (b unknownBackend) Props(context.Context, string) (Props, error)   { return Props{}, b.err() }
func (b unknownBackend) Chat(context.Context, ChatRequest, func(Event) error) (Result, error) {
	return Result{}, b.err()
}
func (b unknownBackend) AnswerNow(context.Context, string) (bool, error) { return false, nil }

// Detect asks the address about itself. It does not settle which protocol is
// spoken, only what the server running it says.
func (c *Client) Detect(ctx context.Context) (Info, error) {
	return c.backend().Detect(ctx)
}

func (c *Client) Models(ctx context.Context) ([]Model, error) {
	return c.backend().Models(ctx)
}

func (c *Client) Prepare(ctx context.Context, model string) (Ready, error) {
	return c.backend().Prepare(ctx, model)
}

func (c *Client) Props(ctx context.Context, model string) (Props, error) {
	return c.backend().Props(ctx, model)
}

func (c *Client) Chat(ctx context.Context, req ChatRequest, on func(Event) error) (Result, error) {
	return c.backend().Chat(ctx, req, on)
}

// AnswerNow asks the server to end the thinking of the request sent with
// requestID. It answers true when the server took it, and false with no
// error when there was nothing to end or the protocol has no way to ask.
func (c *Client) AnswerNow(ctx context.Context, requestID string) (bool, error) {
	return c.backend().AnswerNow(ctx, requestID)
}
