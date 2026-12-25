package agent

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
	"unicode/utf8"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/store"
	"github.com/jesdga95/quecto-harness/internal/tools"
)

// waitEnded returns a session's processes once none of them is running.
func waitEnded(t *testing.T, h *harness, session string) []Process {
	t.Helper()
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) {
		procs := h.engine.Processes(session)
		running := false
		for _, p := range procs {
			if p.Status == "running" {
				running = true
			}
		}
		if len(procs) > 0 && !running {
			return procs
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatal("no background process ended")
	return nil
}

// A background command answers at once with the process it started, streams its
// tail, and tells the conversation how it ended.
func TestBackgroundProcessRunsAndPingsBack(t *testing.T) {
	h := newHarness(t, "stream_background.txt", "stream_plain.txt")
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist })
	h.cfg.AddAllow(h.project, seqCommand())
	s := h.session(t)
	h.engine.Send(s.ID, "run that in the background", nil)
	waitIdle(t, s)

	out := toolOutput(t, s, "bash")
	if !strings.Contains(out, "Running in the background") {
		t.Errorf("the bash answer = %q", out)
	}
	starts := h.rec.ofType("proc_start")
	if len(starts) != 1 {
		t.Fatalf("proc_start events = %d, want one", len(starts))
	}
	if starts[0].Fields["pid"] == nil || starts[0].Fields["pid"] == 0 {
		t.Errorf("proc_start = %v, want a pid", starts[0].Fields)
	}

	procs := waitEnded(t, h, s.ID)
	if procs[0].Status != "done" {
		t.Errorf("status = %s, want done", procs[0].Status)
	}
	if procs[0].ExitCode == nil || *procs[0].ExitCode != 0 {
		t.Errorf("exit code = %v", procs[0].ExitCode)
	}
	if len(procs[0].Tail) != 3 {
		t.Errorf("tail = %v, want the three lines it printed", procs[0].Tail)
	}
	if procs[0].Spill == "" {
		t.Error("a background command keeps its whole output on disk")
	}

	notice := waitForEntryFrom(t, s, "Background process")
	// The notice starts a turn of its own, which writes the session until it
	// ends, so the test waits for it before the folder goes.
	waitIdle(t, s)
	if !strings.Contains(notice.Content, "exited with code 0") {
		t.Errorf("the notice = %q", notice.Content)
	}
	if !strings.Contains(notice.Content, "1") {
		t.Errorf("the notice carries no tail: %q", notice.Content)
	}
	// The notice records the process for the transcript row, with the tail
	// the model was given.
	rec := noticeProc(t, notice.Meta)
	if rec["id"] != procs[0].ID || rec["status"] != "done" || rec["exit_code"] != 0 {
		t.Errorf("notice record = %v, want %s done with code 0", rec, procs[0].ID)
	}
	if tail, ok := rec["tail"].([]string); !ok || len(tail) != 3 {
		t.Errorf("notice tail = %v, want the three lines it printed", rec["tail"])
	}
	var noticeEv bool
	for _, ev := range h.rec.ofType("message") {
		if ev.Fields["from"] != "Background process" {
			continue
		}
		noticeEv = true
		if p, ok := ev.Fields["procs"].([]any); !ok || len(p) != 1 {
			t.Errorf("the message event carries no process record: %v", ev.Fields)
		}
	}
	if !noticeEv {
		t.Error("no message event for the notice")
	}
	if len(h.rec.ofType("proc_output")) == 0 {
		t.Error("no proc_output event reached the browser")
	}
	counts := h.rec.ofType("procs")
	if len(counts) != 2 {
		t.Fatalf("procs events = %d, want one at the start and one at the end", len(counts))
	}
	if counts[0].Fields["running"] != 1 || counts[1].Fields["running"] != 0 {
		t.Errorf("running counts = %v and %v, want 1 then 0", counts[0].Fields["running"], counts[1].Fields["running"])
	}
}

// Stopping one reports it as stopped and still tells the conversation.
func TestStoppingABackgroundProcess(t *testing.T) {
	h := newHarness(t, "stream_background_long.txt", "stream_plain.txt")
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist })
	h.cfg.AddAllow(h.project, "sleep")
	s := h.session(t)
	h.engine.Send(s.ID, "start it and leave it running", nil)
	waitIdle(t, s)

	procs := h.engine.Processes(s.ID)
	if len(procs) != 1 || procs[0].Status != "running" {
		t.Fatalf("processes = %v", procs)
	}
	if err := h.engine.StopProcess(s.ID, procs[0].ID); err != nil {
		t.Fatal(err)
	}
	ended := waitEnded(t, h, s.ID)
	if ended[0].Status != "stopped" {
		t.Errorf("status = %s, want stopped", ended[0].Status)
	}
	notice := waitForEntryFrom(t, s, "Background process")
	if !strings.Contains(notice.Content, "was stopped") {
		t.Errorf("the notice = %q", notice.Content)
	}
	if rec := noticeProc(t, notice.Meta); rec["status"] != "stopped" {
		t.Errorf("notice status = %v, want stopped", rec["status"])
	}
	// The notice starts a turn of its own, which writes the session until it
	// ends, so the test waits for it rather than removing the folder under it.
	waitIdle(t, s)
}

// A session that is stopped hears nothing about the commands it started, so
// nothing there opens a turn again.
func TestStoppingASessionSilencesItsProcesses(t *testing.T) {
	h := newHarness(t, "stream_background_long.txt", "stream_plain.txt")
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist })
	h.cfg.AddAllow(h.project, "sleep")
	s := h.session(t)
	h.engine.Send(s.ID, "start it", nil)
	waitIdle(t, s)
	if len(h.engine.Processes(s.ID)) != 1 {
		t.Fatalf("processes = %v", h.engine.Processes(s.ID))
	}
	h.engine.Stop(s.ID)
	ended := waitEnded(t, h, s.ID)
	if ended[0].Status != "stopped" {
		t.Errorf("status = %s, want stopped", ended[0].Status)
	}
	s.mu.Lock()
	entries := append([]store.Entry{}, s.Entries...)
	s.mu.Unlock()
	for _, e := range entries {
		if e.From == "Background process" {
			t.Error("a session that was stopped heard about its own process")
		}
	}
}

// Stopping a session reaches a subagent that has finished its turn: its
// command is stopped and the subagent hears nothing that would start a turn.
func TestStoppingASessionReachesAnIdleSubagent(t *testing.T) {
	h := newHarness(t, "stream_background_long.txt", "stream_plain.txt")
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist })
	h.cfg.AddAllow(h.project, "sleep")
	parent := h.session(t)
	child := h.session(t)
	h.engine.Send(child.ID, "start it", nil)
	waitIdle(t, child)
	// The link is made once the turn is over, so the finished turn reports
	// to nobody and the child is idle when its launcher is stopped.
	h.engine.wg.Wait()
	child.Parent = parent.ID
	if procs := h.engine.Processes(child.ID); len(procs) != 1 || procs[0].Status != "running" {
		t.Fatalf("processes = %v", procs)
	}

	if _, err := h.engine.Stop(parent.ID); err != nil {
		t.Fatal(err)
	}
	ended := waitEnded(t, h, child.ID)
	if ended[0].Status != "stopped" {
		t.Errorf("status = %s, want stopped", ended[0].Status)
	}
	time.Sleep(100 * time.Millisecond)
	if child.State() != StateIdle {
		t.Errorf("the subagent is in %s after its launcher was stopped", child.State())
	}
	child.mu.Lock()
	entries := append([]store.Entry{}, child.Entries...)
	child.mu.Unlock()
	for _, e := range entries {
		if e.From == "Background process" {
			t.Error("a subagent whose launcher was stopped heard about its process")
		}
	}
}

// A background flag that is not a JSON boolean is the model's mistake. The call
// answers with the field, what it held and what it takes, and nothing runs.
func TestABackgroundFlagThatIsNotABooleanRunsNothing(t *testing.T) {
	h := newHarness(t, "stream_plain.txt")
	s := h.session(t)
	runner, err := tools.NewRunner(h.project, h.cfg.Config())
	if err != nil {
		t.Fatal(err)
	}
	call := llm.ToolCall{ID: "call_b", Type: "function", Function: llm.FunctionCall{
		Name:      "bash",
		Arguments: `{"command":"touch ran","background":"True"}`,
	}}
	if _, err := h.engine.runBash(context.Background(), s, runner, call); err == nil ||
		!strings.Contains(err.Error(), `bash: background got string "True", expected JSON boolean true or false`) {
		t.Errorf("the call answered %v", err)
	}
	if procs := h.engine.Processes(s.ID); len(procs) != 0 {
		t.Errorf("processes = %v, want none", procs)
	}
	if _, err := os.Stat(filepath.Join(h.project, "ran")); err == nil {
		t.Error("the refused call ran its command")
	}
}

// A command still running after the configured wait moves to the background,
// and the call returns so the turn goes on.
func TestASlowCommandMovesToTheBackground(t *testing.T) {
	h := newHarness(t, "stream_sleep.txt", "stream_plain.txt")
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist; c.BackgroundAfter = time.Second })
	h.cfg.AddAllow(h.project, "sleep")
	s := h.session(t)
	h.engine.Send(s.ID, "wait a while", nil)
	waitIdle(t, s)

	out := toolOutput(t, s, "bash")
	if !strings.Contains(out, "Still running after 1s, so it was moved to the background as p-1") {
		t.Errorf("the bash answer = %q", out)
	}
	procs := h.engine.Processes(s.ID)
	if len(procs) != 1 || procs[0].Status != "running" || procs[0].Command != "sleep 30" {
		t.Fatalf("processes = %v", procs)
	}
	if len(h.rec.ofType("proc_start")) != 1 {
		t.Error("the move to the background was not announced")
	}
	h.engine.StopProcesses(s.ID, true)
	waitEnded(t, h, s.ID)
}

// The person can stop a command the turn is waiting on, or move it to the
// background, without stopping the turn.
func TestAForegroundCommandCanBeStoppedOrMoved(t *testing.T) {
	for _, action := range []string{shellStop, shellBackground} {
		t.Run(action, func(t *testing.T) {
			h := newHarness(t, "stream_sleep.txt", "stream_plain.txt")
			h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist; c.BackgroundAfter = 0 })
			h.cfg.AddAllow(h.project, "sleep")
			s := h.session(t)
			h.engine.Send(s.ID, "wait a while", nil)

			deadline := time.Now().Add(10 * time.Second)
			for {
				err := h.engine.ShellAction(s.ID, "call_s", action)
				if err == nil {
					break
				}
				if !errors.Is(err, ErrNoShell) || time.Now().After(deadline) {
					t.Fatal(err)
				}
				time.Sleep(10 * time.Millisecond)
			}
			waitIdle(t, s)

			out := toolOutput(t, s, "bash")
			want := "stopped by the user"
			if action == shellBackground {
				want = "The user moved it to the background after 0s"
			}
			if !strings.Contains(out, want) {
				t.Errorf("the bash answer = %q, want it to say %q", out, want)
			}
			if err := h.engine.ShellAction(s.ID, "call_s", action); !errors.Is(err, ErrNoShell) {
				t.Errorf("an action on a finished call = %v", err)
			}
			h.engine.StopProcesses(s.ID, true)
			if action == shellBackground {
				waitEnded(t, h, s.ID)
			}
		})
	}
}

// A progress bar redraws itself with carriage returns and no newline, so its
// whole run arrives as one long line. The tail keeps what a terminal shows.
func TestTailKeepsWhatATerminalShows(t *testing.T) {
	var b strings.Builder
	for i := 0; i <= 5000; i++ {
		fmt.Fprintf(&b, "%d%% done\r", i/50)
	}
	b.WriteString("100% done")
	if got := screenLine(b.String()); got != "100% done" {
		t.Fatalf("screen line = %q", got)
	}
	if got := screenLine("progress\r"); got != "progress" {
		t.Fatalf("line ending in a carriage return = %q", got)
	}
	long := strings.Repeat("é", tailLineMax)
	got := screenLine(long)
	if len(got) > tailLineMax || !strings.HasPrefix(got, "…") || !utf8.ValidString(got) {
		t.Fatalf("long line kept %d bytes, valid %v", len(got), utf8.ValidString(got))
	}
}

// However much a command printed, its exit notice stays small and ends with
// its last line.
func TestExitNoticeStaysSmall(t *testing.T) {
	code := 0
	pr := Process{ID: "p1", Command: "curl -O big", ExitCode: &code}
	for i := 0; i < 20; i++ {
		pr.Tail = append(pr.Tail, screenLine(strings.Repeat("x", 64<<10)))
	}
	pr.Tail = append(pr.Tail, "saved big")
	notice := exitNotice(pr)
	if len(notice) > noticeMax+500 {
		t.Fatalf("notice is %d bytes", len(notice))
	}
	if !strings.HasSuffix(notice, "\n  saved big") || !strings.Contains(notice, "left out to fit") {
		t.Fatalf("notice = %q", notice[len(notice)-200:])
	}
	short := exitNotice(Process{ID: "p2", Command: "ls", ExitCode: &code, Tail: []string{"a", "b"}})
	if !strings.HasSuffix(short, "Last lines of its output:\n  a\n  b") {
		t.Fatalf("short notice = %q", short)
	}
}

func TestTailBudgetIncludesLineFormatting(t *testing.T) {
	line := strings.Repeat("x", 200)
	var tail []string
	for range 20 {
		tail = append(tail, line)
	}
	lines, cut := lastLines(tail)
	if !cut || len(lines) != 19 {
		t.Fatalf("Kept %d lines, cut %v, want 19 and true", len(lines), cut)
	}
}

func TestShortenedProcessTailKeepsTheFullLogAvailable(t *testing.T) {
	dir := t.TempDir()
	runner, err := tools.NewRunner(dir, config.Config{})
	if err != nil {
		t.Fatal(err)
	}
	runner.SpillTo(t.TempDir())
	raw := "loading\r" + strings.Repeat("é", 2000) + "\n"
	if err := os.WriteFile(filepath.Join(dir, "progress"), []byte(raw), 0600); err != nil {
		t.Fatal(err)
	}
	cat := "cat progress"
	if runtime.GOOS == "windows" {
		cat = "cmd /c type progress"
	}
	var rec recorder
	output := make(chan Event, 1)
	ended := make(chan struct{})
	registry := NewRegistry(func(id string, e Event) {
		rec.Publish(id, e)
		if e.Type == "proc_output" {
			output <- e
		}
	}, func(string, string, Process) { close(ended) })
	pr, err := registry.Start(t.Context(), runner, "s1", "c1", tools.RunShellArgs{Command: cat})
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-ended:
	case <-time.After(10 * time.Second):
		t.Fatal("Missing exit notice")
	}
	view, whole, cut, found := registry.Output("s1", pr.ID, len(raw)+1)
	if !found || !view.Truncated || cut || whole != raw {
		t.Errorf("Found %v, tail cut %v, log cut %v, full output matches %v", found, view.Truncated, cut, whole == raw)
	}
	if ev := rec.ofType("proc_start"); len(ev) != 1 || view.Spill == "" || ev[0].Fields["spill"] != view.Spill {
		t.Error("Start event does not identify the saved log")
	}
	select {
	case ev := <-output:
		if ev.Fields["truncated"] != true {
			t.Error("Output event does not flag the shortened line")
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Missing output event")
	}
}

// noticeProc is the one process record a notice entry carries.
func noticeProc(t *testing.T, meta map[string]any) map[string]any {
	t.Helper()
	procs, ok := meta["procs"].([]any)
	if !ok || len(procs) != 1 {
		t.Fatalf("notice procs = %v, want one record", meta["procs"])
	}
	rec, ok := procs[0].(map[string]any)
	if !ok {
		t.Fatalf("notice record = %v", procs[0])
	}
	return rec
}

func TestJoinedNoticesKeepARecordEach(t *testing.T) {
	notice := func(id string) *Steer {
		return &Steer{Text: id, From: sender{Name: "Background process"},
			Meta: procMeta(Process{ID: id, Status: "stopped"})}
	}
	both := joinSteers([]*Steer{notice("p-1"), notice("p-2")})
	if procs, _ := both.Meta["procs"].([]any); len(procs) != 2 {
		t.Errorf("two notices joined carry %v, want two records", both.Meta["procs"])
	}
	mixed := joinSteers([]*Steer{notice("p-1"), {Text: "And this"}})
	if mixed.Meta != nil {
		t.Errorf("a notice joined with a typed message carries %v, want nothing", mixed.Meta)
	}
	report := &Steer{Text: "Done", From: sender{Name: "Reviewer", Session: "s2"},
		Meta: reportMeta("s2", "Reviewer", "Review", "Done")}
	kinds := joinSteers([]*Steer{notice("p-1"), report})
	if p, _ := kinds.Meta["procs"].([]any); len(p) != 1 {
		t.Errorf("a notice joined with a report carries procs %v, want one", kinds.Meta["procs"])
	}
	if r, _ := kinds.Meta["reports"].([]any); len(r) != 1 {
		t.Errorf("a notice joined with a report carries reports %v, want one", kinds.Meta["reports"])
	}
}

// Reading one file in a row, whatever the ranges, earns a note on the fourth
// read, and another call starts the count again.
func TestRereadingAFileIsNoted(t *testing.T) {
	read := func(offset int) llm.ToolCall {
		return llm.ToolCall{Function: llm.FunctionCall{Name: "read",
			Arguments: fmt.Sprintf(`{"path":"src/main.js","offset":%d,"limit":6}`, offset)}}
	}
	var r repeats
	for i := 1; i <= 3; i++ {
		if note := r.see(read(i * 6)); note != "" {
			t.Fatalf("read %d noted %q", i, note)
		}
	}
	if note := r.see(read(24)); !strings.Contains(note, "4 reads of src/main.js") {
		t.Errorf("the fourth read noted %q", note)
	}
	r.see(llm.ToolCall{Function: llm.FunctionCall{Name: "bash", Arguments: `{"command":"ls"}`}})
	if note := r.see(read(30)); note != "" {
		t.Errorf("a read after another call noted %q", note)
	}
}
