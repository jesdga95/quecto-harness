package routines

import (
	"path/filepath"
	"testing"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
)

type fake struct {
	ran  int
	busy bool
}

func (f *fake) RunPrompt(_, _, _ string, _ config.Mode) (string, error) {
	f.ran++
	return "s", nil
}
func (f *fake) Running(string) bool { return f.busy }

// A Friday, after nine.
var friday = time.Date(2026, 12, 4, 10, 0, 0, 0, time.Local)

func TestAfter(t *testing.T) {
	for _, tc := range []struct {
		r    Routine
		want string
	}{
		{Routine{Repeat: RepeatDaily, Time: "11:00"}, "2026-12-04 11:00"},
		{Routine{Repeat: RepeatDaily, Time: "09:00"}, "2026-12-05 09:00"},
		{Routine{Repeat: RepeatWeekdays, Time: "09:00"}, "2026-12-07 09:00"},
		{Routine{Repeat: RepeatWeekly, Day: time.Friday, Time: "09:00"}, "2026-12-11 09:00"},
		{Routine{Repeat: RepeatOnce, Date: "2026-12-24", Time: "08:00"}, "2026-12-24 08:00"},
		{Routine{Repeat: RepeatOnce, Date: "2026-12-01", Time: "08:00"}, ""},
	} {
		got := ""
		if next := tc.r.after(friday); !next.IsZero() {
			got = next.Format("2006-01-02 15:04")
		}
		if got != tc.want {
			t.Errorf("%+v = %q, want %q", tc.r, got, tc.want)
		}
	}
}

func TestRunDue(t *testing.T) {
	path := filepath.Join(t.TempDir(), "routines.json")
	s, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	now := friday
	s.now = func() time.Time { return now }
	base := Routine{Name: "n", Prompt: "p", Repeat: RepeatDaily, Time: "11:00", Enabled: true}
	kept, skipped := base, base
	kept.CatchUp = true
	for _, r := range []Routine{kept, skipped} {
		if _, err := s.Save(r); err != nil {
			t.Fatal(err)
		}
	}
	f := &fake{}
	s.runDue(f)
	if f.ran != 0 {
		t.Fatal("ran early")
	}
	// Three hours late: only the one that catches up runs, and once.
	now = friday.Add(4 * time.Hour)
	s.runDue(f)
	s.runDue(f)
	if f.ran != 1 {
		t.Fatalf("ran %d times", f.ran)
	}
	// A run still going is not overlapped.
	f.busy = true
	now = friday.Add(25 * time.Hour)
	s.runDue(f)
	again, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	runs := again.List()[0].Runs
	if f.ran != 2 || len(runs) != 2 || runs[0].Error == "" {
		t.Fatalf("ran %d, runs %+v", f.ran, runs)
	}
}

func TestCheck(t *testing.T) {
	r := Routine{Name: "n", Prompt: "p", Repeat: RepeatDaily, Time: "09:00", Mode: config.ModeFull}
	if err := r.Check(); err != nil {
		t.Fatalf("full auto was refused: %v", err)
	}
	r.Mode = "other"
	if r.Check() == nil {
		t.Fatal("an unknown mode was accepted")
	}
}
