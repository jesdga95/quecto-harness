package agent

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/perms"
	"github.com/jesdga95/quecto-harness/internal/routines"
	"github.com/jesdga95/quecto-harness/internal/store"
	"github.com/jesdga95/quecto-harness/internal/tools"
)

// StartRoutine commits the first message under the reserved ID before a turn can contact its model.
func (e *Engine) StartRoutine(sessionID, routineID, runID, name, project, agentID, prompt, trigger string, scheduledAt time.Time, mode config.Mode) error {
	if !store.ValidID(sessionID) || routineID == "" || runID == "" {
		return errors.New("The routine reservation has an invalid ID")
	}
	if mode != config.ModeAsk && mode != config.ModeAllowlist {
		return errors.New("Choose Ask or Allowlist for a routine")
	}
	if strings.TrimSpace(prompt) == "" {
		return ErrEmptyText
	}
	canonical, err := config.ResolveProject(project)
	if err != nil {
		return err
	}
	if canonical != project || !e.cfg.HasProject(project) {
		return ErrNoProject
	}
	probe, err := tools.NewRunner(project, e.cfg.Config())
	if err != nil {
		return err
	}
	probe.HideState(e.cfg.Paths())
	if !probe.ProjectVisible() {
		return errors.New("Choose a project outside the harness state folder")
	}
	if agentID != "" {
		return errors.New("Scheduled runs use the active agent")
	}
	a, err := e.active()
	if err != nil {
		return err
	}
	s := newSession(sessionID, project, a.ID, a.Model, e.cfg.Config().Toolset)
	s.routine = &store.Routine{ID: routineID, RunID: runID, Name: name, Trigger: trigger, ScheduledAt: scheduledAt, Mode: mode}
	s.routineTurn = true
	s.Title, s.Named = name, true
	s.state = StatePreflight
	entry := s.appendEntry(store.Entry{Kind: "user", Role: "user", Content: prompt, TimeZone: scheduledAt.Location().String(), InContext: true, Visible: true, Meta: map[string]any{"mode": string(s.Mode)}})

	e.mu.Lock()
	if e.live[sessionID] != nil || e.deleting[sessionID] || e.store.Has(sessionID) {
		e.mu.Unlock()
		return errors.New("The reserved session already exists")
	}
	if _, err := e.store.Load(sessionID); !errors.Is(err, store.ErrNotFound) {
		e.mu.Unlock()
		if err != nil {
			return err
		}
		return errors.New("The reserved session already exists")
	}
	if err := e.store.Save(s.doc()); err != nil {
		e.mu.Unlock()
		return err
	}
	ctx, cancel := context.WithCancel(e.ctx)
	s.cancel = cancel
	e.setLive(s)
	e.mu.Unlock()

	e.publishMessage(s, entry)
	e.announce(s, StatePreflight)
	e.startTurn(ctx, s, cancel)
	return nil
}

// RoutineStatus reports only the original scheduled turn. Loading its transcript never starts work.
func (e *Engine) RoutineStatus(sessionID string) (status, detail string, exists bool) {
	origin := e.routineOrigin(sessionID)
	if origin == nil {
		return "", "", false
	}
	if origin.Status != "" {
		return origin.Status, origin.Detail, true
	}
	if e.perms != nil && len(e.perms.Pending(sessionID)) != 0 {
		return "waiting_permission", "", true
	}
	if e.asks != nil && e.PendingQuestion(sessionID) != nil {
		return "waiting_answer", "", true
	}
	return "running", "", true
}

// RoutineOutcome preserves the terminal time and error category across a server restart.
func (e *Engine) RoutineOutcome(sessionID string) (finished time.Time, category string) {
	origin := e.routineOrigin(sessionID)
	if origin == nil || origin.Finished == nil {
		return time.Time{}, ""
	}
	return *origin.Finished, origin.Category
}

func (e *Engine) routineOrigin(id string) *store.Routine {
	if !store.ValidID(id) {
		return nil
	}
	e.mu.Lock()
	s := e.live[id]
	e.mu.Unlock()
	if s == nil {
		doc, err := e.store.Load(id)
		if err != nil || doc.Parent != "" {
			return nil
		}
		return doc.Routine
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.Parent != "" {
		return nil
	}
	return s.routineSnapshot()
}

// routineSnapshot copies the origin and terminal result while the session is locked.
func (s *Session) routineSnapshot() *store.Routine {
	if s.routine == nil {
		return nil
	}
	origin := *s.routine
	if s.routineResult != "" {
		origin.Status, origin.Detail = s.routineResult, s.routineDetail
		finished := s.routineFinished
		origin.Finished, origin.Category = &finished, s.routineCategory
	}
	return &origin
}

func (e *Engine) finishRoutine(s *Session, reason string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if !s.routineTurn {
		return false
	}
	e.waitSavedLocked(s)
	s.routineTurn = false
	s.routineFinished = time.Now().UTC()
	switch {
	case e.ctx.Err() != nil && !s.routineStopped && (reason == "error" || reason == "stopped"):
		s.routineResult, s.routineDetail, s.routineCategory = "interrupted", "The server stopped during the run", "shutdown"
	case reason == "error":
		s.routineResult = "failed"
	case reason == "stopped":
		s.routineResult = "stopped"
	case reason == "tool_limit":
		s.routineResult, s.routineDetail, s.routineCategory = "failed", "The run reached its tool limit", "tool_limit"
	default:
		s.routineResult = "completed"
	}
	if err := e.store.Save(s.doc()); err != nil {
		s.routineResult, s.routineDetail, s.routineCategory = "failed", err.Error(), "save"
	}
	return true
}

// toolPolicy reads the current global mode for every scheduled dispatch, including a child's.
func (e *Engine) toolPolicy(s *Session, fallback config.Mode) config.Mode {
	if s.routine == nil {
		return fallback
	}
	mode := e.cfg.Config().Mode
	if s.routine.Mode == config.ModeAllowlist && (mode == config.ModeFull || mode == config.ModeAllowlist) {
		return config.ModeAllowlist
	}
	return config.ModeAsk
}

// routineRefusal closes a request no approval could authorize.
func routineRefusal(s *Session, runner *tools.Runner, call llm.ToolCall, record *store.PermissionRecord) (perms.Decision, bool) {
	if s.routine == nil {
		return perms.Decision{}, false
	}
	var reason string
	switch call.Function.Name {
	case "write", "edit":
		if err := runner.CheckWrite(record.Path); err != nil {
			reason = err.Error()
		}
	case "bash":
		if runner.ShellBackground(json.RawMessage(call.Function.Arguments)) {
			reason = "Routine commands must finish in the foreground"
		}
	}
	if reason == "" {
		return perms.Decision{}, false
	}
	record.Decision, record.Reason = string(perms.DecideDeny), reason
	return perms.Decision{Kind: perms.DecideDeny, Reason: reason}, true
}

func (e *Engine) SetCalendar(calendar *routines.Manager) { e.calendar = calendar }

func (e *Engine) proposeRoutine(ctx context.Context, s *Session, call llm.ToolCall) (tools.Result, error) {
	s.mu.Lock()
	available := s.Parent == "" && s.routine == nil
	zone := s.calendarZone()
	project := s.Project

	s.mu.Unlock()
	if !available {
		return tools.Result{}, errors.New("schedule is unavailable in this session")
	}
	if project == "" {
		return tools.Result{}, errors.New("schedule requires a project folder")
	}
	if e.calendar == nil {
		return tools.Result{}, errors.New("schedule: the routine calendar is unavailable")
	}
	var args struct {
		Name     string      `json:"name"`
		Prompt   string      `json:"prompt"`
		Schedule string      `json:"schedule"`
		Mode     config.Mode `json:"mode"`
		Missed   *string     `json:"missed"`
	}
	if err := tools.DecodeArgs("schedule", json.RawMessage(call.Function.Arguments), &args); err != nil {
		return tools.Result{}, err
	}
	edit := routines.Edit{
		TimeZone: &zone,
		Name:     &args.Name, Project: &project, Prompt: &args.Prompt,
		Schedule: &args.Schedule, Mode: &args.Mode, Missed: args.Missed,
	}
	for {
		proposal, err := e.calendar.Propose(edit)
		if err != nil {
			return tools.Result{}, fmt.Errorf("schedule: %w", err)
		}
		q := Question{
			ID: newQuestionID(), CallID: call.ID, SessionID: s.ID, Text: "Create routine?",
			Options: []Option{{Label: "Create routine"}, {Label: "Cancel"}}, Proposal: &proposal,
		}
		once := strings.HasPrefix(proposal.Schedule, "@once")
		if once {
			q.Options = append(q.Options, Option{Label: "Choose another time"}, Option{Label: "Run now"})
			if proposal.Expired {
				q.Text = "The scheduled time has passed."
			}
		}
		ans, err := e.waitOn(ctx, s, q, func() {
			e.publish(s.ID, ev("question", map[string]any{"id": call.ID, "ask": q.ID, "proposal": proposal}))
		})
		if err != nil || ctx.Err() != nil {
			return tools.Result{Output: "routine proposal canceled: the session stopped"}, nil
		}
		if ans.TimeZone != "" && ans.TimeZone != zone {
			zone = ans.TimeZone
			proposal.TimeZone = zone
			if len(ans.Options) == 1 && ans.Options[0] != 1 && ans.Options[0] != 2 && proposal.Zone != zone {
				continue
			}
		}
		if once && len(ans.Options) == 1 && ans.Options[0] == 2 {
			args.Schedule = "@once " + ans.Text
			continue
		}
		runNow := once && len(ans.Options) == 1 && ans.Options[0] == 3
		if len(ans.Options) != 1 || (!runNow && ans.Options[0] != 0) || ans.Text != "" {
			return tools.Result{Output: "routine rejected by the user"}, nil
		}
		created, err := e.calendar.Confirm(proposal, runNow)
		if errors.Is(err, routines.ErrOnceElapsed) || errors.Is(err, routines.ErrProposalChanged) {
			continue
		}
		if err != nil {
			return tools.Result{}, fmt.Errorf("schedule: %w", err)
		}
		return tools.Result{
			Output: fmt.Sprintf("created routine %s (%s), schedule: %s, next run %s", created.ID, created.Name, proposal.Label, created.Next.Format("2006-01-02 15:04 -07:00")),
			Meta:   map[string]any{"routine_id": created.ID},
		}, nil
	}
}
