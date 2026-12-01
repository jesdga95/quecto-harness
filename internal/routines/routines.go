// Package routines keeps the prompts that run on a schedule, in
// routines.json under the state directory. Times are read in the routine's
// time zone, or in the server's local time for one that names none.
package routines

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"slices"
	"strings"
	"sync"
	"time"
	// Zones load from the binary where the system has no zone database.
	_ "time/tzdata"

	"github.com/jesdga95/quecto-harness/internal/config"
)

const (
	RepeatDaily    = "daily"
	RepeatWeekdays = "weekdays"
	RepeatWeekly   = "weekly"
	RepeatOnce     = "once"

	maxRuns = 20
	every   = 30 * time.Second
	// A run reached later than this was missed.
	late = 2 * time.Minute
)

var ErrNotFound = errors.New("No routine has that id: it may have been deleted")

// Routine is one scheduled prompt.
type Routine struct {
	ID      string `json:"id"`
	Name    string `json:"name"`
	Project string `json:"project"`
	Prompt  string `json:"prompt"`
	Repeat  string `json:"repeat"`
	// Time is HH:MM. Day is read for weekly, 0 being Sunday, and Date, as
	// YYYY-MM-DD, for once.
	Time string       `json:"time"`
	Day  time.Weekday `json:"day"`
	Date string       `json:"date,omitempty"`
	// Zone is the IANA name of the time zone Time is read in.
	Zone string `json:"zone,omitempty"`
	// Mode is the permission mode a run works in.
	Mode    config.Mode `json:"mode"`
	Enabled bool        `json:"enabled"`
	CatchUp bool        `json:"catch_up"`
	Next    time.Time   `json:"next"`
	// Runs is newest first.
	Runs []Run `json:"runs,omitempty"`
}

// Run is one attempt: the conversation it started, or why there is none.
type Run struct {
	At      time.Time `json:"at"`
	Session string    `json:"session,omitempty"`
	Error   string    `json:"error,omitempty"`
}

// Runner starts a conversation for a routine, and says whether one is busy.
type Runner interface {
	RunPrompt(project, title, prompt string, mode config.Mode) (string, error)
	Running(session string) bool
}

// Store holds the routines. Every change is written before it is answered.
type Store struct {
	path string
	now  func() time.Time

	mu   sync.Mutex
	list []Routine
	// pending holds the routines moveOn found due and startDue has not yet
	// started, and whether each is due only because it catches up. A pause,
	// a new schedule, turning catch up off or a deletion takes one out.
	pending map[string]bool
	// last is the conversation each routine last started, kept apart from
	// the history so a skip cannot push it out and a failed write cannot lose it.
	last map[string]string
}

// Open reads the file. A missing one is no routines.
func Open(path string) (*Store, error) {
	s := &Store{path: path, now: time.Now, pending: map[string]bool{}, last: map[string]string{}}
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return s, nil
	}
	if err != nil {
		return nil, fmt.Errorf("Read %s: %w", path, err)
	}
	if err := json.Unmarshal(raw, &s.list); err != nil {
		return nil, fmt.Errorf("Read %s: %w: fix the JSON or delete the file", path, err)
	}
	for _, r := range s.list {
		if i := slices.IndexFunc(r.Runs, func(run Run) bool { return run.Session != "" }); i >= 0 {
			s.last[r.ID] = r.Runs[i].Session
		}
	}
	return s, nil
}

// Check fills the defaults and reports what a person has to fix.
func (r *Routine) Check() error {
	r.Name, r.Prompt = strings.TrimSpace(r.Name), strings.TrimSpace(r.Prompt)
	if r.Name == "" || r.Prompt == "" {
		return errors.New("A routine needs a name and a prompt")
	}
	if r.Mode == "" {
		r.Mode = config.ModeAsk
	}
	if r.Mode != config.ModeAsk && r.Mode != config.ModeAllowlist && r.Mode != config.ModeFull {
		return errors.New("Permissions must be ask, allowlist or full")
	}
	if _, err := time.Parse("15:04", r.Time); err != nil {
		return errors.New("Give the time as HH:MM, such as 09:00")
	}
	// A paused routine reads no clock, so one whose zone no longer loads
	// can still be paused.
	if _, err := r.location(); err != nil && r.Enabled {
		return err
	}
	switch r.Repeat {
	case RepeatDaily, RepeatWeekdays:
	case RepeatWeekly:
		if r.Day < time.Sunday || r.Day > time.Saturday {
			return errors.New("Choose a day of the week")
		}
	case RepeatOnce:
		if _, err := time.Parse("2006-01-02", r.Date); err != nil {
			return errors.New("Give the date as YYYY-MM-DD")
		}
	default:
		return errors.New("Repeat must be daily, weekdays, weekly or once")
	}
	return nil
}

// location is the time zone the routine's time is read in.
func (r Routine) location() (*time.Location, error) {
	if r.Zone == "" {
		return time.Local, nil
	}
	loc, err := time.LoadLocation(r.Zone)
	if err != nil {
		return nil, fmt.Errorf("No time zone is named %s", r.Zone)
	}
	return loc, nil
}

// after is the first occurrence later than t, or zero when none is left. The
// day is chosen by its date, so a time the clocks push past midnight still
// belongs to the day it was set for.
func (r Routine) after(t time.Time) time.Time {
	clock, err := time.Parse("15:04", r.Time)
	if err != nil {
		return time.Time{}
	}
	loc, err := r.location()
	if err != nil {
		return time.Time{}
	}
	t = t.In(loc)
	at := func(y int, m time.Month, d int) time.Time {
		return wallClock(y, m, d, clock.Hour(), clock.Minute(), loc)
	}
	if r.Repeat == RepeatOnce {
		day, err := time.Parse("2006-01-02", r.Date)
		if next := at(day.Date()); err == nil && next.After(t) {
			return next
		}
		return time.Time{}
	}
	// The day before is read too, for a time pushed past midnight into today.
	for i := -1; i <= 7; i++ {
		y, m, d := t.Date()
		wd := time.Date(y, m, d+i, 0, 0, 0, 0, time.UTC).Weekday()
		next := at(y, m, d+i)
		switch {
		case !next.After(t):
		case r.Repeat == RepeatWeekdays && (wd == time.Saturday || wd == time.Sunday):
		case r.Repeat == RepeatWeekly && wd != r.Day:
		default:
			return next
		}
	}
	return time.Time{}
}

// wallClock is the instant the clocks in loc read y-m-d hh:mm. A time the
// clocks skip is read with the offset before the change, so it lands as far
// past the change as it was meant to. A time they read twice is the first, and
// has passed once the first has.
func wallClock(y int, m time.Month, d, hh, mm int, loc *time.Location) time.Time {
	wall := time.Date(y, m, d, hh, mm, 0, 0, time.UTC)
	var first time.Time
	for _, near := range []time.Time{wall.Add(-24 * time.Hour), wall.Add(24 * time.Hour)} {
		_, offset := near.In(loc).Zone()
		t := wall.Add(-time.Duration(offset) * time.Second).In(loc)
		read := time.Date(t.Year(), t.Month(), t.Day(), t.Hour(), t.Minute(), 0, 0, time.UTC)
		if read.Equal(wall) && (first.IsZero() || t.Before(first)) {
			first = t
		}
	}
	if first.IsZero() {
		_, offset := wall.Add(-24 * time.Hour).In(loc).Zone()
		first = wall.Add(-time.Duration(offset) * time.Second).In(loc)
	}
	return first
}

// List is every routine, in the order they were made.
func (s *Store) List() []Routine {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := slices.Clone(s.list)
	for i := range out {
		out[i].Runs = slices.Clone(out[i].Runs)
	}
	return out
}

// Save adds a routine, or replaces the one with its id, keeping its runs.
func (s *Store) Save(r Routine) (Routine, error) {
	if err := r.Check(); err != nil {
		return r, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	r.Next, r.Runs = time.Time{}, nil
	if r.Enabled {
		if r.Next = r.after(s.now()); r.Next.IsZero() {
			return r, errors.New("Choose a time in the future")
		}
	}
	next := slices.Clone(s.list)
	replan := false
	if r.ID == "" {
		b := make([]byte, 8)
		rand.Read(b)
		r.ID = hex.EncodeToString(b)
		next = append(next, r)
	} else {
		i := s.index(r.ID)
		if i < 0 {
			return r, ErrNotFound
		}
		old := next[i]
		r.Runs = old.Runs
		next[i] = r
		// A pause, a new schedule or time zone, or catch up turned off for a
		// start that is late drops it. Any other edit applies to it.
		replan = !r.Enabled || r.Repeat != old.Repeat || r.Time != old.Time || r.Day != old.Day || r.Date != old.Date ||
			r.Zone != old.Zone || (!r.CatchUp && s.pending[r.ID])
	}
	if err := s.write(next); err != nil {
		return r, err
	}
	if replan {
		delete(s.pending, r.ID)
	}
	return r, nil
}

// Delete removes a routine. Its conversations stay.
func (s *Store) Delete(id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	i := s.index(id)
	if i < 0 {
		return ErrNotFound
	}
	if err := s.write(slices.Delete(slices.Clone(s.list), i, i+1)); err != nil {
		return err
	}
	delete(s.pending, id)
	delete(s.last, id)
	return nil
}

// RunNow starts a routine outside its schedule.
func (s *Store) RunNow(id string, runner Runner) (Run, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	i := s.index(id)
	if i < 0 {
		return Run{}, ErrNotFound
	}
	return s.start(i, runner)
}

// Watch runs what falls due until ctx ends.
func (s *Store) Watch(ctx context.Context, runner Runner) {
	tick := time.NewTicker(every)
	defer tick.Stop()
	for {
		s.runDue(runner)
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
		}
	}
}

// runDue moves each due routine on before starting it, so a harness that
// stops in between does not start it twice.
func (s *Store) runDue(runner Runner) {
	s.startDue(s.moveOn(), runner)
}

// moveOn sets the next run of each due routine and returns the ids of the
// ones to start.
func (s *Store) moveOn() []string {
	s.mu.Lock()
	now := s.now()
	next := slices.Clone(s.list)
	var due []string
	behind := map[string]bool{}
	changed := false
	for i, r := range next {
		if !r.Enabled || r.Next.IsZero() || r.Next.After(now) {
			continue
		}
		// A zone that no longer loads keeps the routine as it is, and says
		// so once rather than ending its schedule.
		if _, err := r.location(); err != nil {
			if len(r.Runs) == 0 || r.Runs[0].Error != err.Error() {
				runs := append([]Run{{At: now, Error: err.Error()}}, r.Runs...)
				next[i].Runs = runs[:min(len(runs), maxRuns)]
				changed = true
			}
			continue
		}
		changed = true
		next[i].Next = r.after(now)
		next[i].Enabled = !next[i].Next.IsZero()
		if r.CatchUp || now.Sub(r.Next) <= late {
			due = append(due, r.ID)
			behind[r.ID] = now.Sub(r.Next) > late
		}
	}
	if changed {
		if err := s.write(next); err != nil {
			s.mu.Unlock()
			fmt.Fprintln(os.Stderr, err)
			return nil
		}
	}
	for id, b := range behind {
		s.pending[id] = b
	}
	s.mu.Unlock()
	return due
}

// startDue starts each routine moveOn returned that is still pending, as it
// stands now.
func (s *Store) startDue(due []string, runner Runner) {
	for _, id := range due {
		s.mu.Lock()
		_, ok := s.pending[id]
		if i := s.index(id); i >= 0 && ok {
			delete(s.pending, id)
			if _, err := s.start(i, runner); err != nil {
				fmt.Fprintln(os.Stderr, err)
			}
		}
		s.mu.Unlock()
	}
}

// start runs the routine at i as it stands, unless the conversation it last
// started is still going. The caller holds the lock through the launch, so an
// edit lands before or after a run starts and a second start sees the first.
func (s *Store) start(i int, runner Runner) (Run, error) {
	r := s.list[i]
	run := Run{At: s.now()}
	if last := s.last[r.ID]; last != "" && runner.Running(last) {
		run.Error = "Skipped: the last run is still going"
	} else {
		session, err := runner.RunPrompt(r.Project, r.Name, r.Prompt, r.Mode)
		run.Session = session
		if session != "" {
			s.last[r.ID] = session
		}
		if err != nil {
			run.Error = err.Error()
		}
	}
	return run, s.record(i, run)
}

// record adds a run to the history of the routine at i. The caller holds the
// lock.
func (s *Store) record(i int, run Run) error {
	next := slices.Clone(s.list)
	runs := append([]Run{run}, next[i].Runs...)
	next[i].Runs = runs[:min(len(runs), maxRuns)]
	return s.write(next)
}

func (s *Store) index(id string) int {
	return slices.IndexFunc(s.list, func(r Routine) bool { return r.ID == id })
}

// write saves list and then holds it. The caller holds the lock.
func (s *Store) write(list []Routine) error {
	data, err := json.MarshalIndent(list, "", "  ")
	if err != nil {
		return err
	}
	if err := config.WriteAtomic(s.path, append(data, '\n'), 0o600); err != nil {
		return err
	}
	s.list = list
	return nil
}
