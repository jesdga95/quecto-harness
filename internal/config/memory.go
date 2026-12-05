package config

import (
	"errors"
	"fmt"
	"io"
	"os"
	"slices"
	"strings"
	"sync"
	"unicode/utf8"
)

// MaxMemoryBytes bounds memory.md, which is sent with every prompt.
const MaxMemoryBytes = 4096

// ErrMemoryChanged refuses a save made against notes that are no longer held.
var ErrMemoryChanged = errors.New("Memory changed since it was opened: reopen Settings and try again")

// ErrMemoryNotFile is a memory.md that is not a regular file. Saving cannot
// replace it without losing what it holds.
var ErrMemoryNotFile = errors.New("is not a regular file")

// memoryMu orders every read and write of memory.md.
var memoryMu sync.Mutex

// Memory returns the saved notes, one per line of memory.md.
func (s *Store) Memory() ([]string, error) {
	memoryMu.Lock()
	defer memoryMu.Unlock()
	return s.readMemory()
}

// memoryNote trims a note and requires one nonempty line.
func memoryNote(note string) (string, error) {
	note = strings.TrimSpace(note)
	if note == "" || strings.ContainsAny(note, "\r\n") {
		return "", errors.New("A note is one line of text")
	}
	return note, nil
}

// Remember appends one note. A note already saved is not repeated.
func (s *Store) Remember(note string) error {
	note, err := memoryNote(note)
	if err != nil {
		return err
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
	return s.changeNote(note, "")
}

// ReplaceNote updates one saved line. A replacement already saved keeps its position.
func (s *Store) ReplaceNote(old, note string) error {
	note, err := memoryNote(note)
	if err != nil {
		return err
	}
	return s.changeNote(old, note)
}

// changeNote replaces the first matching line. An empty replacement removes it.
func (s *Store) changeNote(old, note string) error {
	memoryMu.Lock()
	defer memoryMu.Unlock()
	notes, err := s.readMemory()
	if err != nil {
		return err
	}
	i := slices.Index(notes, strings.TrimSpace(old))
	if i < 0 {
		return errors.New("No saved note reads that: give it exactly as saved")
	}
	if notes[i] == note {
		return nil
	}
	if note == "" || slices.Contains(notes, note) {
		notes = slices.Delete(notes, i, i+1)
	} else {
		notes[i] = note
	}
	return s.writeMemory(notes)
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

// ReplaceMemory writes notes over a memory.md that cannot be read. One that
// reads again by now is not replaced.
func (s *Store) ReplaceMemory(notes []string) ([]string, error) {
	memoryMu.Lock()
	defer memoryMu.Unlock()
	if _, err := s.readMemory(); err == nil {
		return nil, ErrMemoryChanged
	} else if errors.Is(err, ErrMemoryNotFile) {
		return nil, err
	}
	if err := s.writeMemory(noteLines(strings.Join(notes, "\n"))); err != nil {
		return nil, err
	}
	return s.readMemory()
}

// readMemory reads no more of memory.md than the limit allows. Anything but a
// regular file is refused before it is opened, since opening a pipe waits for
// a writer.
func (s *Store) readMemory() ([]string, error) {
	notFile := fmt.Errorf("%s %w: move it aside, then open Settings again", s.paths.Memory, ErrMemoryNotFile)
	info, err := os.Stat(s.paths.Memory)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err == nil && !info.Mode().IsRegular() {
		return nil, notFile
	}
	f, err := os.Open(s.paths.Memory)
	if err != nil {
		return nil, fmt.Errorf("Read %s: %w", s.paths.Memory, err)
	}
	defer f.Close()
	if info, err := f.Stat(); err != nil || !info.Mode().IsRegular() {
		return nil, notFile
	}
	raw, err := io.ReadAll(io.LimitReader(f, MaxMemoryBytes+1))
	if err != nil {
		return nil, fmt.Errorf("Read %s: %w", s.paths.Memory, err)
	}
	if len(raw) > MaxMemoryBytes {
		return nil, fmt.Errorf("%s is over %d bytes: shorten it", s.paths.Memory, MaxMemoryBytes)
	}
	if !utf8.Valid(raw) {
		return nil, fmt.Errorf("%s is not UTF-8 text", s.paths.Memory)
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
