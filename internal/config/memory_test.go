package config

import (
	"errors"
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
