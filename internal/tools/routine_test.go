package tools

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/jesdga95/quecto-harness/internal/config"
)

func TestRoutineFileScopeAndRedirectedSessions(t *testing.T) {
	root := t.TempDir()
	state := t.TempDir()
	records := filepath.Join(root, "records")
	if err := os.Mkdir(records, 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(records, filepath.Join(state, "sessions")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(records, "transcript.json"), []byte("Private transcript"), 0600); err != nil {
		t.Fatal(err)
	}
	external := t.TempDir()
	if err := os.Symlink(external, filepath.Join(root, "linked")); err != nil {
		t.Fatal(err)
	}
	runner, err := NewRunner(root, config.Defaults())
	if err != nil {
		t.Fatal(err)
	}
	runner.ProjectWritesOnly = true
	runner.HideState(config.DiscoverPathsIn(state))
	ctx := context.Background()
	result, err := runner.Find(ctx, json.RawMessage(`{"text":"Private transcript"}`))
	if err != nil || strings.Contains(result.Output, "transcript.json") {
		t.Fatalf("Grep reached the session folder: %q, %v", result.Output, err)
	}
	for _, name := range []string{"records/transcript.json", filepath.Join(state, "sessions", "transcript.json")} {
		arg, _ := json.Marshal(ReadFileArgs{Path: name})
		if _, err := runner.ReadFile(ctx, arg); err == nil {
			t.Errorf("Read reached %s", name)
		}
		if _, err := runner.ReadImage(ctx, arg); err == nil {
			t.Errorf("Read image reached %s", name)
		}
	}
	for _, path := range []string{"linked/new.txt", "records/new.json", filepath.Join(external, "outside.txt")} {
		arg, _ := json.Marshal(WriteFileArgs{Path: path, Content: "Changed"})
		if _, err := runner.WriteFile(ctx, arg); err == nil {
			t.Errorf("Write reached %s", path)
		}
	}
	if err := os.WriteFile(filepath.Join(external, "note.txt"), []byte("Before"), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := runner.ReplaceInFile(ctx, json.RawMessage(`{"path":"linked/note.txt","old_string":"Before","new_string":"After"}`)); err == nil {
		t.Fatal("Edit reached outside the project")
	}
	if _, err := runner.WriteFile(ctx, json.RawMessage(`{"path":"out/allowed.txt","content":"Saved"}`)); err != nil {
		t.Fatal(err)
	}
}
