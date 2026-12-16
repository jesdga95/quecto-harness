package tui

import (
	"bufio"
	"fmt"
	"io"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

// key is one press. Name covers what is not a rune: enter, newline, esc, up,
// down, left, right, delete, home, end, pageup, pagedown, ctrl-a and so on.
// Paste carries a bracketed paste whole.
type key struct {
	Name  string
	Rune  rune
	Paste string
	// X and Y are the click cell, one-based, and Down is a press. Btn is the
	// SGR button, 64 and 65 being the wheel.
	X, Y int
	Btn  int
	Down bool
}

// is matches a named key, or the plain rune of the same name.
func (k key) is(name string) bool {
	if k.Name == name {
		return true
	}
	if len(name) == 1 {
		return k.Rune == rune(name[0])
	}
	return false
}

// byteReader reads bytes with an optional timeout so a lone Escape key does
// not hang waiting for a following CSI byte.
type byteReader struct {
	br     *bufio.Reader
	ch     chan byte
	eof    bool
	queued []byte
}

func newLiveByteReader(r io.Reader) *byteReader {
	ch := make(chan byte, 4096)
	go func() {
		buf := make([]byte, 1024)
		for {
			n, err := r.Read(buf)
			for i := 0; i < n; i++ {
				ch <- buf[i]
			}
			if err != nil {
				close(ch)
				return
			}
		}
	}()
	return &byteReader{ch: ch}
}

func (b *byteReader) ReadByte() (byte, error) {
	if len(b.queued) > 0 {
		v := b.queued[0]
		b.queued = b.queued[1:]
		return v, nil
	}
	if b.br != nil {
		return b.br.ReadByte()
	}
	v, ok := <-b.ch
	if !ok {
		b.eof = true
		return 0, io.EOF
	}
	return v, nil
}

func (b *byteReader) ReadByteTimeout(d time.Duration) (byte, bool) {
	if len(b.queued) > 0 {
		v := b.queued[0]
		b.queued = b.queued[1:]
		return v, true
	}
	if b.br != nil {
		v, err := b.br.ReadByte()
		return v, err == nil
	}
	// Fast path: avoid allocating a timer when bytes are already buffered
	// (e.g. during rapid trackpad wheel bursts or bracketed pastes).
	select {
	case v, ok := <-b.ch:
		if !ok {
			b.eof = true
			return 0, false
		}
		return v, true
	default:
	}
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case v, ok := <-b.ch:
		if !ok {
			b.eof = true
			return 0, false
		}
		return v, true
	case <-t.C:
		return 0, false
	}
}

func (b *byteReader) pushBack(v byte) {
	b.queued = append([]byte{v}, b.queued...)
}

// readKeys reads the terminal into key values.
func readKeys(r io.Reader, out chan<- key) {
	br := newLiveByteReader(r)
	for {
		k, err := readKeyFrom(br)
		if err != nil {
			close(out)
			return
		}
		out <- k
	}
}

func readKey(r *bufio.Reader) (key, error) {
	return readKeyFrom(&byteReader{br: r})
}

func readKeyFrom(r *byteReader) (key, error) {
	b, err := r.ReadByte()
	if err != nil {
		return key{}, err
	}
	switch {
	case b == 0x1b:
		return escapeFrom(r)
	case b == '\r':
		return key{Name: "enter"}, nil
	case b == '\n':
		return key{Name: "newline"}, nil
	case b == '\t':
		return key{Name: "tab"}, nil
	case b == 0x7f || b == 0x08:
		return key{Name: "backspace"}, nil
	case b == 0x1e:
		return key{Name: "ctrl-dot"}, nil
	case b >= 1 && b <= 26:
		return key{Name: fmt.Sprintf("ctrl-%c", 'a'+b-1)}, nil
	}
	if b < utf8.RuneSelf {
		return key{Rune: rune(b)}, nil
	}
	buf := []byte{b}
	for !utf8.FullRune(buf) && len(buf) < utf8.UTFMax {
		next, err := r.ReadByte()
		if err != nil {
			return key{}, err
		}
		buf = append(buf, next)
	}
	r0, _ := utf8.DecodeRune(buf)
	return key{Rune: r0}, nil
}

// escapeFrom reads what follows ESC: a CSI/SS3 sequence, Alt-Enter, Alt-b/f,
// a bracketed paste, or a bare Escape key.
func escapeFrom(r *byteReader) (key, error) {
	next, ok := r.ReadByteTimeout(25 * time.Millisecond)
	if !ok {
		return key{Name: "esc"}, nil
	}
	switch next {
	case '\r', '\n':
		return key{Name: "newline"}, nil
	case 'b':
		return key{Name: "word-left"}, nil
	case 'f':
		return key{Name: "word-right"}, nil
	case 0x7f, 0x08:
		return key{Name: "ctrl-w"}, nil
	}
	if next != '[' && next != 'O' {
		r.pushBack(next)
		return key{Name: "esc"}, nil
	}
	var seq []byte
	for {
		b, ok := r.ReadByteTimeout(25 * time.Millisecond)
		if !ok {
			return key{Name: "esc"}, nil
		}
		seq = append(seq, b)
		if (b >= 'A' && b <= 'Z') || (b >= 'a' && b <= 'z') || b == '~' {
			break
		}
		if len(seq) > 20 {
			break
		}
	}
	s := string(seq)
	// Extended key encoding: CSI code;mods u and CSI 27;mods;code ~.
	switch {
	case strings.HasSuffix(s, "u"):
		parts := strings.Split(strings.TrimSuffix(s, "u"), ";")
		if len(parts) == 2 {
			code, _ := strconv.Atoi(parts[0])
			mods, _ := strconv.Atoi(parts[1])
			switch {
			case code == 46 && mods >= 5:
				return key{Name: "ctrl-dot"}, nil
			case code == 9 && mods == 2:
				return key{Name: "shift-tab"}, nil
			case code == 13 && mods >= 2:
				return key{Name: "newline"}, nil
			}
		}
	case strings.HasPrefix(s, "27;") && strings.HasSuffix(s, "~"):
		parts := strings.Split(strings.TrimSuffix(s, "~"), ";")
		if len(parts) == 3 {
			code, _ := strconv.Atoi(parts[2])
			mods, _ := strconv.Atoi(parts[1])
			switch {
			case code == 46 && mods >= 5:
				return key{Name: "ctrl-dot"}, nil
			case code == 9 && (mods == 1 || mods == 2):
				return key{Name: "shift-tab"}, nil
			case code == 13 && mods >= 2:
				return key{Name: "newline"}, nil
			}
		}
	}
	if strings.HasPrefix(s, "<") {
		m := strings.TrimSuffix(s, "M")
		down := !strings.HasSuffix(s, "m")
		parts := strings.Split(strings.TrimSuffix(m, "m"), ";")
		if len(parts) == 3 {
			btn, _ := strconv.Atoi(strings.TrimPrefix(parts[0], "<"))
			x, _ := strconv.Atoi(parts[1])
			y, _ := strconv.Atoi(parts[2])
			return key{Name: "mouse", X: x, Y: y, Btn: btn, Down: down}, nil
		}
	}
	switch s {
	case "Z":
		return key{Name: "shift-tab"}, nil
	case "A":
		return key{Name: "up"}, nil
	case "B":
		return key{Name: "down"}, nil
	case "C":
		return key{Name: "right"}, nil
	case "D":
		return key{Name: "left"}, nil
	case "1;2A":
		return key{Name: "shift-up"}, nil
	case "1;2B":
		return key{Name: "shift-down"}, nil
	case "1;2C":
		return key{Name: "shift-right"}, nil
	case "1;2D":
		return key{Name: "shift-left"}, nil
	case "1;3C", "1;5C", "1;9C":
		return key{Name: "word-right"}, nil
	case "1;3D", "1;5D", "1;9D":
		return key{Name: "word-left"}, nil
	case "3~":
		return key{Name: "delete"}, nil
	case "5~":
		return key{Name: "pageup"}, nil
	case "6~":
		return key{Name: "pagedown"}, nil
	case "H", "1~", "7~":
		return key{Name: "home"}, nil
	case "F", "4~", "8~":
		return key{Name: "end"}, nil
	case "200~":
		var body []byte
		for {
			b, err := r.ReadByte()
			if err != nil {
				return key{Paste: string(body)}, nil
			}
			body = append(body, b)
			if len(body) >= 6 && string(body[len(body)-6:]) == "\x1b[201~" {
				return key{Paste: string(body[:len(body)-6])}, nil
			}
		}
	}
	return key{Name: "esc"}, nil
}
