package routines

import (
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
)

type fake struct {
	ran   int
	busy  bool
	names []string
	modes []config.Mode
}

func (f *fake) RunPrompt(_, name, _ string, mode config.Mode) (string, error) {
	f.ran++
	f.names, f.modes = append(f.names, name), append(f.modes, mode)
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

// A routine deleted, paused or moved to another time after it fell due is
// not started, and one edited otherwise starts as it stands.
func TestStartDueReadsTheRoutineAsItStands(t *testing.T) {
	s, err := Open(filepath.Join(t.TempDir(), "routines.json"))
	if err != nil {
		t.Fatal(err)
	}
	now := friday
	s.now = func() time.Time { return now }
	for _, name := range []string{"kept", "deleted", "paused", "moved", "edited", "once"} {
		r := Routine{Name: name, Prompt: "p", Repeat: RepeatDaily, Time: "11:00", Mode: config.ModeFull, Enabled: true}
		if name == "once" {
			r.Repeat, r.Date = RepeatOnce, "2026-12-04"
		}
		if _, err := s.Save(r); err != nil {
			t.Fatal(err)
		}
	}
	now = friday.Add(time.Hour)
	due := s.moveOn()
	list := s.List()
	if err := s.Delete(list[1].ID); err != nil {
		t.Fatal(err)
	}
	// Each edit is saved from the copy a page loaded before the run fell due.
	paused, moved, edited, once := list[2], list[3], list[4], list[5]
	paused.Enabled = false
	moved.Time = "18:00"
	edited.Mode = config.ModeAsk
	once.Enabled = false
	for _, r := range []Routine{paused, moved, edited, once} {
		if _, err := s.Save(r); err != nil {
			t.Fatal(err)
		}
	}
	f := &fake{}
	s.startDue(due, f)
	if !slices.Equal(f.names, []string{"kept", "edited"}) || f.modes[1] != config.ModeAsk {
		t.Fatalf("started %v in %v", f.names, f.modes)
	}
}

// While a routine's last conversation is going, neither the schedule nor Run
// now starts another, however many runs were skipped since.
func TestABusyRoutineStartsNothing(t *testing.T) {
	s, err := Open(filepath.Join(t.TempDir(), "routines.json"))
	if err != nil {
		t.Fatal(err)
	}
	now := friday
	s.now = func() time.Time { return now }
	r, err := s.Save(Routine{Name: "n", Prompt: "p", Repeat: RepeatDaily, Time: "11:00", Enabled: true})
	if err != nil {
		t.Fatal(err)
	}
	f := &fake{}
	now = friday.Add(time.Hour)
	s.runDue(f)
	f.busy = true
	for day := 1; day <= 2; day++ {
		now = friday.Add(time.Duration(day)*24*time.Hour + time.Hour)
		s.runDue(f)
	}
	for range maxRuns {
		if _, err := s.RunNow(r.ID, f); err != nil {
			t.Fatal(err)
		}
	}
	runs := s.List()[0].Runs
	if f.ran != 1 || len(runs) != maxRuns || runs[0].Error == "" {
		t.Fatalf("ran %d, runs %+v", f.ran, runs)
	}
}

// A run whose history cannot be written still holds the routine, and Run now
// says the write failed.
func TestAFailedWriteStillHoldsTheRoutine(t *testing.T) {
	s, err := Open(filepath.Join(t.TempDir(), "routines.json"))
	if err != nil {
		t.Fatal(err)
	}
	r, err := s.Save(Routine{Name: "n", Prompt: "p", Repeat: RepeatDaily, Time: "11:00", Enabled: true})
	if err != nil {
		t.Fatal(err)
	}
	// Nothing can be renamed over a directory, whoever runs the test.
	s.path = t.TempDir()
	f := &fake{}
	if _, err := s.RunNow(r.ID, f); err == nil {
		t.Error("a run whose history was not written reported no error")
	}
	f.busy = true
	if run, _ := s.RunNow(r.ID, f); f.ran != 1 || run.Session != "" {
		t.Fatalf("ran %d, second run %+v", f.ran, run)
	}
}

// Turning catch up off drops a start that is due only because it catches up,
// and leaves one that is on time.
func TestTurningCatchUpOffDropsALateStart(t *testing.T) {
	for _, tc := range []struct {
		after time.Duration
		want  int
	}{{2 * time.Hour, 0}, {time.Hour, 1}} {
		s, err := Open(filepath.Join(t.TempDir(), "routines.json"))
		if err != nil {
			t.Fatal(err)
		}
		now := friday
		s.now = func() time.Time { return now }
		r, err := s.Save(Routine{Name: "n", Prompt: "p", Repeat: RepeatDaily, Time: "11:00", Enabled: true, CatchUp: true})
		if err != nil {
			t.Fatal(err)
		}
		now = friday.Add(tc.after)
		due := s.moveOn()
		r.CatchUp = false
		if _, err := s.Save(r); err != nil {
			t.Fatal(err)
		}
		f := &fake{}
		s.startDue(due, f)
		if f.ran != tc.want {
			t.Errorf("%s after 10:00: ran %d, want %d", tc.after, f.ran, tc.want)
		}
	}
}

// A zone that stops loading records its error and starts nothing, and the
// routine still finds its busy run once the zone loads again.
func TestAZoneErrorKeepsTheBusyRun(t *testing.T) {
	s, err := Open(filepath.Join(t.TempDir(), "routines.json"))
	if err != nil {
		t.Fatal(err)
	}
	now := friday
	s.now = func() time.Time { return now }
	if _, err := s.Save(Routine{Name: "n", Prompt: "p", Repeat: RepeatDaily, Time: "11:00", Enabled: true}); err != nil {
		t.Fatal(err)
	}
	f := &fake{busy: true}
	now = friday.Add(time.Hour)
	s.runDue(f)
	zone := s.list[0].Zone
	s.list[0].Zone = "Nowhere/Else"
	now = friday.Add(25 * time.Hour)
	s.runDue(f)
	s.runDue(f)
	if f.ran != 1 || s.list[0].Runs[0].Error != "No time zone is named Nowhere/Else" {
		t.Fatalf("ran %d, runs %+v", f.ran, s.list[0].Runs)
	}
	s.list[0].Zone = zone
	now = friday.Add(49 * time.Hour)
	s.runDue(f)
	if f.ran != 1 {
		t.Fatalf("ran %d times beside a busy run", f.ran)
	}
}

// A routine moved to another time zone after it fell due is not started on
// the old one.
func TestANewZoneDropsAPendingStart(t *testing.T) {
	s, err := Open(filepath.Join(t.TempDir(), "routines.json"))
	if err != nil {
		t.Fatal(err)
	}
	bogota, err := time.LoadLocation("America/Bogota")
	if err != nil {
		t.Fatal(err)
	}
	now := time.Date(2026, 12, 4, 10, 0, 0, 0, bogota)
	s.now = func() time.Time { return now }
	r, err := s.Save(Routine{Name: "n", Prompt: "p", Repeat: RepeatDaily, Time: "11:00", Zone: "America/Bogota", Enabled: true})
	if err != nil {
		t.Fatal(err)
	}
	now = now.Add(time.Hour)
	due := s.moveOn()
	r.Zone = "Asia/Tokyo"
	if _, err := s.Save(r); err != nil {
		t.Fatal(err)
	}
	f := &fake{}
	s.startDue(due, f)
	if f.ran != 0 {
		t.Fatalf("started %d runs on the old zone", f.ran)
	}
}
