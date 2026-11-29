package server

import (
	"encoding/json"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
)

func TestMoveSession(t *testing.T) {
	f := newFixture(t)
	id := f.newSession(t)
	path := "/api/sessions/" + id + "/move"
	move := func(project string, status int) {
		t.Helper()
		w := f.do(t, "POST", path, map[string]string{"project": project})
		if w.Code != status {
			t.Fatalf("Move to %s: %d %s", project, w.Code, w.Body)
		}
	}
	unauthorized := httptest.NewRecorder()
	f.handler.ServeHTTP(unauthorized, newRequest("POST", path, nil))
	if unauthorized.Code != 401 {
		t.Fatalf("Unauthenticated move = %d", unauthorized.Code)
	}
	dest, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	move(f.project, 409)
	move(dest, 409)
	if _, err := f.cfg.AddProject(dest); err != nil {
		t.Fatal(err)
	}
	move(dest, 200)
	s, err := f.engine.Get(id)
	if err != nil {
		t.Fatal(err)
	}
	doc, _, _, _ := s.Snapshot()
	if doc.Project != dest || len(doc.Entries) != 1 || doc.Entries[0].Kind != "moved" {
		t.Fatalf("Moved conversation = %+v", doc)
	}
	_, stop, frames := f.hub.Subscribe(id, 0)
	stop()
	moved := 0
	for _, fr := range frames {
		if fr.Type == "moved" {
			moved++
		}
	}
	if moved != 1 {
		t.Fatalf("Move events = %d", moved)
	}
	f.block(t)
	if _, err := f.engine.Send(id, "Wait for a reply", nil); err != nil {
		t.Fatal(err)
	}
	move(f.project, 409)
}

func TestMoveSessionConfirmsTheFilesToCopy(t *testing.T) {
	f := newFixture(t)
	f.engine.SetScratchRoot(filepath.Join(t.TempDir(), "scratch-workspaces"))
	s, err := f.engine.CreateScratch()
	if err != nil {
		t.Fatal(err)
	}
	from, _ := s.Where()
	write := func(dir, name string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(dir, name), []byte(name), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write(from, "notes.txt")
	write(from, "existing.txt")
	write(f.project, "existing.txt")
	move := func(token string) (int, string) {
		t.Helper()
		w := f.do(t, "POST", "/api/sessions/"+s.ID+"/move", map[string]string{"project": f.project, "token": token})
		if w.Code != 200 {
			t.Fatalf("Move = %d %s", w.Code, w.Body)
		}
		var result struct {
			Confirm *struct {
				Files int
				Token string
			}
		}
		if err := json.Unmarshal(w.Body.Bytes(), &result); err != nil {
			t.Fatal(err)
		}
		if result.Confirm == nil {
			return 0, ""
		}
		return result.Confirm.Files, result.Confirm.Token
	}
	n, token := move("")
	if n != 1 || token == "" {
		t.Fatalf("First preview = %d, %q", n, token)
	}
	write(from, "draft.txt")
	n, renewed := move(token)
	if n != 2 || renewed == token {
		t.Fatalf("Changed preview = %d, %q", n, renewed)
	}
	if _, err := os.Stat(filepath.Join(f.project, "notes.txt")); !os.IsNotExist(err) {
		t.Fatalf("File before confirmation: %v", err)
	}
	if n, _ := move(renewed); n != 0 {
		t.Fatalf("Confirmed move requested %d files", n)
	}
	doc, _, _, _ := s.Snapshot()
	if doc.Scratch || doc.Project != f.project || doc.Carried == nil || doc.Carried.Copied != 2 || doc.Carried.There != 1 || len(doc.Entries) != 1 || doc.Entries[0].Kind != "moved" {
		t.Fatalf("Moved session = %+v", doc)
	}
	for _, name := range []string{"notes.txt", "draft.txt"} {
		if data, err := os.ReadFile(filepath.Join(f.project, name)); err != nil || string(data) != name {
			t.Fatalf("%s = %q, %v", name, data, err)
		}
	}
}

func TestMoveSessionWithMissingScratch(t *testing.T) {
	f := newFixture(t)
	f.engine.SetScratchRoot(filepath.Join(t.TempDir(), "scratch-workspaces"))
	s, err := f.engine.CreateScratch()
	if err != nil {
		t.Fatal(err)
	}
	from, _ := s.Where()
	if err := os.Remove(from); err != nil {
		t.Fatal(err)
	}
	w := f.do(t, "POST", "/api/sessions/"+s.ID+"/move", map[string]string{"project": f.project})
	doc, _, _, _ := s.Snapshot()
	if w.Code != 200 || doc.Project != f.project || doc.Carried == nil || !doc.Carried.Gone {
		t.Fatalf("Move with missing folder = %d, %+v", w.Code, doc.Carried)
	}
}
