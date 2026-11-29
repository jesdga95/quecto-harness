package agent

import (
	"context"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/perms"
	"github.com/jesdga95/quecto-harness/internal/routines"
	"github.com/jesdga95/quecto-harness/internal/store"
)

func startRoutineForTest(t *testing.T, h *harness, mode config.Mode) *Session {
	t.Helper()
	id := store.NewID()
	if err := h.engine.StartRoutine(id, "routine", "run", "Check project", h.project, "", "Inspect the project", "manual", time.Now(), mode); err != nil {
		t.Fatal(err)
	}
	s, err := h.engine.Get(id)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func checkRoutineStatus(t *testing.T, e *Engine, id, want string) {
	t.Helper()
	status, detail, exists := e.RoutineStatus(id)
	if !exists || status != want {
		t.Fatalf("Routine status = %q, %q, %v, want %q", status, detail, exists, want)
	}
}

func TestRoutineAdmissionAndOriginalResult(t *testing.T) {
	h := newHarness(t, "stream_tool.txt", "stream_plain.txt", "stream_error.txt")
	if _, err := h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull }); err != nil {
		t.Fatal(err)
	}
	s := startRoutineForTest(t, h, config.ModeAsk)
	card := waitForCard(t, h, s.ID)
	checkRoutineStatus(t, h.engine, s.ID, "waiting_permission")
	doc, err := h.store.Load(s.ID)
	if err != nil || doc.Routine == nil || doc.Routine.RunID != "run" || len(doc.Entries) == 0 || doc.Entries[0].Kind != "user" {
		t.Fatalf("First message and origin: %v, %v", doc, err)
	}
	reopened := &Engine{store: h.store}
	checkRoutineStatus(t, reopened, s.ID, "running")
	if err := h.engine.StartRoutine(s.ID, "routine", "run", "Duplicate", h.project, "", "Work again", "manual", time.Now(), config.ModeAsk); err == nil {
		t.Fatal("Duplicate admission succeeded")
	}
	if err := h.broker.Resolve(card, perms.Decision{Kind: perms.DecideOnce}); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	checkRoutineStatus(t, reopened, s.ID, "completed")
	if _, err := h.engine.Send(s.ID, "Continue", nil); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	checkRoutineStatus(t, h.engine, s.ID, "completed")
	checkRoutineStatus(t, reopened, s.ID, "completed")
}

func TestRoutineFailedAdmissionNeverContactsModel(t *testing.T) {
	h := newHarness(t)
	id := store.NewID()
	if err := os.Rename(h.paths.Sessions, h.paths.Sessions+".unavailable"); err != nil {
		t.Fatal(err)
	}
	if err := h.engine.StartRoutine(id, "routine", "run", "Check", h.project, "", "Inspect", "manual", time.Now(), config.ModeAsk); err == nil {
		t.Fatal("Failed admission started")
	}
	if h.engine.IsLive(id) || h.store.Has(id) {
		t.Fatal("Failed admission published a session")
	}
	h.replay.mu.Lock()
	defer h.replay.mu.Unlock()
	if len(h.replay.Queries)+len(h.replay.Order)+len(h.replay.Requests) != 0 {
		t.Fatal("Failed admission reached the model")
	}
}

func TestRoutineQuestionAndStop(t *testing.T) {
	h := newHarness(t, "stream_ask.txt")
	s := startRoutineForTest(t, h, config.ModeAllowlist)
	waitForQuestion(t, h, s.ID)
	checkRoutineStatus(t, h.engine, s.ID, "waiting_answer")
	if _, err := h.engine.Stop(s.ID); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	checkRoutineStatus(t, &Engine{store: h.store}, s.ID, "stopped")
}

func TestRoutineWaitsForStoppedChild(t *testing.T) {
	h, _ := launcher(t)
	if _, err := h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull }); err != nil {
		t.Fatal(err)
	}
	h.replay.forModel("Alpha-12B", "stream_subagent_wait.txt")
	h.replay.forModel("Beta-30B", "stream_tool.txt")
	s := startRoutineForTest(t, h, config.ModeAsk)
	child := childOf(t, h, s)
	waitForCard(t, h, s.ID)
	checkRoutineStatus(t, h.engine, s.ID, "waiting_permission")
	if child.routine == nil || child.routine.Mode != config.ModeAsk || child.Project != s.Project {
		t.Fatal("Child changed routine policy")
	}
	if _, err := h.engine.Stop(s.ID); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	checkRoutineStatus(t, &Engine{store: h.store}, s.ID, "stopped")
	if child.State() != StateIdle || len(h.broker.Pending(s.ID)) != 0 {
		t.Fatal("Stopped root still owns running work")
	}
}

type revokeRoutineRule struct {
	*recorder
	once   sync.Once
	revoke func()
}

func (p *revokeRoutineRule) Publish(id string, e Event) {
	p.recorder.Publish(id, e)
	if e.Type == "tool_start" {
		p.once.Do(p.revoke)
	}
}

func TestRoutineRechecksRulesAtDispatchAndBetweenCalls(t *testing.T) {
	h := newHarness(t, "stream_two_tools.txt", "stream_plain.txt")
	if _, err := h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull }); err != nil {
		t.Fatal(err)
	}
	if err := h.cfg.AddAllow(h.project, "echo"); err != nil {
		t.Fatal(err)
	}
	h.engine.hub = &revokeRoutineRule{recorder: h.rec, revoke: func() {
		if err := h.cfg.RemoveAllow(h.project, "echo"); err != nil {
			t.Error(err)
		}
	}}
	s := startRoutineForTest(t, h, config.ModeAllowlist)
	first := waitForCard(t, h, s.ID)
	if r, _ := h.broker.Lookup(first); r.Command != "echo one" {
		t.Fatalf("First card = %q", r.Command)
	}
	if _, err := h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAsk }); err != nil {
		t.Fatal(err)
	}
	if err := h.cfg.AddAllow(h.project, "echo"); err != nil {
		t.Fatal(err)
	}
	if err := h.broker.Resolve(first, perms.Decision{Kind: perms.DecideOnce}); err != nil {
		t.Fatal(err)
	}
	second := waitForCard(t, h, s.ID)
	if r, _ := h.broker.Lookup(second); r.Command != "echo two" {
		t.Fatalf("Second card = %q", r.Command)
	}
	if err := h.broker.Resolve(second, perms.Decision{Kind: perms.DecideDeny}); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
}

func TestRoutineMCPReadRequiresApprovalUnderFull(t *testing.T) {
	h := newHarness(t, "stream_mcp.txt", "stream_plain.txt")
	if _, err := h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull }); err != nil {
		t.Fatal(err)
	}
	server := mcpFake("fake")
	server.ReadOnly = true
	server.Allow = []string{"echo"}
	withMCP(t, h, server)
	s := startRoutineForTest(t, h, config.ModeAsk)
	card := waitForCard(t, h, s.ID)
	if r, _ := h.broker.Lookup(card); r.Server != "fake" || r.MCPTool != "echo" {
		t.Fatalf("MCP card = %+v", r)
	}
	if err := h.broker.Resolve(card, perms.Decision{Kind: perms.DecideOnce}); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	if got := toolOutput(t, s, "mcp__fake__echo"); !strings.Contains(got, "echo:") {
		t.Fatalf("MCP result = %q", got)
	}
}

func TestRoutineRejectsDetachedWork(t *testing.T) {
	h, _ := launcher(t)
	if _, err := h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist }); err != nil {
		t.Fatal(err)
	}
	h.replay.forModel("Alpha-12B", "stream_subagent.txt", "stream_plain.txt")
	s := startRoutineForTest(t, h, config.ModeAllowlist)
	waitIdle(t, s)
	if len(h.store.Children(s.ID)) != 0 {
		t.Fatal("Detached child was started")
	}
	if got := toolOutput(t, s, "subagent"); !strings.Contains(got, "must wait") {
		t.Fatalf("Detached result = %q", got)
	}
	if err := h.engine.ShellAction(s.ID, "call", "background"); err == nil {
		t.Fatal("Routine command accepted manual backgrounding")
	}
}

func TestRoutineFailureTimeAndCategorySurviveRestart(t *testing.T) {
	h := newHarness(t, "stream_error.txt", "stream_error.txt", "stream_error.txt")
	before := time.Now()
	s := startRoutineForTest(t, h, config.ModeAsk)
	waitIdle(t, s)
	reopened := &Engine{store: h.store}
	checkRoutineStatus(t, reopened, s.ID, "failed")
	live, kind := h.engine.RoutineOutcome(s.ID)
	stored, category := reopened.RoutineOutcome(s.ID)
	if live.Before(before) || !stored.Equal(live) || kind == "" || category != kind {
		t.Fatalf("Routine outcome = %v %q, on disk %v %q", live, kind, stored, category)
	}
	if h.replay.Count() != len(h.engine.retry)+1 {
		t.Fatalf("Failed routine made %d model calls", h.replay.Count())
	}
}

func TestRoutineServerShutdownExpiresApproval(t *testing.T) {
	h := newHarness(t, "stream_tool.txt")
	s := startRoutineForTest(t, h, config.ModeAsk)
	waitForCard(t, h, s.ID)
	h.cancel()
	waitIdle(t, s)
	reopened := &Engine{store: h.store}
	checkRoutineStatus(t, reopened, s.ID, "interrupted")
	finished, category := reopened.RoutineOutcome(s.ID)
	if finished.IsZero() || category != "shutdown" {
		t.Fatalf("Shutdown outcome = %v, %q", finished, category)
	}
}

func TestRoutineBackgroundCommandCannotStart(t *testing.T) {
	h := newHarness(t, "stream_background.txt", "stream_plain.txt")
	s := startRoutineForTest(t, h, config.ModeAsk)
	waitIdle(t, s)
	if len(h.engine.Processes(s.ID)) != 0 || len(h.broker.Pending(s.ID)) != 0 {
		t.Fatal("A background command was admitted")
	}
	if got := toolOutput(t, s, "bash"); !strings.Contains(got, "foreground") {
		t.Fatalf("Background result = %q", got)
	}
}

func TestRoutineRetriesTransientChatWithinOriginalTurn(t *testing.T) {
	h := newHarness(t, "stream_error.txt", "stream_plain.txt")
	s := startRoutineForTest(t, h, config.ModeAsk)
	waitIdle(t, s)
	checkRoutineStatus(t, &Engine{store: h.store}, s.ID, "completed")
	if h.replay.Count() != 2 {
		t.Fatalf("Transient Chat failure made %d requests", h.replay.Count())
	}
	sessions := h.store.List(h.project)
	if len(sessions) != 1 || sessions[0].ID != s.ID {
		t.Fatalf("Retry sessions = %+v", sessions)
	}
	doc, err := h.store.Load(s.ID)
	if err != nil {
		t.Fatal(err)
	}
	userMessages := 0
	for _, entry := range doc.Entries {
		if entry.Kind == "user" {
			userMessages++
		}
	}
	if userMessages != 1 {
		t.Fatalf("Retry recorded %d user messages", userMessages)
	}
}

func TestScheduleWaitsForEachDecision(t *testing.T) {
	for _, policy := range []config.Mode{config.ModeAsk, config.ModeFull, config.ModeAllowlist} {
		t.Run(string(policy), func(t *testing.T) {
			h := newHarness(t, "stream_schedule.txt", "stream_plain.txt", "stream_plain.txt")
			if _, err := h.cfg.Update(func(c *config.Config) { c.Mode = policy }); err != nil {
				t.Fatal(err)
			}
			calendar := routines.Open(context.Background(), t.TempDir(), h.engine, func(routines.Definition) error { return nil })
			h.engine.SetCalendar(calendar)
			s := h.session(t)
			h.engine.Send(s.ID, "Check the project daily", nil)
			q := waitForQuestion(t, h, s.ID)
			if q.Proposal == nil || q.Proposal.Project != h.project || q.Proposal.Missed != "run_once" || len(calendar.Snapshot().Routines) != 0 {
				t.Fatalf("unexpected proposal: %+v", q)
			}
			choice := 0
			if policy == config.ModeAsk {
				choice = 1
			}
			if err := h.engine.Answer(q.ID, Answer{Options: []int{choice}}); err != nil {
				t.Fatal(err)
			}
			waitIdle(t, s)
			if err := h.engine.Answer(q.ID, Answer{Options: []int{0}}); err == nil {
				t.Fatal("accepted a second decision")
			}
			got := calendar.Snapshot().Routines
			doc, _, _, _ := s.Snapshot()
			result := toolResult(t, doc, "schedule")
			if choice == 1 {
				if len(got) != 0 || !strings.Contains(result.Content, "rejected") {
					t.Fatalf("rejection: %+v, %q", got, result.Content)
				}
			} else if len(got) != 1 || got[0].ID != q.Proposal.ID || !strings.Contains(result.Content, got[0].ID) || !strings.Contains(result.Content, q.Proposal.Label) || !strings.Contains(result.Content, q.Proposal.Next.Format("2006-01-02 15:04 -07:00")) {
				t.Fatalf("creation: %+v, %q", got, result.Content)
			}
		})
	}
}
