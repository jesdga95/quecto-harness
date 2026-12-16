package tui

import (
	"bufio"
	"strings"
	"testing"
)

func TestReadKeyReadsAClick(t *testing.T) {
	k, err := readKey(bufio.NewReader(strings.NewReader("\x1b[<0;20;15M")))
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	if k.Name != "mouse" || k.X != 20 || k.Y != 15 || !k.Down {
		t.Fatalf("key is %+v", k)
	}
}

func TestReadKeyReadsARelease(t *testing.T) {
	k, err := readKey(bufio.NewReader(strings.NewReader("\x1b[<0;20;15m")))
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	if k.Name != "mouse" || k.Down {
		t.Fatalf("key is %+v", k)
	}
}

func TestReadKeyReadsCtrlDotExtended(t *testing.T) {
	k, err := readKey(bufio.NewReader(strings.NewReader("\x1b[46;5u")))
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	if k.Name != "ctrl-dot" {
		t.Fatalf("key is %+v", k)
	}
}

func TestReadKeyReadsShiftTab(t *testing.T) {
	k, err := readKey(bufio.NewReader(strings.NewReader("\x1b[Z")))
	if err != nil {
		t.Fatalf("read: %v", err)
	}
	if k.Name != "shift-tab" {
		t.Fatalf("key is %+v", k)
	}
}

func TestReadKeyReadsKittyAndModifyOtherKeysShiftEnter(t *testing.T) {
	cases := []struct {
		seq  string
		want string
		r    rune
	}{
		{"\x1b[13;2u", "newline", 0},
		{"\x1b[27;2;13~", "newline", 0},
		{"\x1b[13u", "enter", 0},
		{"\x1b[99;5u", "ctrl-c", 0},
		{"\x1b[27u", "esc", 0},
		{"\x1b[9;2u", "shift-tab", 0},
		{"\x1b[97:65;2u", "", 'A'},
		{"\x1b[118;9u", "ctrl-v", 0},
		{"\x1b[118;6u", "ctrl-v", 0},
		{"\x1b[99;6u", "copy-sel", 0},
		{"\x1b[99;9u", "copy-sel", 0},
		{"\x1b[127;5u", "ctrl-w", 0},
		{"\x1b[200~\x1b[201~", "empty-paste", 0},
	}
	for _, tc := range cases {
		k, err := readKey(bufio.NewReader(strings.NewReader(tc.seq)))
		if err != nil {
			t.Fatalf("%q: %v", tc.seq, err)
		}
		if k.Name != tc.want || k.Rune != tc.r {
			t.Fatalf("%q gave %+v, want name=%q rune=%q", tc.seq, k, tc.want, tc.r)
		}
	}
}
