package agent

import (
	"encoding/json"

	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/prompts"
)

// repeats counts the identical tool calls a turn has made in a row, and the
// reads of one file in a row whatever their ranges. Two calls are identical
// when the name and the arguments match, key order aside.
type repeats struct {
	key   string
	n     int
	path  string
	reads int
}

// untracked calls change only the session's own records, and are made again
// by design, so they neither count nor break a run of other calls.
var untracked = map[string]bool{"todo_write": true, "write_plan": true}

// see counts one call and answers with the note its result carries, empty
// below the thresholds.
func (r *repeats) see(call llm.ToolCall) string {
	name := call.Function.Name
	if untracked[name] {
		return ""
	}
	key := name + "\x00" + canonical(call.Function.Arguments)
	if key == r.key {
		r.n++
	} else {
		r.key, r.n = key, 1
	}
	path := readPath(call)
	if path != "" && path == r.path {
		r.reads++
	} else {
		r.path, r.reads = path, 1
	}
	switch {
	case r.n == 3:
		return prompts.Repeat(name, r.n, false)
	case r.n == 5 || r.n >= 8:
		return prompts.Repeat(name, r.n, true)
	case path != "" && (r.reads == 4 || r.reads == 6 || r.reads >= 8):
		return prompts.Reread(path, r.reads)
	}
	return ""
}

// readPath is the file a read call names, empty for any other call.
func readPath(call llm.ToolCall) string {
	if call.Function.Name != "read" {
		return ""
	}
	var args struct {
		Path string `json:"path"`
	}
	if json.Unmarshal([]byte(call.Function.Arguments), &args) != nil {
		return ""
	}
	return args.Path
}

// reset starts counting again, for when a message from outside the turn
// arrives and may have changed what a call would find.
func (r *repeats) reset() {
	r.key, r.n, r.path, r.reads = "", 0, "", 0
}

// canonical renders arguments with their keys sorted, which is what
// encoding/json does for a map. Arguments that do not decode are compared as
// they were sent.
func canonical(raw string) string {
	var v any
	if err := json.Unmarshal([]byte(raw), &v); err != nil {
		return raw
	}
	out, err := json.Marshal(v)
	if err != nil {
		return raw
	}
	return string(out)
}
