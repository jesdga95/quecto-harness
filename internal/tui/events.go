package tui

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"strconv"
	"time"
)

// Event is one stream frame. Type is the event name and Data its body.
type Event struct {
	Type string
	Data json.RawMessage
	Seq  int64
}

// onFunc receives frames. It returns false to stop the stream, which a resync
// does so the snapshot can be read before the stream reopens.
type onFunc func(Event) bool

// fromFunc reports the last frame applied, which is where a reconnect starts.
type fromFunc func() int64

// backoff is the wait before each reconnect. The stream is reopened at the
// same frame, so the replay ring covers what was missed.
var backoff = []time.Duration{500 * time.Millisecond, time.Second, 2 * time.Second, 3 * time.Second}

// Stream reads a session's events until the context ends or on asks to stop.
// Transport failures reconnect at the last applied frame and are reported to
// on through a connection frame.
func Stream(ctx context.Context, c *Client, session string, from fromFunc, on onFunc) {
	fails := 0
	for ctx.Err() == nil {
		body, err := c.Events(ctx, session, from())
		if err != nil {
			on(Event{Type: "connection", Data: mustJSON(map[string]any{"connected": false})})
			wait(ctx, backoff[min(fails, len(backoff)-1)])
			fails++
			continue
		}
		fails = 0
		on(Event{Type: "connection", Data: mustJSON(map[string]any{"connected": true})})
		cont := readFrames(body, on)
		body.Close()
		if !cont || ctx.Err() != nil {
			return
		}
		wait(ctx, backoff[0])
	}
}

// readFrames parses one connection. It returns false when on stops the stream.
func readFrames(body io.Reader, on onFunc) bool {
	r := bufio.NewReaderSize(body, 64<<10)
	var name string
	var seq int64
	var data bytes.Buffer
	for {
		line, err := r.ReadBytes('\n')
		eof := err != nil
		line = bytes.TrimRight(line, "\r\n")
		if len(line) == 0 {
			// A blank line ends a frame, and so does the end of the stream.
			if name != "" || data.Len() > 0 {
				ev := Event{Type: name, Data: json.RawMessage(append([]byte(nil), data.Bytes()...)), Seq: seq}
				name, seq = "", 0
				data.Reset()
				if !on(ev) {
					return false
				}
			}
		} else {
			switch {
			case line[0] == ':':
			case bytes.HasPrefix(line, []byte("id:")):
				seq, _ = strconv.ParseInt(string(bytes.TrimSpace(line[3:])), 10, 64)
			case bytes.HasPrefix(line, []byte("event:")):
				name = string(bytes.TrimSpace(line[6:]))
			case bytes.HasPrefix(line, []byte("data:")):
				if data.Len() > 0 {
					data.WriteByte('\n')
				}
				data.Write(bytes.TrimSpace(line[5:]))
			}
		}
		if eof {
			return true
		}
	}
}

func wait(ctx context.Context, d time.Duration) {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
	case <-t.C:
	}
}

func mustJSON(v any) json.RawMessage {
	raw, _ := json.Marshal(v)
	return raw
}
