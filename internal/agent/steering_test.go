package agent

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/store"
)

// queueDuringTurn sends a message while the model is answering, which is where
// a message typed mid-turn lands. The replay server is slowed so the stream is
// still open when it arrives.
func queueDuringTurn(t *testing.T, h *harness, s *Session, text string, files ...string) Sent {
	t.Helper()
	waitForState(t, s, StateStreaming)
	sent, err := h.engine.Send(s.ID, text, files)
	if err != nil {
		t.Fatal(err)
	}
	if !sent.Queued {
		t.Fatalf("%q started a turn of its own", text)
	}
	return sent
}

// waitForEntry blocks until the transcript holds an entry with the text, which
// is how a test waits for a queued message to be picked up.
func waitForEntry(t *testing.T, s *Session, text string) {
	t.Helper()
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) {
		doc, _, _, _ := s.Snapshot()
		for _, e := range doc.Entries {
			if e.Content == text {
				return
			}
		}
		time.Sleep(2 * time.Millisecond)
	}
	t.Fatalf("no entry reading %q", text)
}

// The reply the model was writing finishes, and the message it was typed
// against becomes the next thing the model reads.
func TestSteerBecomesTheNextTurn(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	s := h.session(t)
	h.engine.Send(s.ID, "what is here", nil)
	queueDuringTurn(t, h, s, "and the tests")
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	kinds := []string{}
	for _, e := range doc.Entries {
		kinds = append(kinds, e.Kind)
	}
	if strings.Join(kinds, ",") != "user,assistant,user,assistant" {
		t.Fatalf("entries = %v, want the message picked up as a second turn", kinds)
	}
	if doc.Entries[2].Content != "and the tests" || !doc.Entries[2].InContext {
		t.Errorf("third entry = %+v, want the queued message in context", doc.Entries[2])
	}
	if h.replay.Count() != 2 {
		t.Errorf("requests = %d, want the turn to have carried on", h.replay.Count())
	}
	if len(s.Steers()) > 0 {
		t.Error("the queue still holds the message it delivered")
	}
}

// Work already under way is not thrown away: the batch the model asked for
// runs, and the message lands after it.
func TestSteerWaitsForTheToolBatch(t *testing.T) {
	h := newHarness(t, "stream_two_tools.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull })
	s := h.session(t)
	h.engine.Send(s.ID, "list", nil)
	queueDuringTurn(t, h, s, "read the readme instead")
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	kinds := []string{}
	for _, e := range doc.Entries {
		kinds = append(kinds, e.Kind)
	}
	if strings.Join(kinds, ",") != "user,assistant,tool,tool,user,assistant" {
		t.Fatalf("entries = %v, want both calls run before the message", kinds)
	}
	for _, e := range doc.Entries {
		if e.Kind == "tool" && strings.HasPrefix(e.Content, "not run") {
			t.Errorf("a call was skipped: %+v", e)
		}
	}

	// The request that follows answers every call and carries the message.
	body := h.replay.Body(1)
	msgs, _ := body["messages"].([]any)
	tools, users := 0, 0
	for _, m := range msgs {
		row, _ := m.(map[string]any)
		switch row["role"] {
		case "tool":
			tools++
		case "user":
			users++
		}
	}
	if tools != 2 || users != 2 {
		t.Errorf("tool messages = %d, user messages = %d, want two of each", tools, users)
	}
}

// Two messages typed against one turn wait as two and arrive as one, a line each.
func TestSteersJoin(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	s := h.session(t)
	h.engine.Send(s.ID, "what is here", nil)
	queueDuringTurn(t, h, s, "one")
	sent := queueDuringTurn(t, h, s, "two")
	if len(sent.Steers) != 2 || sent.Steers[0].Text != "one" || sent.Steers[1].Text != "two" {
		t.Fatalf("queue = %+v, want the two kept apart", sent.Steers)
	}
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	if doc.Entries[2].Content != "one\ntwo" {
		t.Errorf("third entry = %q, want one message", doc.Entries[2].Content)
	}
	// The browser is told the message joined the turn rather than started one.
	if ev := h.rec.ofType("message"); len(ev) != 1 || ev[0].Fields["steer"] != true {
		t.Errorf("message events = %v, want one marked as steered", ev)
	}
}

// A stop ends the turn without picking the message up, so it is sent as an
// ordinary one.
func TestStopDeliversTheQueue(t *testing.T) {
	h := newHarness(t, "stream_sleep.txt", "stream_plain.txt")
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist })
	h.cfg.AddAllow(h.project, "sleep")
	s := h.session(t)
	h.engine.Send(s.ID, "sleep", nil)

	waitForState(t, s, StateExecuting)
	sent, err := h.engine.Send(s.ID, "never mind, what is here", nil)
	if err != nil || !sent.Queued {
		t.Fatalf("send during a command = %+v %v, want it queued", sent, err)
	}
	h.engine.Stop(s.ID)

	waitForEntry(t, s, "never mind, what is here")
	waitIdle(t, s)
	doc, _, _, _ := s.Snapshot()
	last := doc.Entries[len(doc.Entries)-1]
	if last.Kind != "assistant" {
		t.Errorf("last entry = %+v, want the reply to the delivered message", last)
	}
	if len(s.Steers()) > 0 {
		t.Error("the queue still holds the message the stop delivered")
	}
	// No browser drew this one for itself, so the harness has to.
	if ev := h.rec.ofType("message"); len(ev) != 1 || ev[0].Fields["steer"] != false {
		t.Errorf("message events = %v, want the delivered message on the stream as a new turn", ev)
	}
}

// Files queued with a message reach the prompt with it.
func TestSteerCarriesItsAttachment(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	s := h.session(t)
	h.engine.Send(s.ID, "what is here", nil)
	queueDuringTurn(t, h, s, "read this", filepath.Join(h.project, "file.txt"))
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	if len(doc.Entries[2].Attachments) != 1 {
		t.Fatalf("third entry = %+v, want the file queued with it", doc.Entries[2])
	}
	body := h.replay.Body(1)
	msgs, _ := body["messages"].([]any)
	last, _ := msgs[len(msgs)-1].(map[string]any)
	content, _ := last["content"].(string)
	if !strings.Contains(content, "one\ntwo") {
		t.Errorf("the last message = %q, want the file inlined into it", content)
	}
}

// A set of files that would take the joined message over the cap is refused
// whole, so the queue keeps what was already typed.
func TestSteerOverTheAttachmentCapIsRefused(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	s := h.session(t)
	h.engine.Send(s.ID, "what is here", nil)

	path := filepath.Join(h.project, "file.txt")
	queueDuringTurn(t, h, s, "these", path, path, path)
	if _, err := h.engine.Send(s.ID, "and these", []string{path, path, path}); err == nil {
		t.Fatal("six files were accepted into one message")
	}
	held := s.Steers()
	if len(held) != 1 || held[0].Text != "these" || len(held[0].Attachments) != 3 {
		t.Errorf("queue = %+v, want what was typed before the refusal", held)
	}
	waitIdle(t, s)
}

// The queue is not part of the document, so a message waiting on a turn that
// the process lost is not left in the transcript as one that was sent.
func TestSteerIsNotStored(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	s := h.session(t)
	h.engine.Send(s.ID, "what is here", nil)
	queueDuringTurn(t, h, s, "and the tests")

	doc, err := h.store.Load(s.ID)
	if err != nil {
		t.Fatal(err)
	}
	for _, e := range doc.Entries {
		if e.Content == "and the tests" {
			t.Fatal("a queued message was written to the session document")
		}
	}
	waitIdle(t, s)
}

// A queued message can be reworded or withdrawn until the turn picks it up.
func TestSteerEditAndDelete(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	s := h.session(t)
	h.engine.Send(s.ID, "what is here", nil)
	queueDuringTurn(t, h, s, "one")
	sent := queueDuringTurn(t, h, s, "two")
	if len(sent.Steers) != 2 {
		t.Fatalf("queue = %+v, want two", sent.Steers)
	}
	replacement := "uno"
	if err := h.engine.EditSteer(s.ID, sent.Steers[0].ID, "", &replacement); err != nil {
		t.Fatal(err)
	}
	if _, err := h.engine.DeleteSteer(s.ID, sent.Steers[1].ID); err != nil {
		t.Fatal(err)
	}
	if _, err := h.engine.DeleteSteer(s.ID, sent.Steers[1].ID); err != ErrSteerGone {
		t.Errorf("second delete = %v, want ErrSteerGone", err)
	}
	empty := " "
	if err := h.engine.EditSteer(s.ID, sent.Steers[0].ID, "", &empty); err != ErrEmptyText {
		t.Errorf("empty edit = %v, want ErrEmptyText", err)
	}
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	if doc.Entries[2].Content != "uno" {
		t.Errorf("third entry = %q, want the edited message alone", doc.Entries[2].Content)
	}
	late := "late"
	if err := h.engine.EditSteer(s.ID, sent.Steers[0].ID, "", &late); err != ErrSteerGone {
		t.Errorf("edit after pickup = %v, want ErrSteerGone", err)
	}
}

// waitForDelta blocks until some of the reply has streamed, so a cut has
// something to keep.
func waitForDelta(t *testing.T, h *harness) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		if len(h.rec.ofType("delta")) > 0 {
			return
		}
		time.Sleep(2 * time.Millisecond)
	}
	t.Fatal("the reply never started streaming")
}

// Send now cuts the reply being written, keeps what was written and delivers
// that message ahead of the rest of the queue.
func TestSendNowCutsTheReply(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt", "stream_plain.txt")
	h.replay.Delay = 40 * time.Millisecond
	s := h.session(t)
	h.engine.Send(s.ID, "what is here", nil)
	queueDuringTurn(t, h, s, "later")
	sent := queueDuringTurn(t, h, s, "now")
	waitForDelta(t, h)
	cut, err := h.engine.SendNow(s.ID, sent.Steers[1].ID)
	if err != nil || !cut {
		t.Fatalf("SendNow = %v, %v, want a reply cut", cut, err)
	}
	waitForEntry(t, s, "now")
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	order := []string{}
	for _, e := range doc.Entries {
		if e.Kind == "user" {
			order = append(order, e.Content)
		}
	}
	if strings.Join(order, "|") != "what is here|now|later" {
		t.Errorf("user messages = %v, want the chosen one first and the other after", order)
	}
	first := doc.Entries[1]
	if first.Kind != "assistant" || first.Meta["interrupted"] != true {
		t.Errorf("second entry = %+v, want the cut reply kept", first)
	}
}

// A command that is running is not interrupted: the message stays queued.
func TestSendNowLeavesACommandRunning(t *testing.T) {
	h := newHarness(t, "stream_sleep.txt", "stream_plain.txt")
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeAllowlist })
	h.cfg.AddAllow(h.project, "sleep")
	s := h.session(t)
	h.engine.Send(s.ID, "sleep", nil)
	waitForState(t, s, StateExecuting)
	sent, err := h.engine.Send(s.ID, "after", nil)
	if err != nil || !sent.Queued {
		t.Fatalf("send during a command = %+v %v", sent, err)
	}
	cut, err := h.engine.SendNow(s.ID, sent.Steers[0].ID)
	if err != nil || cut {
		t.Fatalf("SendNow during a command = %v, %v, want nothing cut", cut, err)
	}
	time.Sleep(100 * time.Millisecond)
	if s.State() != StateExecuting || len(s.Steers()) != 1 {
		t.Errorf("state = %v, queue = %d, want the command running and the message still queued",
			s.State(), len(s.Steers()))
	}
	h.engine.Stop(s.ID)
	waitIdle(t, s)
}

// A message taken off the queue takes the stored copies of its files with it,
// since nothing else refers to them.
func TestDeletingAQueuedMessageRemovesItsFiles(t *testing.T) {
	h := newHarness(t)
	s := h.session(t)
	id, _, err := h.engine.files.PutBytes(onePixelPNG())
	if err != nil {
		t.Fatal(err)
	}
	s.mu.Lock()
	s.steers = []*Steer{{ID: "q1", Text: "look", Attachments: []store.Attachment{{Kind: "image", File: id}}}}
	s.mu.Unlock()
	if _, err := h.engine.DeleteSteer(s.ID, "q1"); err != nil {
		t.Fatal(err)
	}
	if _, err := h.engine.files.Read(id); err == nil {
		t.Error("the file of a deleted queued message is still stored")
	}
}

// A queued message leaves the queue when it is deleted even if one of its
// files cannot be deleted. That file is set aside for the next start, and the
// delete answers with a notice naming it.
func TestDeletingAQueuedMessageSetsAsideAFileThatStays(t *testing.T) {
	h := newHarness(t)
	s := h.session(t)
	var ids []string
	var attached []store.Attachment
	for range 2 {
		id, _, err := h.engine.files.PutBytes(onePixelPNG())
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, id)
		attached = append(attached, store.Attachment{Kind: "image", File: id})
	}
	// A folder with something in it under the second file's name cannot be
	// deleted, and can still be renamed.
	second, err := h.engine.files.Path(ids[1])
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(second); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(second, "kept"), 0o700); err != nil {
		t.Fatal(err)
	}
	s.mu.Lock()
	s.steers = []*Steer{{ID: "q1", Text: "look", Attachments: attached}}
	s.mu.Unlock()
	notice, err := h.engine.DeleteSteer(s.ID, "q1")
	if err != nil {
		t.Fatal(err)
	}
	if got := s.Steers(); len(got) != 0 {
		t.Errorf("queue after the delete = %+v, want it empty", got)
	}
	if _, err := h.engine.files.Read(ids[0]); err == nil {
		t.Error("the first file is still stored")
	}
	if _, err := os.Stat(second + ".removing"); err != nil {
		t.Errorf("the second file was not set aside: %v", err)
	}
	if !strings.Contains(notice, second+".removing") {
		t.Errorf("notice = %q, want it to name the file set aside", notice)
	}
	// The notice goes to whoever deleted the message, and the turn's state
	// is left alone.
	if got := h.rec.ofType("error"); len(got) != 0 {
		t.Errorf("error events = %v, want none", got)
	}
}

// A flush from a turn that ended leaves alone the queue of a turn that has
// started since, so each message keeps its own id.
func TestAFlushLeavesTheQueueOfANewTurn(t *testing.T) {
	h := newHarness(t)
	s := h.session(t)
	s.mu.Lock()
	s.state = StateStreaming
	s.steers = []*Steer{{ID: "q1", Text: "one"}, {ID: "q2", Text: "two"}}
	s.mu.Unlock()
	h.engine.flushSteer(s)
	if got := s.Steers(); len(got) != 2 || got[0].ID != "q1" || got[1].ID != "q2" {
		t.Errorf("queue after the flush = %+v, want both messages as they were", got)
	}
	s.mu.Lock()
	s.state, s.steers = StateIdle, nil
	s.mu.Unlock()
}

func TestSteerEditOutlivesTurn(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	release := h.replay.hold(h.agent.Model)
	defer release()
	s := h.session(t)
	h.engine.Send(s.ID, "start", nil)
	sent := queueDuringTurn(t, h, s, "original", filepath.Join(h.project, "file.txt"))
	id := sent.Steers[0].ID
	text, token, err := h.engine.HoldSteer(s.ID, id, "")
	if err != nil || text != "original" || token == "" {
		t.Fatalf("HoldSteer = %q, %q, %v", text, token, err)
	}
	if cut, err := h.engine.SendNow(s.ID, id); cut || err != ErrSteerHeld {
		t.Fatalf("SendNow = %v, %v, want ErrSteerHeld without a cut", cut, err)
	}
	release()
	waitIdle(t, s)
	if got := s.Steers(); len(got) != 1 || !got[0].Editing() {
		t.Fatalf("idle queue = %+v, want the reserved message", got)
	}
	text = "edited"
	if err := h.engine.EditSteer(s.ID, id, token, &text); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	doc, _, _, _ := s.Snapshot()
	var edits int
	for _, entry := range doc.Entries {
		switch entry.Content {
		case "original":
			t.Fatal("the original reached the transcript")
		case text:
			edits++
			if len(entry.Attachments) != 1 || entry.Attachments[0] != sent.Steers[0].Attachments[0] {
				t.Fatalf("attachments = %+v", entry.Attachments)
			}
		}
	}
	if edits != 1 || h.replay.Count() != 2 {
		t.Fatalf("edited entries = %d, requests = %d", edits, h.replay.Count())
	}
	if err := h.engine.EditSteer(s.ID, id, token, &text); err != ErrSteerGone {
		t.Errorf("repeated save = %v, want ErrSteerGone", err)
	}
}

func TestIdleSteerEditExpires(t *testing.T) {
	h := newHarness(t, "stream_plain.txt")
	s := h.session(t)
	s.steers = []*Steer{{ID: "q1", Text: "original"}}
	_, token, err := h.engine.HoldSteer(s.ID, "q1", "")
	if err != nil {
		t.Fatal(err)
	}
	if _, renewed, err := h.engine.HoldSteer(s.ID, "q1", token); err != nil || renewed != token {
		t.Fatalf("renew = %q, %v", renewed, err)
	}
	s.mu.Lock()
	s.steers[0].editTimer.Reset(time.Millisecond)
	s.mu.Unlock()
	waitForEntry(t, s, "original")
	waitIdle(t, s)
	if len(s.Steers()) != 0 || h.replay.Count() != 1 {
		t.Errorf("queue = %+v, requests = %d", s.Steers(), h.replay.Count())
	}
}

func TestFlushSteersAroundAnEdit(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_plain.txt")
	s := h.session(t)
	s.steers = []*Steer{{ID: "q1", Text: "one"}, {ID: "q2", Text: "two"}, {ID: "q3", Text: "three"}}
	_, token, err := h.engine.HoldSteer(s.ID, "q2", "")
	if err != nil {
		t.Fatal(err)
	}
	if h.engine.absorb(s, "q2") {
		t.Fatal("targeted absorption took the reserved message")
	}
	h.engine.flushSteer(s)
	waitIdle(t, s)
	waitForEntry(t, s, "one\nthree")
	if got := s.Steers(); len(got) != 1 || got[0].ID != "q2" || !got[0].Editing() {
		t.Fatalf("remaining queue = %+v", got)
	}
	events := h.rec.ofType("queued")
	rows := events[len(events)-1].Fields["steers"].([]map[string]any)
	if len(rows) != 1 || rows[0]["id"] != "q2" || rows[0]["editing"] != true {
		t.Fatalf("queue event after flush = %v", rows)
	}
	if err := h.engine.EditSteer(s.ID, "q2", token, nil); err != nil {
		t.Fatal(err)
	}
	waitForEntry(t, s, "two")
	waitIdle(t, s)
}

func TestReserveAfterSendNow(t *testing.T) {
	h := newHarness(t, "stream_hold_usage.txt", "stream_plain.txt")
	s := h.session(t)
	h.engine.Send(s.ID, "start", nil)
	waitPaused(t, h)
	sent := queueDuringTurn(t, h, s, "original")
	id := sent.Steers[0].ID

	// Keep the stream open until the edit has acquired the message.
	s.mu.Lock()
	cut := s.cutStream
	s.cutStream = func() {}
	s.mu.Unlock()
	if accepted, err := h.engine.SendNow(s.ID, id); !accepted || err != nil {
		t.Fatalf("SendNow = %v, %v", accepted, err)
	}
	_, token, err := h.engine.HoldSteer(s.ID, id, "")
	if err != nil {
		t.Fatal(err)
	}
	cut()
	waitIdle(t, s)
	if h.replay.Count() != 1 {
		t.Fatalf("requests after the cut = %d, want one", h.replay.Count())
	}
	text := "edited"
	if err := h.engine.EditSteer(s.ID, id, token, &text); err != nil {
		t.Fatal(err)
	}
	waitForEntry(t, s, text)
	waitIdle(t, s)
}

func TestDeleteSessionWithReservedSteer(t *testing.T) {
	h := newHarness(t)
	s := h.session(t)
	file, _, err := h.engine.files.PutBytes(onePixelPNG())
	if err != nil {
		t.Fatal(err)
	}
	s.steers = []*Steer{{ID: "q1", Attachments: []store.Attachment{{File: file}}}}
	if _, _, err := h.engine.HoldSteer(s.ID, "q1", ""); err != nil {
		t.Fatal(err)
	}
	if err := h.engine.Delete(s.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := h.engine.files.Read(file); !os.IsNotExist(err) {
		t.Errorf("reading deleted attachment = %v, want a missing file", err)
	}
}
