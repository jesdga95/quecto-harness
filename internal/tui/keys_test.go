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
