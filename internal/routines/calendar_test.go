package routines

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
)

func instant(s string) time.Time {
	v, err := time.Parse(time.RFC3339, s)
	if err != nil {
		panic(err)
	}
	return v
}

func TestCronDates(t *testing.T) {
	ny, err := time.LoadLocation("America/New_York")
	if err != nil {
		t.Fatal(err)
	}
	for _, tt := range []struct {
		expr, after, want string
		zone              *time.Location
	}{
		{"30 2 * * *", "2026-03-08T00:00:00-05:00", "2026-03-09T02:30:00-04:00", ny},
		{"30 1 * * *", "2026-11-01T00:00:00-04:00", "2026-11-01T01:30:00-04:00", ny},
		{"30 1 * * *", "2026-11-01T01:30:00-04:00", "2026-11-02T01:30:00-05:00", ny},
		{"30 1 * * *", "2026-11-01T01:00:00-05:00", "2026-11-02T01:30:00-05:00", ny},
		{"5-20/5 1,4 29 2 *", "2096-02-29T04:20:00Z", "2104-02-29T01:05:00Z", time.UTC},
		{"0 0 31 2 7", "2026-02-01T00:00:00Z", "2026-02-08T00:00:00Z", time.UTC},
		{"0 0 */2 * 1", "2026-11-28T12:00:00Z", "2026-11-29T00:00:00Z", time.UTC},
		{"0 0 1,* * 1", "2026-11-28T12:00:00Z", "2026-11-30T00:00:00Z", time.UTC},
		{"0 0 *,1 * 1", "2026-11-28T12:00:00Z", "2026-11-30T00:00:00Z", time.UTC},
		{"0 0 1 * 1-7", "2026-11-28T12:00:00Z", "2026-12-01T00:00:00Z", time.UTC},
		{"@hourly", "2026-03-02T14:59:00Z", "2026-03-02T15:00:00Z", time.UTC},
		{"@daily", "2026-03-02T00:00:00Z", "2026-03-03T00:00:00Z", time.UTC},
	} {
		spec, err := parseSchedule(tt.expr)
		if err != nil {
			t.Fatal(err)
		}
		got := spec.next(instant(tt.after), time.Time{}, tt.zone)
		if !got.Equal(instant(tt.want)) {
			t.Errorf("%s after %s: got %s want %s", tt.expr, tt.after, got, tt.want)
		}
	}
	spec, _ := parseSchedule("* 1 * * *")
	if got := spec.latest(instant("2026-11-01T01:03:00-05:00"), time.Time{}, ny); !got.Equal(instant("2026-11-01T01:59:00-04:00")) {
		t.Errorf("Repeated hour recovered at %v", got)
	}
	spec, _ = parseSchedule("0 0 31 2 *")
	if got := spec.next(time.Now(), time.Time{}, time.UTC); !got.IsZero() {
		t.Fatal(got)
	}
	for _, expr := range []string{"", "@weekly", "@every 0m", "@every 90s", "0 0 * JAN *", "60 0 * * *", "/0 0 * * *", "5-1 0 * * *", "* * * * 8", "* * * * 0-7/0"} {
		if _, err := parseSchedule(expr); err == nil {
			t.Errorf("Accepted %q", expr)
		}
	}
}

type fakeEngine struct {
	started []string
	states  map[string]string
	fail    error
}

func (e *fakeEngine) StartRoutine(id, routine, run, name, project, choice, prompt, trigger string, due time.Time, mode config.Mode) error {
	if e.fail != nil {
		return e.fail
	}
	e.started = append(e.started, id)
	e.states[id] = "running"
	return nil
}
func (e *fakeEngine) RoutineOutcome(string) (time.Time, string) { return time.Time{}, "" }

func (e *fakeEngine) RoutineStatus(id string) (string, string, bool) {
	s, ok := e.states[id]
	return s, "", ok
}

type rig struct {
	*Manager
	clock time.Time
	eng   *fakeEngine
	zone  *time.Location
}

func newRig(t *testing.T) *rig {
	t.Helper()
	e := &fakeEngine{states: map[string]string{}}
	r := &rig{clock: instant("2026-01-01T10:12:03Z"), eng: e, zone: time.UTC}
	r.Manager = Open(context.Background(), t.TempDir(), e, func(Definition) error { return nil })
	r.now = func() time.Time { return r.clock }
	r.location = func() (*time.Location, string) { return r.zone, r.zone.String() }
	r.state.Zone = "UTC"
	return r
}
func ptr[T any](v T) *T { return &v }
func (r *rig) add(t *testing.T, name, spec, project string) Definition {
	t.Helper()
	d, err := r.Edit("", Edit{Name: &name, Schedule: &spec, Project: &project, Prompt: ptr("Check files")})
	if err != nil {
		t.Fatal(err)
	}
	return d
}
func (r *rig) step(t *testing.T) {
	t.Helper()
	if _, err := r.tick(); err != nil {
		t.Fatal(err)
	}
}

func TestRecoveryWindowAndAnchor(t *testing.T) {
	for _, tt := range []struct {
		delay                           time.Duration
		policy, wantTrigger, wantStatus string
	}{
		{168 * time.Hour, "run_once", "recovered", "running"},
		{168*time.Hour + time.Nanosecond, "run_once", "scheduled", "skipped"},
		{time.Hour, "skip", "scheduled", "skipped"},
		{0, "skip", "scheduled", "running"},
	} {
		r := newRig(t)
		d := r.add(t, "Monthly", "0 9 2 * *", "/project")
		if d.Missed != "run_once" {
			t.Fatal(d)
		}
		if _, err := r.Edit(d.ID, Edit{Missed: &tt.policy}); err != nil {
			t.Fatal(err)
		}
		r.clock = d.Next.Add(tt.delay)
		r.step(t)
		s := r.Snapshot()
		if len(s.Runs) != 1 || s.Runs[0].Status != tt.wantStatus || s.Runs[0].Trigger != tt.wantTrigger {
			t.Fatalf("%v: %+v", tt, s)
		}
		r.clock = r.clock.Add(-time.Hour)
		r.step(t)
		if len(r.Snapshot().Runs) != 1 {
			t.Fatal("Ran again after clock rollback")
		}
	}
	r := newRig(t)
	d := r.add(t, "Two hourly", "@every 2h", "/project")
	r.clock = d.Anchor.Add(10*time.Hour + 19*time.Minute)
	r.step(t)
	s := r.Snapshot()
	if s.Runs[0].Trigger != "recovered" || !s.Runs[0].ScheduledAt.Equal(d.Anchor.Add(10*time.Hour)) || !s.Routines[0].Next.Equal(d.Anchor.Add(12*time.Hour)) {
		t.Fatal(s)
	}
}

func TestCalendarReservationsAndReadState(t *testing.T) {
	r := newRig(t)
	a := r.add(t, "Outer", "@hourly", "/project")
	b := r.add(t, "Inner", "@hourly", "/project/child")
	r.clock = *a.Next
	r.step(t)
	s := r.Snapshot()
	if len(r.eng.started) != 1 || len(s.Runs) != 2 || s.Runs[0].Status != "skipped" {
		t.Fatal(s)
	}
	first, second := a, b
	if b.ID < a.ID {
		first, second = b, a
	}
	if s.Runs[1].RoutineID != first.ID || s.Runs[0].RoutineID != second.ID {
		t.Fatal(s.Runs)
	}
	run := s.Runs[1]
	r.eng.states[run.SessionID] = "waiting_answer"
	r.step(t)
	rev := r.Snapshot().Runs[1].Revision
	if err := r.Read(run.ID, rev); err != nil {
		t.Fatal(err)
	}
	r.eng.states[run.SessionID] = "completed"
	r.step(t)
	if err := r.Read(run.ID, rev); err != nil {
		t.Fatal(err)
	}
	s = r.Snapshot()
	if s.Unread != 2 || s.Runs[1].Revision <= s.Runs[1].Seen {
		t.Fatal(s)
	}
	if err := r.Delete(run.RoutineID); err != nil {
		t.Fatal(err)
	}
	s = r.Snapshot()
	if len(s.Runs) != 1 || s.Runs[0].RoutineID != second.ID || s.Runs[0].BlockingRun != "" || s.Unread != 1 {
		t.Fatal(s)
	}
	if r.eng.states[run.SessionID] != "completed" {
		t.Fatal("Lost the conversation")
	}
	if err := r.Delete(second.ID); err != nil {
		t.Fatal(err)
	}
	if s := r.Snapshot(); len(s.Runs) != 0 || s.Unread != 0 {
		t.Fatal(s)
	}
}

func TestDeleteWaitsForTheFinalRevisionToBeRead(t *testing.T) {
	for _, status := range []string{"running", "waiting_permission", "waiting_answer"} {
		t.Run(status, func(t *testing.T) {
			r := newRig(t)
			d := r.add(t, "Check", "@daily", "/project")
			run, err := r.Manual(d.ID, "manual")
			if err != nil {
				t.Fatal(err)
			}
			r.eng.states[run.SessionID] = status
			if err := r.Delete(d.ID); err != nil {
				t.Fatal(err)
			}
			s := r.Snapshot()
			if len(s.Routines) != 0 || len(s.Runs) != 1 || s.Runs[0].Status != status {
				t.Fatal(s)
			}
			rev := s.Runs[0].Revision
			if err := r.Read(run.ID, rev); err != nil {
				t.Fatal(err)
			}
			r.eng.states[run.SessionID] = "completed"
			r.step(t)
			fresh := Open(context.Background(), filepath.Dir(r.path), r.eng, r.check)
			if err := fresh.Read(run.ID, rev); err != nil {
				t.Fatal(err)
			}
			s = fresh.Snapshot()
			if len(s.Runs) != 1 || s.Unread != 1 || s.Runs[0].Status != "completed" || !s.Runs[0].DismissOnRead {
				t.Fatal(s)
			}
			if err := fresh.Read(run.ID, s.Runs[0].Revision); err != nil {
				t.Fatal(err)
			}
			reopened := Open(context.Background(), filepath.Dir(r.path), r.eng, r.check).Snapshot()
			if reopened.Error != "" || len(reopened.Runs) != 0 || reopened.Unread != 0 || r.eng.states[run.SessionID] != "completed" {
				t.Fatal(reopened)
			}
		})
	}
}

func TestDeleteObservesCompletionBeforeTheNextTick(t *testing.T) {
	for _, status := range []string{"completed", "failed", "interrupted", "stopped"} {
		t.Run(status, func(t *testing.T) {
			r := newRig(t)
			d := r.add(t, "Check", "@daily", "/project")
			run, err := r.Manual(d.ID, "manual")
			if err != nil {
				t.Fatal(err)
			}
			r.eng.states[run.SessionID] = status
			if err := r.Delete(d.ID); err != nil {
				t.Fatal(err)
			}
			if s := r.Snapshot(); len(s.Runs) != 0 || s.Unread != 0 {
				t.Fatal(s)
			}
		})
	}
}

func TestReopenCleansDeletedHistoryAndRecoversActiveRun(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Check", "@daily", "/project")
	first, err := r.Manual(d.ID, "first")
	if err != nil {
		t.Fatal(err)
	}
	r.eng.states[first.SessionID] = "completed"
	r.step(t)
	last, err := r.Manual(d.ID, "last")
	if err != nil {
		t.Fatal(err)
	}
	saved := r.state.clone()
	saved.Routines = []Definition{}
	if err := r.put(saved); err != nil {
		t.Fatal(err)
	}
	fresh := Open(context.Background(), filepath.Dir(r.path), r.eng, r.check)
	s := fresh.Snapshot()
	if s.Error != "" || len(s.Runs) != 1 || s.Unread != 1 || s.Runs[0].ID != last.ID || s.Runs[0].Status != "interrupted" {
		t.Fatal(s)
	}
	raw, err := os.ReadFile(r.path)
	if err != nil {
		t.Fatal(err)
	}
	var disk state
	if err := json.Unmarshal(raw, &disk); err != nil || len(disk.Runs) != 1 || disk.Runs[0].ID != last.ID || !disk.Runs[0].DismissOnRead {
		t.Fatalf("Saved inbox: %s (%v)", raw, err)
	}
}

func TestConcurrentClicksAndReopen(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Manual", "@daily", "/project")
	_, err := r.Edit(d.ID, Edit{Enabled: ptr(false)})
	if err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	for range 8 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if _, err := r.Manual(d.ID, "one"); err != nil {
				t.Error(err)
			}
		}()
	}
	wg.Wait()
	s := r.Snapshot()
	if len(r.eng.started) != 1 || len(s.Runs) != 1 || s.Routines[0].Next != nil {
		t.Fatal(s)
	}
	if _, err = r.Manual(d.ID, "another"); !errors.Is(err, ErrBusy) {
		t.Fatal(err)
	}
	fresh := Open(context.Background(), filepath.Dir(r.path), r.eng, r.check)
	snap := fresh.Snapshot()
	if snap.Runs[0].Status != "interrupted" || snap.Unread != 1 {
		t.Fatal(snap)
	}
	same, err := fresh.Manual(d.ID, "one")
	if err != nil || same.ID != s.Runs[0].ID || len(r.eng.started) != 1 {
		t.Fatal(same, err)
	}
}

func TestUnavailableStorageAndBadCalendar(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Daily", "@daily", "/project")
	original := r.path
	r.path = filepath.Join(original, "impossible")
	if _, err := r.Manual(d.ID, "fail"); err == nil || len(r.eng.started) != 0 {
		t.Fatal("Started without a durable reservation")
	}
	if err := os.WriteFile(original, []byte("{"), 0600); err != nil {
		t.Fatal(err)
	}
	bad := Open(context.Background(), filepath.Dir(original), r.eng, r.check)
	if bad.Snapshot().Error == "" {
		t.Fatal("Missing parse error")
	}
	if _, err := bad.Edit("", Edit{}); !errors.Is(err, ErrClosed) {
		t.Fatal(err)
	}
	raw, _ := os.ReadFile(original)
	if string(raw) != "{" {
		t.Fatal("Overwrote unreadable calendar")
	}
}

func TestZoneChangeAndReenable(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Daily", "@daily", "/project")
	r.clock = r.clock.Add(3 * 24 * time.Hour)
	r.zone = time.FixedZone("Other", -5*3600)
	r.step(t)
	s := r.Snapshot()
	if len(s.Runs) != 0 || s.Zone != "Other" || s.Routines[0].Next.UTC().Hour() != 5 {
		t.Fatal(s)
	}
	if _, err := r.Edit(d.ID, Edit{Enabled: ptr(false)}); err != nil {
		t.Fatal(err)
	}
	r.clock = r.clock.Add(12 * 24 * time.Hour)
	if _, err := r.Edit(d.ID, Edit{Enabled: ptr(true)}); err != nil {
		t.Fatal(err)
	}
	r.step(t)
	if len(r.Snapshot().Runs) != 0 {
		t.Fatal("Recovered an intentional pause")
	}
}

func TestDeletePreservesTerminalBeforeNextTick(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Check", "@daily", "/project")
	run, err := r.Manual(d.ID, "manual")
	if err != nil {
		t.Fatal(err)
	}
	if err := r.BeforeSessionDelete(run.SessionID); !errors.Is(err, ErrBusy) {
		t.Fatalf("Active session deletion: %v", err)
	}
	r.eng.states[run.SessionID] = "completed"
	if err := r.BeforeSessionDelete(run.SessionID); err != nil {
		t.Fatal(err)
	}
	delete(r.eng.states, run.SessionID)
	r.step(t)
	if got := r.Snapshot().Runs[0]; got.Status != "completed" || got.FinishedAt == nil {
		t.Fatal(got)
	}
}

func TestProposedIntervalKeepsReviewedTime(t *testing.T) {
	r := newRig(t)
	p, err := r.Propose(Edit{Name: ptr("Check"), Project: ptr("/project"), Prompt: ptr("Inspect"), Schedule: ptr("@every 1h")})
	if err != nil {
		t.Fatal(err)
	}
	r.clock = r.clock.Add(5 * time.Minute)
	d, err := r.Confirm(p, false)
	if err != nil || !d.Next.Equal(*p.Next) || d.ID != p.ID {
		t.Fatal(d, err)
	}
	if _, err = r.Confirm(p, false); err == nil {
		t.Fatal("confirmed twice")
	}
	pending, err := r.Propose(Edit{Name: ptr("Second"), Project: ptr("/project"), Prompt: ptr("Inspect"), Schedule: ptr("@every 2h")})
	if err != nil {
		t.Fatal(err)
	}
	r.clock = *pending.Next
	if _, err = r.Confirm(pending, false); !errors.Is(err, ErrProposalChanged) || len(r.Snapshot().Routines) != 1 {
		t.Fatal("saved an expired proposal", err)
	}
}

func TestOnceConfirmation(t *testing.T) {
	r := newRig(t)
	r.zone, _ = time.LoadLocation("America/Bogota")
	r.clock = instant("2026-11-28T19:36:59-05:00")
	edit := Edit{Name: ptr("Check"), Project: ptr("/project"), Prompt: ptr("Inspect"), Schedule: ptr("@once 2026-11-28T19:37"), Missed: ptr("skip")}
	p, err := r.Propose(edit)
	if err != nil || p.Expired || p.Label != "Once on 2026-11-28 at 19:37" || p.Next.Format("2006-01-02 15:04 -07:00") != "2026-11-28 19:37 -05:00" {
		t.Fatal(p, err)
	}
	if _, err = r.Confirm(p, true); err == nil {
		t.Fatal("Ran early")
	}
	r.clock = r.clock.Add(11 * time.Second)
	if _, err = r.Confirm(p, false); !errors.Is(err, ErrOnceElapsed) {
		t.Fatal(err)
	}
	if _, err = r.Edit("", edit); !errors.Is(err, ErrOnceElapsed) {
		t.Fatal(err)
	}
	p, err = r.Propose(edit)
	if err != nil || !p.Expired || len(r.Snapshot().Routines) != 0 {
		t.Fatal(p, err)
	}
	r.clock = r.clock.Add(8 * 24 * time.Hour)
	d, err := r.Confirm(p, true)
	if err != nil || !d.Next.Equal(r.clock) || d.Next.Format("-07:00") != "-05:00" {
		t.Fatal(d, err)
	}
	if _, err = r.Confirm(p, true); err == nil {
		t.Fatal("Duplicate confirmation")
	}
	r.step(t)
	s := r.Snapshot()
	if len(s.Runs) != 1 || s.Runs[0].Status != "running" || !s.Runs[0].ScheduledAt.Equal(r.clock) || s.Routines[0].Enabled || s.Routines[0].Next != nil {
		t.Fatal(s)
	}
	if !strings.HasPrefix(d.ID, "rtn_") || !strings.HasPrefix(s.Runs[0].ID, "run_") || !strings.HasPrefix(r.eng.started[0], "sess_") {
		t.Fatal(d, s.Runs)
	}
	if _, err = r.Edit(d.ID, Edit{Name: ptr("Renamed")}); err != nil {
		t.Fatal(err)
	}
	if _, err = r.Edit(d.ID, Edit{Enabled: ptr(true)}); !errors.Is(err, ErrOnceElapsed) {
		t.Fatal(err)
	}
}

func TestOnceAdmission(t *testing.T) {
	for _, tt := range []struct {
		name, policy, status, trigger string
		delay                         time.Duration
		overlap                       bool
	}{
		{"Due", "skip", "running", "scheduled", 0, false},
		{"Recover", "run_once", "running", "recovered", 168 * time.Hour, false},
		{"Too old", "run_once", "skipped", "scheduled", 169 * time.Hour, false},
		{"Skip", "skip", "skipped", "scheduled", time.Hour, false},
		{"Overlap", "run_once", "skipped", "scheduled", 0, true},
	} {
		t.Run(tt.name, func(t *testing.T) {
			r := newRig(t)
			if tt.overlap {
				other := r.add(t, "Other", "@every 72h", "/project")
				if _, err := r.Manual(other.ID, "manual"); err != nil {
					t.Fatal(err)
				}
			}
			d := r.add(t, "Once", "@once 2026-01-01T11:00", "/project")
			if _, err := r.Edit(d.ID, Edit{Missed: &tt.policy}); err != nil {
				t.Fatal(err)
			}
			r.clock = d.Next.Add(tt.delay)
			r.zone = time.FixedZone("Other", -18000)
			r.step(t)
			if err := validateState(r.state); err != nil {
				t.Fatal(err)
			}
			s := r.Snapshot()
			run := s.Runs[0]
			if run.RoutineID != d.ID || run.Status != tt.status || run.Trigger != tt.trigger || !strings.HasPrefix(run.ID, "run_") || !run.ScheduledAt.Equal(*d.Next) || (run.BlockingRun != "") != tt.overlap {
				t.Fatal(run)
			}
			idx := routineIndex(r.state, d.ID)
			if !s.Routines[idx].Consumed || s.Routines[idx].Next != nil || s.Routines[idx].Enabled {
				t.Fatal(s)
			}
			reopened := Open(context.Background(), filepath.Dir(r.path), r.eng, func(Definition) error { return nil })
			reopened.now = r.now
			reopened.location = r.location
			if _, err := reopened.tick(); err != nil || len(reopened.Snapshot().Runs) != len(s.Runs) {
				t.Fatal(err, reopened.Snapshot())
			}
		})
	}
}

func TestOnceCivilTime(t *testing.T) {
	r := newRig(t)
	r.zone, _ = time.LoadLocation("America/New_York")
	r.clock = instant("2026-03-08T04:30:00Z")
	if got := r.Snapshot().Today; got != "2026-03-07" {
		t.Fatal(got)
	}
	for _, expr := range []string{"@once 2026-03-08T02:30", "@once 2026-02-30T09:00", "@once 2026-11-01T01:30Z", "@once 0001-01-01T00:00"} {
		if _, _, err := r.Preview("", expr); err == nil {
			t.Errorf("Accepted %s", expr)
		}
	}
	at, _, err := r.Preview("", "@once 2026-11-01T01:30")
	if err != nil || !at.Equal(instant("2026-11-01T01:30:00-04:00")) {
		t.Fatal(at, err)
	}
}

func TestCalendarKeepsLegacyIDs(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Legacy", "@daily", "/project")
	run, err := r.Manual(d.ID, "manual")
	if err != nil {
		t.Fatal(err)
	}
	s := r.state.clone()
	s.Routines[0].ID = "sess_aaaaaaaaaaaaaaaa"
	s.Runs[0].RoutineID = s.Routines[0].ID
	s.Runs[0].ID = "sess_bbbbbbbbbbbbbbbb"
	if err := r.put(s); err != nil {
		t.Fatal(err)
	}
	reopened := Open(context.Background(), filepath.Dir(r.path), r.eng, func(Definition) error { return nil })
	got := reopened.Snapshot()
	if got.Error != "" || got.Routines[0].ID != s.Routines[0].ID || got.Runs[0].ID != s.Runs[0].ID || got.Runs[0].RoutineID != s.Routines[0].ID || got.Runs[0].ID == run.ID {
		t.Fatal(got)
	}
}

func TestOnceResultSurvivesEditingAndRestart(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Once", "@once 2026-01-01T11:00", "/project")
	r.clock = *d.Next
	r.step(t)
	changed, err := r.Edit(d.ID, Edit{Name: ptr("Renamed")})
	if err != nil || !changed.Consumed || changed.Enabled {
		t.Fatal(changed, err)
	}
	// Earlier records have only the admission and the schedule anchor.
	legacy := r.state.clone()
	legacy.Routines[0].Consumed = false
	legacy.Routines[0].Schedule = "@once\t2026-01-01T11:00"
	if err := r.put(legacy); err != nil {
		t.Fatal(err)
	}
	reopened := Open(context.Background(), filepath.Dir(r.path), r.eng, func(Definition) error { return nil })
	reopened.now = r.now
	reopened.location = r.location
	if !reopened.Snapshot().Routines[0].Consumed {
		t.Fatal(reopened.Snapshot())
	}
	if _, err = reopened.tick(); err != nil || len(reopened.Snapshot().Runs) != 1 {
		t.Fatal(err, reopened.Snapshot())
	}
	updated, err := reopened.Edit(d.ID, Edit{Schedule: ptr("@once 2026-01-02T09:30")})
	if err != nil || updated.Consumed || !updated.Enabled || updated.Next == nil {
		t.Fatal(updated, err)
	}
}

func TestManualRunDoesNotConsumeOnce(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Once", "@once 2026-01-01T11:00", "/project")
	if _, err := r.Edit(d.ID, Edit{Enabled: ptr(false)}); err != nil {
		t.Fatal(err)
	}
	if _, err := r.Manual(d.ID, "manual"); err != nil {
		t.Fatal(err)
	}
	reopened := Open(context.Background(), filepath.Dir(r.path), r.eng, func(Definition) error { return nil })
	if got := reopened.Snapshot().Routines[0]; got.Enabled || got.Consumed {
		t.Fatal(got)
	}
}

func TestRoutineUsesTheUsersClockAfterRestartAndDST(t *testing.T) {
	r := newRig(t)
	r.clock = instant("2027-03-13T12:00:00Z")
	d, err := r.Edit("", Edit{Name: ptr("Morning"), Project: ptr("/project"), Prompt: ptr("Check"), Schedule: ptr("0 9 * * *"), TimeZone: ptr("America/New_York")})
	if err != nil || !d.Next.Equal(instant("2027-03-13T14:00:00Z")) {
		t.Fatal(d, err)
	}
	r.Manager = Open(context.Background(), filepath.Dir(r.path), r.eng, r.check)
	r.now = func() time.Time { return r.clock }
	r.location = func() (*time.Location, string) { return time.UTC, "UTC" }
	r.clock = *d.Next
	r.step(t)
	first := r.Snapshot()
	if len(first.Runs) != 1 || !first.Runs[0].ScheduledAt.Equal(r.clock) || first.Routines[0].TimeZone != "America/New_York" ||
		!first.Routines[0].Next.Equal(instant("2027-03-14T13:00:00Z")) {
		t.Fatal(first)
	}
	r.zone, _ = time.LoadLocation("Asia/Tokyo")
	r.location = func() (*time.Location, string) { return r.zone, r.zone.String() }
	r.step(t)
	if got := r.Snapshot().Routines[0].Next; !got.Equal(*first.Routines[0].Next) {
		t.Fatal(got)
	}
	r.eng.states[r.eng.started[0]] = "completed"
	r.clock = *first.Routines[0].Next
	r.step(t)
	if got := r.Snapshot().Runs; len(got) != 2 || !got[0].ScheduledAt.Equal(r.clock) {
		t.Fatal(got)
	}
	if _, err := r.Edit(d.ID, Edit{TimeZone: ptr("Unknown/Zone")}); err == nil {
		t.Fatal("Accepted unknown zone")
	}
}

func TestHistoryKeepsNewestReadRunsAndRecentKeys(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Check", "@daily", "/project")
	var ids []string
	for i := 0; i < keptRuns+5; i++ {
		run, err := r.Manual(d.ID, fmt.Sprintf("key-%d", i))
		if err != nil {
			t.Fatal(err)
		}
		r.eng.states[run.SessionID] = "completed"
		r.step(t)
		var rev int64
		for _, got := range r.Snapshot().Runs {
			if got.ID == run.ID {
				rev = got.Revision
			}
		}
		if err := r.Read(run.ID, rev); err != nil {
			t.Fatal(err)
		}
		ids = append(ids, run.ID)
	}
	again, err := r.Manual(d.ID, "key-0")
	if err != nil || again.ID != ids[0] {
		t.Fatalf("a retried key started %v, %v; want the run it began", again.ID, err)
	}
	r.clock = r.clock.Add(keyWindow + time.Hour)
	unread, err := r.Manual(d.ID, "key-unread")
	if err != nil {
		t.Fatal(err)
	}
	r.eng.states[unread.SessionID] = "completed"
	r.step(t)

	var runs []Run
	for _, got := range r.Snapshot().Runs {
		if got.Trigger == "manual" {
			runs = append(runs, got)
		}
	}
	if len(runs) != keptRuns+1 {
		t.Fatalf("kept %d runs, want %d", len(runs), keptRuns+1)
	}
	have := map[string]bool{}
	for _, got := range runs {
		have[got.ID] = true
	}
	if have[ids[0]] || !have[ids[len(ids)-1]] || !have[unread.ID] {
		t.Fatal("history did not keep the newest read runs and the unread one")
	}
}

func TestRecentKeysCountTowardTheHistory(t *testing.T) {
	r := newRig(t)
	d := r.add(t, "Check", "@once 2099-01-01T09:00", "/project")
	finish := func(key string) {
		run, err := r.Manual(d.ID, key)
		if err != nil {
			t.Fatal(err)
		}
		r.eng.states[run.SessionID] = "completed"
		r.step(t)
		for _, got := range r.Snapshot().Runs {
			if got.ID == run.ID {
				if err := r.Read(run.ID, got.Revision); err != nil {
					t.Fatal(err)
				}
			}
		}
	}
	for i := 0; i < keptRuns; i++ {
		finish(fmt.Sprintf("old-%d", i))
	}
	r.clock = r.clock.Add(keyWindow + time.Hour)
	for i := 0; i < keptRuns+5; i++ {
		finish(fmt.Sprintf("new-%d", i))
	}
	manual := 0
	for _, got := range r.Snapshot().Runs {
		if got.Trigger == "manual" {
			manual++
		}
	}
	if manual != keptRuns+5 {
		t.Fatalf("kept %d manual runs, want the %d with recent keys", manual, keptRuns+5)
	}
}
