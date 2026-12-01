package config

import (
	"errors"
	"fmt"
	"os"
	"slices"
	"strings"
	"sync"
)

// MaxMemoryBytes bounds memory.md, which is sent with every prompt.
const MaxMemoryBytes = 4096

// ErrMemoryChanged refuses a save made against notes that are no longer held.
var ErrMemoryChanged = errors.New("Memory changed since it was opened: reopen Settings and try again")

// memoryMu orders every read and write of memory.md.
var memoryMu sync.Mutex

// Memory returns the saved notes, one per line of memory.md.
func (s *Store) Memory() ([]string, error) {
	memoryMu.Lock()
	defer memoryMu.Unlock()
	return s.readMemory()
}

// Remember appends one note. A note already saved is not repeated.
func (s *Store) Remember(note string) error {
	note = strings.TrimSpace(note)
	if note == "" || strings.ContainsAny(note, "\r\n") {
		return errors.New("A note is one line of text")
	}
	memoryMu.Lock()
	defer memoryMu.Unlock()
	notes, err := s.readMemory()
	if err != nil || slices.Contains(notes, note) {
		return err
	}
	return s.writeMemory(append(notes, note))
}

// Forget removes one note, given as it is saved.
func (s *Store) Forget(note string) error {
	memoryMu.Lock()
	defer memoryMu.Unlock()
	notes, err := s.readMemory()
	if err != nil {
		return err
	}
	i := slices.Index(notes, strings.TrimSpace(note))
	if i < 0 {
		return errors.New("No saved note reads that: give it exactly as saved")
	}
	return s.writeMemory(slices.Delete(notes, i, i+1))
}

// SetMemory replaces the notes, provided they still read as base.
func (s *Store) SetMemory(base, notes []string) ([]string, error) {
	memoryMu.Lock()
	defer memoryMu.Unlock()
	held, err := s.readMemory()
	if err != nil {
		return nil, err
	}
	if !slices.Equal(held, noteLines(strings.Join(base, "\n"))) {
		return nil, ErrMemoryChanged
	}
	if err := s.writeMemory(noteLines(strings.Join(notes, "\n"))); err != nil {
		return nil, err
	}
	return s.readMemory()
}

func (s *Store) readMemory() ([]string, error) {
	raw, err := os.ReadFile(s.paths.Memory)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, fmt.Errorf("Read %s: %w", s.paths.Memory, err)
	}
	if len(raw) > MaxMemoryBytes {
		return nil, fmt.Errorf("%s is over %d bytes: shorten it", s.paths.Memory, MaxMemoryBytes)
	}
	return noteLines(string(raw)), nil
}

func (s *Store) writeMemory(notes []string) error {
	var data string
	if len(notes) > 0 {
		data = strings.Join(notes, "\n") + "\n"
	}
	if len(data) > MaxMemoryBytes {
		return fmt.Errorf("Memory is full at %d bytes: delete a note first", MaxMemoryBytes)
	}
	return WriteAtomic(s.paths.Memory, []byte(data), 0o600)
}

func noteLines(text string) []string {
	var out []string
	for _, line := range strings.Split(text, "\n") {
		if line = strings.TrimSpace(line); line != "" {
			out = append(out, line)
		}
	}
	return out
}
