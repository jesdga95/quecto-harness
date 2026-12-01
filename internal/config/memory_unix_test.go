//go:build unix

package config

import (
	"errors"
	"os"
	"path/filepath"
	"syscall"
	"testing"
)

// A pipe at memory.md is refused without being opened, which would wait for
// a writer.
func TestMemoryIsNotReadFromAPipe(t *testing.T) {
	s := &Store{paths: DiscoverPathsIn(t.TempDir())}
	if err := os.MkdirAll(filepath.Dir(s.paths.Memory), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := syscall.Mkfifo(s.paths.Memory, 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Memory(); !errors.Is(err, ErrMemoryNotFile) {
		t.Fatalf("a pipe read as %v", err)
	}
}
