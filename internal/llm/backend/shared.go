// Package backend holds every protocol the harness speaks. Each lives in a
// file of its own and registers itself with llm from that file's init, so
// adding a protocol adds one file. The rest of this file and completions.go
// are what more than one protocol uses.
package backend

import (
	"encoding/json"
	"strings"

	"github.com/jesdga95/quecto-harness/internal/llm"
)

// deref reads a pointer field that may be absent. Absent is the zero value,
// which callers must not confuse with a value the server actually sent.
func deref[T any](p *T) T {
	var zero T
	if p == nil {
		return zero
	}
	return *p
}

func derefOr[T any](p *T, d T) T {
	if p == nil {
		return d
	}
	return *p
}

func fallback(s, d string) string {
	if strings.TrimSpace(s) == "" {
		return d
	}
	return s
}

func emit(on func(llm.Event) error, ev llm.Event) error {
	if on == nil {
		return nil
	}
	return on(ev)
}

// partial accumulates one tool call across fragments. Builds resend the id
// and the name inconsistently, so both are accumulated defensively.
type partial struct {
	id   strings.Builder
	name strings.Builder
	args strings.Builder
}

// appendOnce skips a fragment that repeats the whole of what is there, which
// is how a build that resends the id or the name on every fragment is handled.
// A piece of a name often occurs in the part already assembled, so anything
// short of the whole is appended.
func appendOnce(b *strings.Builder, s string) {
	if s == "" || b.String() == s {
		return
	}
	b.WriteString(s)
}

// errorField reads one string field of the error object in a response body,
// the shape most servers share.
func errorField(body, field string) string {
	var wrapper struct {
		Error map[string]any `json:"error"`
	}
	if json.Unmarshal([]byte(strings.TrimSpace(body)), &wrapper) != nil {
		return ""
	}
	v, _ := wrapper.Error[field].(string)
	return v
}
