package routines

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/store"
)

type Definition struct {
	TimeZone string      `json:"timeZone,omitempty"`
	Consumed bool        `json:"consumed,omitempty"`
	ID       string      `json:"id"`
	Name     string      `json:"name"`
	Schedule string      `json:"schedule"`
	Project  string      `json:"project"`
	Agent    string      `json:"agent,omitempty"`
	Prompt   string      `json:"prompt"`
	Mode     config.Mode `json:"mode"`
	Enabled  bool        `json:"enabled"`
	Missed   string      `json:"missed"`
	Anchor   time.Time   `json:"anchor"`
	Next     *time.Time  `json:"next,omitempty"`
}

type Edit struct {
	TimeZone *string      `json:"timeZone,omitempty"`
	RunNow   bool         `json:"runNow,omitempty"`
	Name     *string      `json:"name"`
	Schedule *string      `json:"schedule"`
	Project  *string      `json:"project"`
	Agent    *string      `json:"agent"`
	Prompt   *string      `json:"prompt"`
	Mode     *config.Mode `json:"mode"`
	Enabled  *bool        `json:"enabled"`
	Missed   *string      `json:"missed"`
}

type Run struct {
	ID               string     `json:"id"`
	RoutineID        string     `json:"routineId"`
	Name             string     `json:"name"`
	Project          string     `json:"project"`
	SessionID        string     `json:"sessionId,omitempty"`
	SessionDeleted   bool       `json:"sessionDeleted,omitempty"`
	Reserved         string     `json:"reservedSession,omitempty"`
	Key              string     `json:"idempotencyKey,omitempty"`
	ScheduledAt      time.Time  `json:"scheduledAt"`
	FirstScheduledAt *time.Time `json:"firstScheduledAt,omitempty"`
	SkippedCount     int64      `json:"skippedCount,omitempty"`
	BlockingRun      string     `json:"blockingRun,omitempty"`
	StartedAt        time.Time  `json:"startedAt"`
	FinishedAt       *time.Time `json:"finishedAt,omitempty"`
	Trigger          string     `json:"trigger"`
	Status           string     `json:"status"`
	Detail           string     `json:"detail,omitempty"`
	Category         string     `json:"category,omitempty"`
	Revision         int64      `json:"revision"`
	Seen             int64      `json:"seen"`
	DismissOnRead    bool       `json:"dismissOnRead,omitempty"`
}

func (r Run) active() bool {
	return r.Status == "running" || r.Status == "waiting_permission" || r.Status == "waiting_answer"
}

type state struct {
	Version  int          `json:"version"`
	Zone     string       `json:"zone"`
	Routines []Definition `json:"routines"`
	Runs     []Run        `json:"runs"`
}

func (s state) clone() state {
	s.Routines = slices.Clone(s.Routines)
	s.Runs = slices.Clone(s.Runs)
	return s
}

// keptRuns is how many finished, read runs a routine keeps in its history.
// A run that carries a retry key stays for keyWindow anyway, so a repeated
// request finds it instead of starting the work again.
const (
	keptRuns  = 20
	keyWindow = 24 * time.Hour
)

// A run that finishes after deletion stays until its final revision is read.
// A routine keeps its newest keptRuns finished, read runs; active and unread
// runs always stay. Overlap records can outlive the run that blocked them.
func (s *state) pruneInbox(now time.Time) bool {
	defined := make(map[string]bool, len(s.Routines))
	for _, d := range s.Routines {
		defined[d.ID] = true
	}
	drop := make(map[int]bool)
	seen := make(map[string]int)
	for i := len(s.Runs) - 1; i >= 0; i-- {
		r := s.Runs[i]
		if r.active() || r.Seen < r.Revision {
			continue
		}
		seen[r.RoutineID]++
		if seen[r.RoutineID] > keptRuns && (r.Key == "" || now.Sub(r.StartedAt) >= keyWindow) {
			drop[i] = true
		}
	}
	kept := make(map[string]bool, len(s.Runs))
	before := len(s.Runs)
	i := -1
	s.Runs = slices.DeleteFunc(s.Runs, func(r Run) bool {
		i++
		if !drop[i] && (defined[r.RoutineID] || r.active() || (r.DismissOnRead && r.Seen < r.Revision)) {
			kept[r.ID] = true
			return false
		}
		return true
	})
	changed := len(s.Runs) != before
	for i, r := range s.Runs {
		if r.BlockingRun != "" && !kept[r.BlockingRun] {
			s.Runs[i].BlockingRun = ""
			changed = true
		}
	}
	return changed
}

type Snapshot struct {
	Today    string       `json:"today"`
	Routines []Definition `json:"routines"`
	Runs     []Run        `json:"runs"`
	Zone     string       `json:"zone"`
	Unread   int          `json:"unread"`
	Error    string       `json:"error,omitempty"`
}

type Engine interface {
	StartRoutine(sessionID, routineID, runID, name, project, agentID, prompt, trigger string, scheduledAt time.Time, mode config.Mode) error
	RoutineStatus(sessionID string) (status, detail string, exists bool)
	RoutineOutcome(sessionID string) (finished time.Time, category string)
}

type Manager struct {
	mu       sync.Mutex
	path     string
	state    state
	problem  error
	check    func(Definition) error
	engine   Engine
	now      func() time.Time
	location func() (*time.Location, string)
	wake     chan struct{}
	ctx      context.Context
	// Admission failures can arrive after the reservation is on disk.
	// Keep them until the result can be saved or the process stops.
	failures map[string]string
}

var ErrMissing = errors.New("Routine or execution not found")
var ErrBusy = errors.New("A routine is still active in this project")
var ErrProposalChanged = errors.New("The proposed next run changed. Request a new confirmation")
var ErrOnceElapsed = errors.New("The scheduled time has passed. Run now or choose another time")
var ErrClosed = errors.New("The routine calendar is unavailable")

type InputError struct{ error }

func invalid(s string) error { return InputError{errors.New(s)} }

func Open(ctx context.Context, home string, engine Engine, check func(Definition) error) *Manager {
	m := &Manager{
		ctx: ctx, path: filepath.Join(home, "routines.json"),
		engine: engine, check: check,
		now: time.Now, location: systemZone(),
		wake: make(chan struct{}, 1), failures: make(map[string]string),
	}
	_, zone := m.location()
	m.state = state{Version: 1, Zone: zone, Routines: []Definition{}, Runs: []Run{}}
	if !config.DirectoryLocksSupported {
		m.problem = errors.New("Routines require exclusive state directory locks on this platform")
		return m
	}
	raw, err := os.ReadFile(m.path)
	if errors.Is(err, os.ErrNotExist) {
		return m
	}
	if err == nil {
		var saved state
		if err = json.Unmarshal(raw, &saved); err == nil {
			err = validateState(saved)
		}
		if err == nil {
			// Older calendars only recorded consumption in the execution history.
			latest := make(map[string]time.Time)
			for _, run := range saved.Runs {
				if run.Trigger != "manual" && run.ScheduledAt.After(latest[run.RoutineID]) {
					latest[run.RoutineID] = run.ScheduledAt
				}
			}
			for i, d := range saved.Routines {
				if d.Enabled || d.Consumed || latest[d.ID].Before(d.Anchor) {
					continue
				}
				spec, _ := parseSchedule(d.Schedule)
				if !spec.once.IsZero() {
					saved.Routines[i].Consumed = true
				}
			}
			m.state = saved
		}
	}
	if err != nil {
		m.problem = fmt.Errorf("Read routines.json: %w", err)
		return m
	}
	if err = m.refresh(true); err != nil {
		m.problem = err
		return m
	}
	s := m.state.clone()
	if s.pruneInbox(m.now().UTC()) {
		m.problem = m.put(s)
	}
	return m
}

func validateState(s state) error {
	if s.Version != 1 || s.Routines == nil || s.Runs == nil || s.Zone == "" {
		return errors.New("Invalid calendar format or version")
	}
	ids := map[string]bool{}
	for _, d := range s.Routines {
		if d.ID == "" || ids[d.ID] || d.Anchor.IsZero() || d.Enabled != (d.Next != nil) || (d.Next != nil && d.Next.IsZero()) {
			return errors.New("Invalid routine record")
		}
		spec, err := validateDefinition(d)
		if err != nil {
			return err
		}
		if spec.once.IsZero() && spec.interval == 0 && spec.next(d.Anchor, d.Anchor, time.UTC).IsZero() {
			return errors.New("The saved schedule has no possible date")
		}
		ids[d.ID] = true
	}
	ids = map[string]bool{}
	for _, r := range s.Runs {
		if r.ID == "" || ids[r.ID] || r.RoutineID == "" || r.Revision < 1 || r.Seen < 0 || r.Seen > r.Revision {
			return errors.New("Invalid execution record")
		}
		switch r.Status {
		case "running", "waiting_permission", "waiting_answer":
			if r.Reserved == "" || r.FinishedAt != nil {
				return errors.New("Invalid active reservation")
			}
		case "completed", "failed", "skipped", "interrupted", "stopped":
			if r.FinishedAt == nil {
				return errors.New("Missing execution end time")
			}
		default:
			return errors.New("Unknown execution status")
		}
		ids[r.ID] = true
	}
	return nil
}

func (m *Manager) ready() error {
	if m.problem != nil {
		return fmt.Errorf("%w: %v", ErrClosed, m.problem)
	}
	if m.ctx.Err() != nil {
		return ErrClosed
	}
	return nil
}

func (m *Manager) put(s state) error {
	s.pruneInbox(m.now().UTC())
	raw, err := json.MarshalIndent(s, "", "  ")
	if err == nil {
		err = config.WriteAtomic(m.path, append(raw, '\n'), 0600)
	}
	if err == nil {
		m.state = s
	}
	return err
}

func (m *Manager) Snapshot() Snapshot {
	m.mu.Lock()
	defer m.mu.Unlock()
	s := m.state.clone()
	zone, name := m.location()
	snap := Snapshot{Routines: s.Routines, Runs: s.Runs, Zone: displayZone(name), Today: m.now().In(zone).Format("2006-01-02")}
	for i, d := range snap.Routines {
		loc, _ := calendarLocation(d.TimeZone, zone)
		snap.Routines[i].Next = localTime(d.Next, loc)
	}
	slices.Reverse(snap.Runs)
	for i, r := range snap.Runs {
		snap.Runs[i].ScheduledAt = r.ScheduledAt.In(zone)
		snap.Runs[i].StartedAt = r.StartedAt.In(zone)
		snap.Runs[i].FinishedAt = localTime(r.FinishedAt, zone)
		snap.Runs[i].FirstScheduledAt = localTime(r.FirstScheduledAt, zone)
		snap.Runs[i].Key = ""
		snap.Runs[i].Reserved = ""
		if r.Seen < r.Revision {
			snap.Unread++
		}
	}
	if m.problem != nil {
		snap.Error = m.problem.Error()
	}
	return snap
}

func validateDefinition(d Definition) (schedule, error) {
	if _, err := calendarLocation(d.TimeZone, time.UTC); err != nil {
		return schedule{}, err
	}
	if d.Name == "" || strings.TrimSpace(d.Prompt) == "" || d.Project == "" {
		return schedule{}, invalid("Enter a name, project and prompt")
	}
	if d.Mode != config.ModeAsk && d.Mode != config.ModeAllowlist {
		return schedule{}, invalid("Choose ask or allowlist for the routine permissions")
	}
	if d.Missed != "run_once" && d.Missed != "skip" {
		return schedule{}, invalid("Choose run_once or skip for missed runs")
	}
	spec, err := parseSchedule(d.Schedule)
	if err != nil {
		return schedule{}, InputError{err}
	}
	return spec, nil
}

func (m *Manager) signal() {
	select {
	case m.wake <- struct{}{}:
	default:
	}
}
func routineIndex(s state, id string) int {
	return slices.IndexFunc(s.Routines, func(d Definition) bool { return d.ID == id })
}

// Preview uses the same interval anchor as an unchanged, enabled definition.
func (m *Manager) Preview(id, expression string) (time.Time, string, error) {
	return m.PreviewInZone(id, expression, "")
}

func (m *Manager) PreviewInZone(id, expression, requested string) (time.Time, string, error) {
	spec, err := parseSchedule(strings.TrimSpace(expression))
	if err != nil {
		return time.Time{}, "", InputError{err}
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if err = m.ready(); err != nil {
		return time.Time{}, "", err
	}
	now := m.now().UTC()
	anchor := now
	zone, name := m.location()
	if id != "" {
		idx := routineIndex(m.state, id)
		if idx < 0 {
			return time.Time{}, "", ErrMissing
		}
		d := m.state.Routines[idx]
		if requested == "" {
			requested = d.TimeZone
		}
		if d.Enabled && d.Schedule == strings.TrimSpace(expression) && requested == d.TimeZone {
			anchor = d.Anchor
			if !spec.once.IsZero() {
				loc, _ := calendarLocation(d.TimeZone, zone)
				if d.TimeZone != "" {
					name = d.TimeZone
				}
				return d.Next.In(loc), displayZone(name), nil
			}
		}
	}
	zone, err = calendarLocation(requested, zone)
	if err != nil {
		return time.Time{}, "", err
	}
	if requested != "" {
		name = requested
	}
	at, err := spec.scheduledTime(now, anchor, zone)
	if err != nil {
		return at, name, err
	}
	return at.In(zone), displayZone(name), nil
}

// Proposal holds the calendar values shown for a single confirmation.
type Proposal struct {
	Definition
	Zone    string `json:"zone"`
	Label   string `json:"label"`
	Expired bool   `json:"expired,omitempty"`
}

func (m *Manager) Propose(p Edit) (Proposal, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	proposal, err := m.prepareLocked("", p, time.Time{})
	if err == nil && !proposal.Enabled {
		return Proposal{}, invalid("A proposed routine must be enabled")
	}
	return proposal, err
}

var routineIDPattern = regexp.MustCompile(`^rtn_[a-z2-7]{16}$`)

func (m *Manager) Confirm(proposal Proposal, runNow bool) (Definition, error) {
	if proposal.Next == nil || !routineIDPattern.MatchString(proposal.ID) {
		return Definition{}, invalid("Request a new routine proposal")
	}
	p := Edit{TimeZone: &proposal.TimeZone, RunNow: runNow, Name: &proposal.Name, Schedule: &proposal.Schedule, Project: &proposal.Project, Prompt: &proposal.Prompt,
		Mode: &proposal.Mode, Agent: &proposal.Agent, Missed: &proposal.Missed}
	return m.edit("", p, &proposal)
}

func (m *Manager) Edit(id string, p Edit) (Definition, error) {
	return m.edit(id, p, nil)
}

func (m *Manager) edit(id string, p Edit, expected *Proposal) (Definition, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	var anchor time.Time
	if expected != nil {
		if routineIndex(m.state, expected.ID) >= 0 {
			return Definition{}, invalid("This routine has already been created")
		}
		anchor = expected.Anchor
	}
	proposal, err := m.prepareLocked(id, p, anchor)
	if err != nil {
		return Definition{}, err
	}
	d := proposal.Definition
	if expected != nil {
		if d.Next == nil || proposal.Zone != expected.Zone || !d.Next.Equal(*expected.Next) {
			return Definition{}, ErrProposalChanged
		}
		d.ID = expected.ID
	}
	if proposal.Expired && !p.RunNow {
		return Definition{}, ErrOnceElapsed
	}
	if p.RunNow {
		if !proposal.Expired {
			return Definition{}, invalid("Run now requires an elapsed one-time schedule")
		}
		now := m.now()
		d.Next = &now
	}
	zone, _ := m.location()
	zone, _ = calendarLocation(d.TimeZone, zone)
	localNext := localTime(d.Next, zone)
	d.Next = localTime(d.Next, time.UTC)
	idx := routineIndex(m.state, id)
	s := m.state.clone()
	if idx < 0 {
		s.Routines = append(s.Routines, d)
	} else {
		s.Routines[idx] = d
	}
	if err = m.put(s); err != nil {
		return Definition{}, err
	}
	m.signal()
	d.Next = localNext
	return d, nil
}

func (m *Manager) prepareLocked(id string, p Edit, anchor time.Time) (Proposal, error) {
	if err := m.ready(); err != nil {
		return Proposal{}, err
	}
	now := m.now().UTC()
	d := Definition{ID: "rtn_" + store.RandomID(), Mode: config.ModeAsk, Enabled: true, Missed: "run_once", Anchor: now}
	idx := routineIndex(m.state, id)
	if id != "" {
		if idx < 0 {
			return Proposal{}, ErrMissing
		}
		d = m.state.Routines[idx]
	}
	old := d
	if p.TimeZone != nil {
		d.TimeZone = *p.TimeZone
	}
	if p.Name != nil {
		d.Name = strings.TrimSpace(*p.Name)
	}
	if p.Project != nil {
		d.Project = *p.Project
	}
	if p.Agent != nil {
		d.Agent = *p.Agent
	}
	if p.Prompt != nil {
		d.Prompt = *p.Prompt
	}
	if p.Missed != nil {
		d.Missed = *p.Missed
	}
	if p.Mode != nil {
		d.Mode = *p.Mode
	}
	if p.Schedule != nil {
		d.Schedule = strings.TrimSpace(*p.Schedule)
	}
	if p.Enabled != nil {
		d.Enabled = *p.Enabled
	}
	if old.Consumed && d.Schedule != old.Schedule && p.Enabled == nil {
		d.Enabled = true
	}
	if d.Enabled || d.Schedule != old.Schedule {
		d.Consumed = false
	}
	spec, err := validateDefinition(d)
	if err != nil {
		return Proposal{}, err
	}
	// Pausing a definition must still work after its folder disappears.
	if id == "" || d.Enabled || d.Project != old.Project || d.Agent != old.Agent {
		if err = m.check(d); err != nil {
			return Proposal{}, InputError{err}
		}
	}
	zone, name := m.location()
	if d.TimeZone != "" {
		zone, _ = calendarLocation(d.TimeZone, zone)
		name = d.TimeZone
	}
	expired := false
	if id == "" || d.Schedule != old.Schedule || d.TimeZone != old.TimeZone || d.Enabled != old.Enabled {
		d.Anchor = now
		if !anchor.IsZero() {
			d.Anchor = anchor
		}
		d.Next = nil
		if d.Enabled || spec.once.IsZero() || d.Schedule != old.Schedule || id == "" {
			next, err := spec.scheduledTime(now, d.Anchor, zone)
			if err != nil {
				return Proposal{}, err
			}
			if d.Enabled {
				expired = !spec.once.IsZero() && !next.After(now)
				next = next.In(zone)
				d.Next = &next
			}
		}
	}
	return Proposal{Definition: d, Zone: displayZone(name), Label: spec.label(d.Schedule), Expired: expired}, nil
}

func (m *Manager) Delete(id string) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.ready(); err != nil {
		return err
	}
	idx := routineIndex(m.state, id)
	if idx < 0 {
		return ErrMissing
	}
	if err := m.refresh(false); err != nil {
		return err
	}
	s := m.state.clone()
	s.Routines = slices.Delete(s.Routines, idx, idx+1)
	err := m.put(s)
	m.signal()
	return err
}

func (m *Manager) Read(id string, rev int64) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.ready(); err != nil {
		return err
	}
	for i, r := range m.state.Runs {
		if r.ID != id {
			continue
		}
		if rev <= 0 || rev > r.Revision {
			return invalid("Choose a displayed execution revision")
		}
		if r.Seen >= rev {
			return nil
		}
		s := m.state.clone()
		s.Runs[i].Seen = rev
		return m.put(s)
	}
	return ErrMissing
}

// Contains compares directory ancestry and accounts for names that refer to the
// same directory on a case-insensitive filesystem.
func Contains(a, b string) bool {
	relative, err := filepath.Rel(a, b)
	if err == nil && relative != ".." && !strings.HasPrefix(relative, ".."+string(filepath.Separator)) {
		return true
	}
	root, err := os.Stat(a)
	if err != nil {
		return false
	}
	for dir := b; ; dir = filepath.Dir(dir) {
		info, err := os.Stat(dir)
		if err == nil && os.SameFile(root, info) {
			return true
		}
		if dir == filepath.Dir(dir) {
			return false
		}
	}
}

func conflict(s state, d Definition) (Run, bool) {
	for _, r := range s.Runs {
		if r.active() && (r.RoutineID == d.ID || Contains(r.Project, d.Project) || Contains(d.Project, r.Project)) {
			return r, true
		}
	}
	return Run{}, false
}

// BeforeSessionDelete records the original turn's result while its transcript
// still exists. An active reservation keeps the session until the turn ends.
func (m *Manager) BeforeSessionDelete(id string) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	for _, r := range m.state.Runs {
		if !r.active() || r.Reserved != id {
			continue
		}
		if err := m.refresh(false); err != nil {
			return err
		}
		if now, ok := m.run(r.ID); ok && now.active() {
			return ErrBusy
		}
		break
	}
	return nil
}

func (m *Manager) Manual(id, key string) (Run, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.ready(); err != nil {
		return Run{}, err
	}
	if len(key) > 256 || strings.TrimSpace(key) == "" {
		return Run{}, invalid("Supply an Idempotency-Key for this run")
	}
	for _, r := range m.state.Runs {
		if r.RoutineID == id && r.Key == key {
			return r, nil
		}
	}
	index := routineIndex(m.state, id)
	if index < 0 {
		return Run{}, ErrMissing
	}
	if err := m.refresh(false); err != nil {
		return Run{}, err
	}
	d := m.state.Routines[index]
	if r, busy := conflict(m.state, d); busy {
		return r, ErrBusy
	}
	now := m.now().UTC()
	run, err := m.reserve(m.state.clone(), d, key, "manual", now, now)
	m.signal()
	return run, err
}

func (m *Manager) reserve(s state, d Definition, key, trigger string, due, now time.Time) (Run, error) {
	run := Run{
		ID: "run_" + store.RandomID(), RoutineID: d.ID, Name: d.Name, Project: d.Project,
		ScheduledAt: due, StartedAt: now, Trigger: trigger, Status: "running",
		Revision: 1, Seen: 1, Key: key,
	}
	run.Reserved = store.NewID()
	if trigger == "recovered" {
		run.Seen = 0
	}
	s.Runs = append(s.Runs, run)
	if err := m.put(s); err != nil {
		return Run{}, err
	}
	err := m.check(d)
	if err == nil {
		host, _ := m.location()
		loc, _ := calendarLocation(d.TimeZone, host)
		err = m.engine.StartRoutine(run.Reserved, d.ID, run.ID, d.Name, d.Project, d.Agent, d.Prompt, trigger, due.In(loc), d.Mode)
	}
	if err != nil {
		m.failures[run.ID] = err.Error()
	}
	if err = m.refresh(false); err != nil {
		return run, err
	}
	if now, ok := m.run(run.ID); ok {
		return now, nil
	}
	return run, nil
}

// run looks a run up by ID, since a write can prune the history around it.
func (m *Manager) run(id string) (Run, bool) {
	for _, r := range m.state.Runs {
		if r.ID == id {
			return r, true
		}
	}
	return Run{}, false
}

func (m *Manager) refresh(recovering bool) error {
	var updated state
	now := m.now().UTC()
	for i, r := range m.state.Runs {
		if !r.active() {
			continue
		}
		status, detail, exists := m.engine.RoutineStatus(r.Reserved)
		if msg, failed := m.failures[r.ID]; failed {
			status, detail = "failed", msg
		} else if recovering && (status == "" || status == "running" || status == "waiting_permission" || status == "waiting_answer") {
			status, detail = "interrupted", "The server stopped before the execution finished"
		} else if status == "" {
			status, detail = "interrupted", "The execution session is unavailable"
		}
		session := r.SessionID
		if exists {
			session = r.Reserved
		}
		if status == r.Status && detail == r.Detail && session == r.SessionID {
			continue
		}
		if updated.Version == 0 {
			updated = m.state.clone()
		}
		if status != r.Status || detail != r.Detail {
			r.Revision++
		}
		r.Status, r.Detail, r.SessionID = status, detail, session
		if !r.active() {
			r.DismissOnRead = routineIndex(updated, r.RoutineID) < 0
			finished, category := m.engine.RoutineOutcome(r.Reserved)
			if finished.IsZero() {
				finished = now
			}
			if status == "failed" && category == "" {
				category = "admission"
			}
			r.FinishedAt, r.Category = &finished, category
		}
		updated.Runs[i] = r
	}
	if updated.Version == 0 {
		return nil
	}
	if err := m.put(updated); err != nil {
		return err
	}
	for id := range m.failures {
		delete(m.failures, id)
	}
	return nil
}

// Consecutive omissions for the same reason share one history entry. The
// range stays useful even if downtime spans too many cron dates to enumerate.
func recordSkipped(s *state, d Definition, spec schedule, first, last, now time.Time, reason, blocking string) {
	count := int64(0)
	if first.Equal(last) {
		count = 1
	} else if spec.interval != 0 {
		count = int64(last.Sub(first)/spec.interval) + 1
	}
	for i := len(s.Runs) - 1; i >= 0; i-- {
		r := &s.Runs[i]
		if r.RoutineID != d.ID {
			continue
		}
		if r.Status != "skipped" || r.Detail != reason || r.BlockingRun != blocking || r.Project != d.Project || r.Name != d.Name {
			break
		}
		r.ScheduledAt = last
		r.FinishedAt = &now
		r.Revision++
		if r.SkippedCount != 0 && count != 0 {
			r.SkippedCount += count
		} else {
			r.SkippedCount = 0
		}
		newest := *r
		copy(s.Runs[i:], s.Runs[i+1:])
		s.Runs[len(s.Runs)-1] = newest
		return
	}
	s.Runs = append(s.Runs, Run{
		ID: "run_" + store.RandomID(), RoutineID: d.ID, Name: d.Name, Project: d.Project,
		Trigger: "scheduled", Status: "skipped", Detail: reason, BlockingRun: blocking,
		FirstScheduledAt: &first, ScheduledAt: last, StartedAt: now, FinishedAt: &now,
		SkippedCount: count, Revision: 1,
	})
}

func (m *Manager) tick() (time.Duration, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if err := m.ready(); err != nil {
		return time.Minute, err
	}
	if err := m.refresh(false); err != nil {
		return time.Second, err
	}
	now := m.now().UTC()
	zone, name := m.location()
	if name != m.state.Zone {
		s := m.state.clone()
		s.Zone = name
		for i, d := range s.Routines {
			spec, _ := parseSchedule(d.Schedule)
			if d.Enabled && d.TimeZone == "" && spec.once.IsZero() && spec.interval == 0 {
				next := spec.next(now, d.Anchor, zone).UTC()
				s.Routines[i].Next = &next
			}
		}
		if err := m.put(s); err != nil {
			return time.Second, err
		}
	}
	type dueRoutine struct {
		index int
		zone  *time.Location
		spec  schedule
		at    time.Time
	}
	var due []dueRoutine
	for i, d := range m.state.Routines {
		if d.Next == nil || d.Next.After(now) {
			continue
		}
		spec, _ := parseSchedule(d.Schedule)
		loc, _ := calendarLocation(d.TimeZone, zone)
		at := *d.Next
		if spec.once.IsZero() {
			if last := spec.latest(now, d.Anchor, loc).UTC(); last.After(at) {
				at = last
			}
		}
		due = append(due, dueRoutine{i, loc, spec, at})
	}
	sort.Slice(due, func(i, j int) bool {
		if due[i].at.Equal(due[j].at) {
			return m.state.Routines[due[i].index].ID < m.state.Routines[due[j].index].ID
		}
		return due[i].at.Before(due[j].at)
	})
	// Keep simultaneous claims until this pass ends, even if a fast turn
	// finishes before the next routine is admitted.
	var claims state
	for _, item := range due {
		if m.ctx.Err() != nil {
			return time.Minute, ErrClosed
		}
		d := m.state.Routines[item.index]
		s := m.state.clone()
		first, at := *d.Next, item.at
		if item.spec.once.IsZero() {
			next := item.spec.next(now, d.Anchor, item.zone).UTC()
			s.Routines[item.index].Next = &next
		} else {
			s.Routines[item.index].Consumed = true
			s.Routines[item.index].Enabled = false
			s.Routines[item.index].Next = nil
		}
		trigger, reason, blocking := "scheduled", "", ""
		if !at.Truncate(time.Minute).Equal(now.Truncate(time.Minute)) {
			switch {
			case d.Missed == "skip":
				reason = "Missed while the server was unavailable"
			case now.Sub(at) > 168*time.Hour:
				reason = "Missed more than seven days ago"
			default:
				trigger = "recovered"
			}
		}
		active, busy := conflict(s, d)
		if !busy {
			active, busy = conflict(claims, d)
		}
		if busy {
			reason = "Overlaps an active execution"
			blocking = active.ID
		}
		if reason != "" {
			recordSkipped(&s, d, item.spec, first, at, now, reason, blocking)
			if err := m.put(s); err != nil {
				return time.Second, err
			}
			continue
		}
		if first.Before(at) {
			previous := item.spec.latest(at.Add(-time.Nanosecond), d.Anchor, item.zone).UTC()
			recordSkipped(&s, d, item.spec, first, previous, now, "Superseded by a more recent occurrence", "")
		}
		run, err := m.reserve(s, d, "", trigger, at, now)
		if err != nil {
			return time.Second, err
		}
		run.Status = "running"
		claims.Runs = append(claims.Runs, run)
	}
	delay := time.Minute
	for _, r := range m.state.Runs {
		if r.active() {
			delay = time.Second
			break
		}
	}
	for _, d := range m.state.Routines {
		if d.Next != nil {
			delay = min(delay, d.Next.Sub(m.now()))
		}
	}
	return max(time.Millisecond, delay), nil
}

// WaitAdmissions joins a manual request that began before cancellation.
func (m *Manager) WaitAdmissions() {
	m.mu.Lock()
	m.mu.Unlock()
}

func (m *Manager) Serve() {
	if m.problem != nil {
		return
	}
	for m.ctx.Err() == nil {
		delay, err := m.tick()
		if err != nil && m.ctx.Err() == nil {
			log.Printf("Update routine calendar: %v", err)
		}
		timer := time.NewTimer(delay)
		select {
		case <-m.ctx.Done():
			timer.Stop()
			return
		case <-m.wake:
			timer.Stop()
		case <-timer.C:
		}
	}
}
