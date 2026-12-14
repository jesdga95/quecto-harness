package tui

import (
	"bufio"
	"fmt"
	"io"
	"strconv"
	"strings"
	"unicode/utf8"
)

// key is one press. Name covers what is not a rune: enter, esc, up, down,
// pageup, pagedown, ctrl-a and so on. paste carries a bracketed paste whole.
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

// readKeys reads the terminal into key values.
func readKeys(r io.Reader, out chan<- key) {
	br := bufio.NewReaderSize(r, 1<<20)
	for {
		k, err := readKey(br)
		if err != nil {
			close(out)
			return
		}
		out <- k
	}
}

func readKey(r *bufio.Reader) (key, error) {
	b, err := r.ReadByte()
	if err != nil {
		return key{}, err
	}
	switch {
	case b == 0x1b:
		return escape(r)
	case b == '\r' || b == '\n':
		return key{Name: "enter"}, nil
	case b == 0x7f || b == 0x08:
		return key{Name: "backspace"}, nil
	case b == 0x03:
		return key{Name: "ctrl-c"}, nil
	case b == 0x0f:
		return key{Name: "ctrl-o"}, nil
	case b == 0x15:
		return key{Name: "ctrl-u"}, nil
	case b == 0x04:
		return key{Name: "ctrl-d"}, nil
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

// escape reads what follows ESC: an arrow or page sequence, a bracketed paste,
// or the Escape key on its own.
func escape(r *bufio.Reader) (key, error) {
	next, err := r.ReadByte()
	if err != nil {
		return key{Name: "esc"}, nil
	}
	if next != '[' && next != 'O' {
		r.UnreadByte()
		return key{Name: "esc"}, nil
	}
	var seq []byte
	for {
		b, err := r.ReadByte()
		if err != nil {
			return key{Name: "esc"}, nil
		}
		seq = append(seq, b)
		if (b >= 'A' && b <= 'Z') || (b >= 'a' && b <= 'z') || b == '~' {
			break
		}
		if len(seq) > 16 {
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
			case code == 9 && mods == 1:
				return key{Name: "shift-tab"}, nil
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
	switch {
	case s == "Z":
		return key{Name: "shift-tab"}, nil
	case len(s) == 1 && (s == "A" || s == "B" || s == "C" || s == "D"):
		return key{Name: map[string]string{"A": "up", "B": "down", "C": "right", "D": "left"}[s]}, nil
	case s == "5~":
		return key{Name: "pageup"}, nil
	case s == "6~":
		return key{Name: "pagedown"}, nil
	case s == "H" || s == "1~":
		return key{Name: "home"}, nil
	case s == "F" || s == "4~":
		return key{Name: "end"}, nil
	case s == "200~":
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
