package service

import (
	"os"
	"runtime"
	"testing"
)

func TestQuotedProgram(t *testing.T) {
	raw := "task=quecto-harness\ncommand=\"C:\\Program Files\\q.exe\" --no-open\n"
	if got := quotedProgram(raw); got != `C:\Program Files\q.exe` {
		t.Fatalf("quotedProgram = %q, want the quoted program", got)
	}
}

func TestMarkerPIDAndProcessAlive(t *testing.T) {
	raw := "task=quecto-harness\ncommand=\"C:\\x\\q.exe\" --no-open\nbackend=runkey\npid=9332\n"
	if got := markerPID(raw); got != 9332 {
		t.Fatalf("markerPID = %d, want 9332", got)
	}
	if got := markerPID("no pid here\n"); got != 0 {
		t.Fatalf("markerPID without pid = %d, want 0", got)
	}
	if runtime.GOOS == "windows" {
		if !processAlive(os.Getpid()) {
			t.Fatalf("processAlive(%d) = false for own pid", os.Getpid())
		}
		if processAlive(999999) {
			t.Fatal("processAlive(999999) = true for dead pid")
		}
	}
}
