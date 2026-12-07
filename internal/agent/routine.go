package agent

import (
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/routines"
	"github.com/jesdga95/quecto-harness/internal/store"
	"github.com/jesdga95/quecto-harness/internal/tools"
)

// SetRoutines gives the schedule tool somewhere to save.
func (e *Engine) SetRoutines(r *routines.Store) { e.routines = r }

// RunPrompt starts a conversation for a routine, which works in mode.
func (e *Engine) RunPrompt(project, title, prompt string, mode config.Mode) (string, error) {
	s, err := e.Create(project)
	if err != nil {
		return "", err
	}
	s.mu.Lock()
	s.RoutineMode, s.Title, s.Named = mode, store.Title(title), true
	s.mu.Unlock()
	if _, err := e.deliver(s, prompt, nil); err != nil {
		return s.ID, err
	}
	e.save(s)
	return s.ID, nil
}

// SetRoutineMode changes the mode of a conversation a routine started. Any
// other conversation follows the global one.
func (e *Engine) SetRoutineMode(id string, mode config.Mode) error {
	s, err := e.Get(id)
	if err != nil {
		return err
	}
	if mode != config.ModeAsk && mode != config.ModeAllowlist && mode != config.ModeFull {
		return errors.New("Permissions must be ask, allowlist or full")
	}
	// A session a delete has reserved takes no change that the delete would
	// then throw away.
	if err := e.lockForWork(s); err != nil {
		return err
	}
	if s.RoutineMode == "" {
		s.mu.Unlock()
		return errors.New("This conversation follows the global permissions")
	}
	s.RoutineMode = mode
	s.mu.Unlock()
	e.save(s)
	return nil
}

// Running reports whether a conversation has a turn under way.
func (e *Engine) Running(session string) bool { return e.LiveState(session) != StateIdle }

// scheduled reads a schedule call into the routine it proposes.
func scheduled(a tools.ScheduleArgs) (routines.Routine, error) {
	r := routines.Routine{Name: a.Name, Prompt: a.Prompt, Repeat: a.Repeat, Time: a.Time,
		Date: a.Date, Mode: config.Mode(a.Mode), Enabled: true, CatchUp: a.CatchUp == nil || *a.CatchUp}
	if a.Repeat == routines.RepeatWeekly {
		found := false
		for d := time.Sunday; d <= time.Saturday; d++ {
			if strings.EqualFold(d.String(), a.Day) {
				r.Day, found = d, true
			}
		}
		if !found {
			return r, errors.New("schedule: day must be a day of the week, such as monday")
		}
	}
	if err := r.Check(); err != nil {
		return r, fmt.Errorf("schedule: %w", err)
	}
	return r, nil
}

// proposal is the routine as the permission card shows it.
func proposal(r routines.Routine) string {
	when := map[string]string{routines.RepeatDaily: "Every day", routines.RepeatWeekdays: "Weekdays",
		routines.RepeatWeekly: "Every " + r.Day.String(), routines.RepeatOnce: "Once on " + r.Date}[r.Repeat]
	mode := map[config.Mode]string{config.ModeAsk: "Ask", config.ModeAllowlist: "Allowlist",
		config.ModeFull: "Full auto"}[r.Mode]
	at := r.Time
	if t, err := time.Parse("15:04", r.Time); err == nil {
		at = t.Format("3:04 PM")
	}
	return fmt.Sprintf("%s · %s at %s · %s\n\n%s", r.Name, when, at, mode, r.Prompt)
}

// createRoutine saves an approved proposal in the conversation's project.
func (e *Engine) createRoutine(s *Session, r routines.Routine) (string, error) {
	if e.routines == nil {
		return "", errors.New("schedule: routines are not running in this harness")
	}
	r.Project = s.Project
	saved, err := e.routines.Save(r)
	if err != nil {
		return "", fmt.Errorf("schedule: %w", err)
	}
	return "routine saved, next run " + saved.Next.Format("2006-01-02 15:04"), nil
}
