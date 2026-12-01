// Package routines keeps the prompts that run on a schedule, in
// routines.json under the state directory. Times are the server's local time.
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
}

// Open reads the file. A missing one is no routines.
func Open(path string) (*Store, error) {
	s := &Store{path: path, now: time.Now}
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

// after is the first occurrence later than t, or zero when none is left.
func (r Routine) after(t time.Time) time.Time {
	clock, err := time.Parse("15:04", r.Time)
	if err != nil {
		return time.Time{}
	}
	at := func(y int, m time.Month, d int) time.Time {
		return time.Date(y, m, d, clock.Hour(), clock.Minute(), 0, 0, t.Location())
	}
	if r.Repeat == RepeatOnce {
		day, err := time.Parse("2006-01-02", r.Date)
		if next := at(day.Date()); err == nil && next.After(t) {
			return next
		}
		return time.Time{}
	}
	for i := 0; i <= 7; i++ {
		y, m, d := t.Date()
		next := at(y, m, d+i)
		wd := next.Weekday()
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
		r.Runs = next[i].Runs
		next[i] = r
	}
	return r, s.write(next)
}

// Delete removes a routine. Its conversations stay.
func (s *Store) Delete(id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	i := s.index(id)
	if i < 0 {
		return ErrNotFound
	}
	return s.write(slices.Delete(slices.Clone(s.list), i, i+1))
}

// RunNow starts a routine outside its schedule.
func (s *Store) RunNow(id string, runner Runner) (Run, error) {
	s.mu.Lock()
	i := s.index(id)
	if i < 0 {
		s.mu.Unlock()
		return Run{}, ErrNotFound
	}
	r := s.list[i]
	s.mu.Unlock()
	return s.start(r, runner), nil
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
	s.mu.Lock()
	now := s.now()
	next := slices.Clone(s.list)
	var due []Routine
	changed := false
	for i, r := range next {
		if !r.Enabled || r.Next.IsZero() || r.Next.After(now) {
			continue
		}
		changed = true
		if r.CatchUp || now.Sub(r.Next) <= late {
			due = append(due, r)
		}
		next[i].Next = r.after(now)
		next[i].Enabled = !next[i].Next.IsZero()
	}
	var err error
	if changed {
		err = s.write(next)
	}
	s.mu.Unlock()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return
	}
	for _, r := range due {
		if len(r.Runs) > 0 && r.Runs[0].Session != "" && runner.Running(r.Runs[0].Session) {
			s.record(r.ID, Run{At: now, Error: "Skipped: the last run is still going"})
			continue
		}
		s.start(r, runner)
	}
}

func (s *Store) start(r Routine, runner Runner) Run {
	run := Run{At: s.now()}
	session, err := runner.RunPrompt(r.Project, r.Name, r.Prompt, r.Mode)
	run.Session = session
	if err != nil {
		run.Error = err.Error()
	}
	s.record(r.ID, run)
	return run
}

func (s *Store) record(id string, run Run) {
	s.mu.Lock()
	defer s.mu.Unlock()
	i := s.index(id)
	if i < 0 {
		return
	}
	next := slices.Clone(s.list)
	runs := append([]Run{run}, next[i].Runs...)
	next[i].Runs = runs[:min(len(runs), maxRuns)]
	if err := s.write(next); err != nil {
		fmt.Fprintln(os.Stderr, err)
	}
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
