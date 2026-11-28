package agent

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
	"github.com/jesdga95/quecto-harness/internal/llm"
	"github.com/jesdga95/quecto-harness/internal/prompts"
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
	msgs := h.replay.Body(1)["messages"].([]any)
	last := msgs[len(msgs)-1].(map[string]any)
	if last["role"] != "user" || last["content"] != prompts.Steer("and the tests") {
		t.Fatalf("follow-up after a plain reply = %v", last)
	}
	if len(s.Steers()) > 0 {
		t.Error("the queue still holds the message it delivered")
	}
}

// Work already under way is not thrown away: the batch the model asked for
// runs, and the message lands after it.
func TestSteerWaitsForTheToolBatch(t *testing.T) {
	h := newHarness(t, "stream_two_tools.txt", "stream_plain.txt", "stream_summary.txt")
	h.replay.Delay = 8 * time.Millisecond
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull })
	s := h.session(t)
	const follow = "Also read the readme."
	first := earlierWork + "List the files."
	h.engine.Send(s.ID, first, nil)
	queueDuringTurn(t, h, s, follow)
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	kinds := []string{}
	for _, e := range doc.Entries {
		if e.Kind != "status" {
			kinds = append(kinds, e.Kind)
		}
	}
	if strings.Join(kinds, ",") != "user,assistant,tool,tool,user,assistant" {
		t.Fatalf("entries = %v, want both calls run before the message", kinds)
	}
	for _, e := range doc.Entries {
		if e.Kind == "tool" && strings.HasPrefix(e.Content, "not run") {
			t.Errorf("a call was skipped: %+v", e)
		}
	}

	framed := prompts.Steer(follow)
	rows := h.replay.Body(1)["messages"].([]any)
	if len(rows) != 5 || rows[1].(map[string]any)["role"] != "user" || rows[1].(map[string]any)["content"] != first {
		t.Fatal("the request must contain the original user message and end with the two results")
	}
	for i, id := range []string{"call_0", "call_1"} {
		row := rows[3+i].(map[string]any)
		want := doc.Entries[2+i].Content
		if i == 1 {
			want += "\n\n" + framed
		}
		if row["role"] != "tool" || row["tool_call_id"] != id || row["name"] != "bash" || row["content"] != want {
			t.Fatalf("result %s = %v", id, row)
		}
	}

	if err := h.engine.Compact(s.ID); err != nil {
		t.Fatal(err)
	}
	waitIdle(t, s)
	saved, err := h.store.Load(s.ID)
	if err != nil {
		t.Fatal(err)
	}
	entry := saved.Entries[4]
	if saved.Compactions != 1 || !entry.InContext || entry.Content != follow || entry.Meta["steer"] != true {
		t.Fatal("compaction did not preserve the raw follow-up in the retained tail")
	}
	reopened := fromDoc(saved)
	messages := reopened.contextMessages(config.Agent{}, "", "", brief{}, nil)
	if messages[len(messages)-3].Content != doc.Entries[3].Content ||
		!messages[len(messages)-2].Update || messages[len(messages)-2].Content != framed ||
		strings.Count(messages[1].Content, first) != 1 || strings.Contains(messages[1].Content, follow) {
		t.Fatal("the compacted session lost the request or repeated the retained update")
	}
}

// An update typed while tools run goes with the last result, so the request
// the results go out in ends with them and has no user message after.
func TestAnUpdateAfterToolsGoesWithTheLastResult(t *testing.T) {
	h := newHarness(t, "stream_two_tools.txt", "stream_plain.txt")
	h.replay.Delay = 8 * time.Millisecond
	h.cfg.Update(func(c *config.Config) { c.Mode = config.ModeFull })
	s := h.session(t)
	const follow = "Also read the readme."
	h.engine.Send(s.ID, "List the files.", nil)
	queueDuringTurn(t, h, s, follow)
	waitIdle(t, s)

	rows := h.replay.Body(1)["messages"].([]any)
	last := rows[len(rows)-1].(map[string]any)
	content, _ := last["content"].(string)
	if last["role"] != "tool" || last["tool_call_id"] != "call_1" || !strings.Contains(content, follow) {
		t.Fatalf("the request ends with %v, want the last result carrying the update", last)
	}
}

func TestToolUpdateKeepsMediaInOrder(t *testing.T) {
	image := llm.ImagePart("image/png", []byte("output"))
	attachment := llm.ImagePart("image/png", []byte("input"))
	video := llm.VideoPart("video/mp4", []byte("video"))
	images := map[string]llm.Part{"out": image, "in": attachment, "clip": video}
	s := &Session{Entries: []store.Entry{
		{Kind: "assistant", InContext: true, ToolCalls: []llm.ToolCall{{ID: "last"}}},
		{Kind: "tool", ToolCallID: "last", Content: "result", InContext: true,
			Attachments: []store.Attachment{{Kind: "image", File: "out"}}},
		{Kind: "user", Content: "update", InContext: true, Meta: map[string]any{"steer": true},
			Attachments: []store.Attachment{{Kind: "image", File: "in"}}},
	}}
	messages := func() []llm.Message { return s.contextMessages(config.Agent{}, "", "", brief{}, images)[2:] }
	msgs := messages()
	want := []llm.Part{llm.TextPart("result"), image}
	if len(msgs) != 3 || msgs[0].ToolCallID != "last" || !slices.Equal(msgs[0].Parts, want) ||
		msgs[1].Role != "user" || !msgs[1].Update || msgs[1].Content != prompts.Steer("update") ||
		msgs[2].Role != "user" || !slices.Equal(msgs[2].Parts, []llm.Part{attachment}) {
		t.Fatalf("image placement = %v", msgs)
	}
	s.Entries[2].Attachments = append(s.Entries[2].Attachments, store.Attachment{Kind: "video", File: "clip"})
	s.Entries[2].Meta["mode"] = string(config.WorkPlan)
	msgs = messages()
	if len(msgs) != 3 || !slices.Equal(msgs[0].Parts, want) || msgs[1].Role != "user" || msgs[1].Update ||
		msgs[1].Content != modeRules(config.WorkPlan, brief{})+"\n\n"+prompts.Steer("update") ||
		msgs[2].Role != "user" || !slices.Equal(msgs[2].Parts, []llm.Part{attachment, video}) {
		t.Fatalf("mode change with attachments = %v", msgs)
	}
}

func TestQueuedSendersKeepTheirAttribution(t *testing.T) {
	h := newHarness(t)
	s := h.session(t)
	s.appendEntry(store.Entry{Kind: "assistant", InContext: true, ToolCalls: []llm.ToolCall{{ID: "call"}}})
	s.appendEntry(store.Entry{Kind: "tool", ToolCallID: "call", Content: "result", InContext: true})
	from := sender{Name: "Reviewer", Session: "child"}
	note := store.Attachment{Path: "note.txt", Content: "Text from the file"}
	batch := []Steer{
		{Text: "First", From: from},
		{Text: "Second"},
		{Text: "Third", From: from, Attachments: []store.Attachment{note}},
	}
	for _, m := range batch {
		if err := s.queue(m.From, m.Text, m.Attachments); err != nil {
			t.Fatal(err)
		}
	}
	h.engine.absorbSteer(s)
	doc, err := h.store.Load(s.ID)
	if err != nil {
		t.Fatal(err)
	}
	if len(doc.Entries) != 2+len(batch) {
		t.Fatalf("entries = %d", len(doc.Entries))
	}
	for i, m := range batch {
		entry := doc.Entries[i+2]
		if entry.Content != m.Text || entry.From != m.From.Name || entry.FromSession != m.From.Session ||
			entry.Meta["steer"] != true || !slices.Equal(entry.Attachments, m.Attachments) {
			t.Fatalf("stored entry %d = %+v", i, entry)
		}
	}
	msgs := fromDoc(doc).contextMessages(config.Agent{}, "", "", brief{}, nil)
	want := []string{prompts.Message(from.Name, from.Session, "First"), prompts.Steer("Second"),
		prompts.Message(from.Name, from.Session, "Third")}
	if len(msgs) != 7 || msgs[2].Content != "result" || msgs[6].Role != "user" ||
		msgs[6].Content != prompts.Attachment(note.Path, note.Content) {
		t.Fatalf("mixed batch and attachment = %v", msgs)
	}
	for i, text := range want {
		if m := msgs[3+i]; m.Role != "user" || !m.Update || m.Content != text {
			t.Fatalf("update %d = %+v", i, m)
		}
	}
}

func TestCompactionCarriesOpenRequestAndUpdates(t *testing.T) {
	entries := []store.Entry{
		{Kind: "user", Seq: 1, Content: "Older request"},
		{Kind: "user", Seq: 2, Content: "Open request"},
		{Kind: "user", Seq: 3, Content: "Extra detail", Meta: map[string]any{"steer": true}},
		{Kind: "user", Seq: 4, From: "Worker", Content: "Done", Meta: map[string]any{"steer": true}},
		{Kind: "user", Seq: 5, Content: "Continue the plan", Meta: map[string]any{"continue": true}},
	}
	human := "Open request\n\n" + prompts.Steer("Extra detail")
	if got := recentRequest(entries, 0, false, false); got != human+"\n\n"+prompts.Message("Worker", "", "Done") {
		t.Fatalf("whole turn = %q", got)
	}
	if got := recentRequest(entries, 4, true, false); got != human {
		t.Fatalf("before the retained tail = %q", got)
	}
	entries[1].Meta = map[string]any{"kickoff": true}
	if got := recentRequest(entries, 4, true, true); got != prompts.Steer("Extra detail") {
		t.Fatalf("updates beside the carried plan = %q", got)
	}
	if got := recentRequest(entries, 4, true, false); got != human {
		t.Fatalf("request without a carried plan = %q", got)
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
	from := sender{Name: "Worker", Session: "child"}
	if sent, err := h.engine.deliverFrom(s, from, "Work finished", nil); err != nil || !sent.Queued {
		t.Fatalf("second sender = %+v, %v", sent, err)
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
	// No browser drew these for itself, so the harness has to, one per sender.
	ev := h.rec.ofType("message")
	if len(ev) != 2 || ev[0].Fields["steer"] != false || ev[1].Fields["steer"] != false {
		t.Errorf("message events = %v, want one per sender on the stream as a new turn", ev)
	}
	entries := doc.Entries[len(doc.Entries)-3:]
	if entries[0].Content != "never mind, what is here" || entries[1].FromSession != from.Session ||
		entries[1].Content != "Work finished" || entries[0].Meta["steer"] == true || entries[1].Meta["steer"] == true {
		t.Fatalf("messages after stop = %+v", entries)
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
	if err := h.engine.EditSteer(s.ID, sent.Steers[0].ID, "uno"); err != nil {
		t.Fatal(err)
	}
	if _, err := h.engine.DeleteSteer(s.ID, sent.Steers[1].ID); err != nil {
		t.Fatal(err)
	}
	if _, err := h.engine.DeleteSteer(s.ID, sent.Steers[1].ID); err != ErrSteerGone {
		t.Errorf("second delete = %v, want ErrSteerGone", err)
	}
	if err := h.engine.EditSteer(s.ID, sent.Steers[0].ID, " "); err != ErrEmptyText {
		t.Errorf("empty edit = %v, want ErrEmptyText", err)
	}
	waitIdle(t, s)

	doc, _, _, _ := s.Snapshot()
	if doc.Entries[2].Content != "uno" {
		t.Errorf("third entry = %q, want the edited message alone", doc.Entries[2].Content)
	}
	if err := h.engine.EditSteer(s.ID, sent.Steers[0].ID, "late"); err != ErrSteerGone {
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

// A turn started off the queue answers every message it started with, so the
// request a compaction carries holds each of them with its sender.
func TestATurnStartedOffTheQueueKeepsEveryMessage(t *testing.T) {
	h := newHarness(t, "stream_plain.txt", "stream_title.txt")
	s := h.session(t)
	from := sender{Name: "Worker", Session: "child"}
	s.mu.Lock()
	s.steers = []*Steer{{ID: "q1", Text: "From the worker", From: from}, {ID: "q2", Text: "From the person"}}
	s.mu.Unlock()
	h.engine.flushSteer(s)
	waitIdle(t, s)
	h.engine.wg.Wait()
	doc, _, _, _ := s.Snapshot()
	want := prompts.Message(from.Name, from.Session, "From the worker") + "\n\nFrom the person"
	if got := recentRequest(doc.Entries, 0, false, false); got != want {
		t.Errorf("request = %q, want %q", got, want)
	}
}
