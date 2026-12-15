package config

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func TestMemory(t *testing.T) {
	s := &Store{paths: DiscoverPathsIn(t.TempDir())}
	if notes, err := s.Memory(); err != nil || len(notes) != 0 {
		t.Fatalf("empty = %q, %v", notes, err)
	}
	for _, n := range []string{" one ", "two", "one"} {
		if err := s.Remember(n); err != nil {
			t.Fatal(err)
		}
	}
	notes, _ := s.Memory()
	if !slices.Equal(notes, []string{"one", "two"}) {
		t.Fatalf("notes = %q", notes)
	}
	if err := s.Forget("nothing like it"); err == nil {
		t.Fatal("forgot a note that was never saved")
	}
	if err := s.Forget(" two "); err != nil {
		t.Fatal(err)
	}
	if left, _ := s.Memory(); !slices.Equal(left, []string{"one"}) {
		t.Fatalf("after forgetting = %q", left)
	}
	if err := s.Remember("two"); err != nil {
		t.Fatal(err)
	}
	if err := s.Remember("a\nb"); err == nil {
		t.Fatal("saved two lines as one note")
	}
	if err := s.Remember(strings.Repeat("x", MaxMemoryBytes)); err == nil {
		t.Fatal("saved past the limit")
	}
	if _, err := s.SetMemory([]string{"one"}, nil); !errors.Is(err, ErrMemoryChanged) {
		t.Fatalf("stale save = %v", err)
	}
	if got, err := s.SetMemory(notes, []string{"two", " "}); err != nil || !slices.Equal(got, []string{"two"}) {
		t.Fatalf("save = %q, %v", got, err)
	}
}

// A memory.md past the limit, or one that is not a file, reads as an error,
// and ReplaceMemory writes over it. One that reads again is not replaced.
func TestReplaceMemory(t *testing.T) {
	s := &Store{paths: DiscoverPathsIn(t.TempDir())}
	if err := os.MkdirAll(filepath.Dir(s.paths.Memory), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(s.paths.Memory, []byte(strings.Repeat("x", MaxMemoryBytes+1)), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Memory(); err == nil {
		t.Fatal("a file past the limit was read")
	}
	if _, err := s.SetMemory(nil, []string{"one"}); err == nil {
		t.Fatal("an ordinary save wrote over a file it could not read")
	}
	if got, err := s.ReplaceMemory([]string{"one", " "}); err != nil || !slices.Equal(got, []string{"one"}) {
		t.Fatalf("replace = %q, %v", got, err)
	}
	if _, err := s.ReplaceMemory([]string{"two"}); !errors.Is(err, ErrMemoryChanged) {
		t.Fatalf("a readable file was replaced: %v", err)
	}
	if err := os.Remove(s.paths.Memory); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(s.paths.Memory, 0o700); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Memory(); !errors.Is(err, ErrMemoryNotFile) {
		t.Fatalf("a directory read as %v", err)
	}
	if _, err := s.ReplaceMemory([]string{"one"}); !errors.Is(err, ErrMemoryNotFile) {
		t.Fatalf("a directory was replaced: %v", err)
	}
	if err := os.Remove(s.paths.Memory); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(s.paths.Memory, []byte("one\n\xff\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Memory(); err == nil {
		t.Fatal("bytes that are not UTF-8 were read as notes")
	}
	if got, err := s.ReplaceMemory([]string{"two"}); err != nil || !slices.Equal(got, []string{"two"}) {
		t.Fatalf("replace = %q, %v", got, err)
	}
}

func TestReplaceNote(t *testing.T) {
	base := []string{"First", "Old note", "Last"}
	for _, tc := range []struct {
		name, old, note string
		want            []string
	}{
		{"exact", " Old note ", " New note ", []string{"First", "New note", "Last"}},
		{"same", "Old note", "Old note", base},
		{"already saved", "Old note", "Last", []string{"First", "Last"}},
		{"missing", "Old", "New note", nil},
		{"different case", "old note", "New note", nil},
		{"empty", "Old note", " ", nil},
		{"multiline", "Old note", "Two\nlines", nil},
		{"over limit", "Old note", strings.Repeat("x", MaxMemoryBytes), nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s := &Store{paths: DiscoverPathsIn(t.TempDir())}
			if _, err := s.SetMemory(nil, base); err != nil {
				t.Fatal(err)
			}
			err := s.ReplaceNote(tc.old, tc.note)
			want := tc.want
			if want == nil {
				if err == nil {
					t.Fatal("accepted an invalid replacement")
				}
				want = base
			} else if err != nil {
				t.Fatal(err)
			}
			if got, err := s.Memory(); err != nil || !slices.Equal(got, want) {
				t.Fatalf("notes = %q, %v, want %q", got, err, want)
			}
		})
	}
}
