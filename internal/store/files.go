package store

import (
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// Files holds the attachments that are not text: one file per attachment,
// named by an id the session entry carries. Bytes stay out of the session
// document, which keeps a session file something a person can read.
type Files struct {
	dir string
}

var filePattern = regexp.MustCompile(`^file_[a-z2-7]{16}$`)

func OpenFiles(dir string) (*Files, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, fmt.Errorf("Create %s: check the permissions on its parent", dir)
	}
	f := &Files{dir: dir}
	f.sweep()
	return f, nil
}

// Put copies src into the store and returns its id and size.
func (f *Files) Put(src string) (string, int, error) {
	in, err := os.Open(src)
	if err != nil {
		return "", 0, fmt.Errorf("Read %s: check the permissions on the file", src)
	}
	defer in.Close()

	id := NewFileID()
	out, err := os.OpenFile(filepath.Join(f.dir, id), os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return "", 0, fmt.Errorf("Store %s: %w", src, err)
	}
	n, err := io.Copy(out, in)
	if cerr := out.Close(); err == nil {
		err = cerr
	}
	if err != nil {
		os.Remove(filepath.Join(f.dir, id))
		return "", 0, fmt.Errorf("Store %s: %w", src, err)
	}
	return id, int(n), nil
}

// PutBytes stores data as a new file and returns its id.
func (f *Files) PutBytes(data []byte) (string, int, error) {
	id := NewFileID()
	path := filepath.Join(f.dir, id)
	if err := os.WriteFile(path, data, 0o600); err != nil {
		os.Remove(path)
		return "", 0, fmt.Errorf("Store a file of %d bytes: %w", len(data), err)
	}
	return id, len(data), nil
}

// Read returns the whole file. Attachments are capped when they are taken in,
// so nothing here is large enough to stream.
func (f *Files) Read(id string) ([]byte, error) {
	path, err := f.Path(id)
	if err != nil {
		return nil, err
	}
	return os.ReadFile(path)
}

// Path resolves an id to a file. An id that is not one this store minted is
// refused rather than joined onto the directory.
func (f *Files) Path(id string) (string, error) {
	if !filePattern.MatchString(id) {
		return "", errors.New("No file with that id")
	}
	return filepath.Join(f.dir, id), nil
}

// Remove deletes one file. A file that is already gone is not an error, since
// the caller is cleaning up after a session either way.
func (f *Files) Remove(id string) error {
	path, err := f.Path(id)
	if err != nil {
		return err
	}
	if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return nil
}

// asideSuffix marks a file whose removal failed. Nothing refers to it, and
// OpenFiles deletes it again.
const asideSuffix = ".removing"

// Discard deletes files nothing refers to any more. One that cannot be deleted
// is renamed aside, so the next start deletes it again. It returns the paths
// set aside and the paths it could neither delete nor rename.
func (f *Files) Discard(ids []string) (aside, stuck []string) {
	for _, id := range ids {
		path, err := f.Path(id)
		if err != nil {
			continue
		}
		if err := os.Remove(path); err == nil || errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err := os.Rename(path, path+asideSuffix); err != nil {
			stuck = append(stuck, path)
			continue
		}
		aside = append(aside, path+asideSuffix)
	}
	return aside, stuck
}

// sweep deletes the files Discard set aside.
func (f *Files) sweep() {
	entries, err := os.ReadDir(f.dir)
	if err != nil {
		return
	}
	for _, e := range entries {
		name := e.Name()
		if strings.HasSuffix(name, asideSuffix) && filePattern.MatchString(strings.TrimSuffix(name, asideSuffix)) {
			os.Remove(filepath.Join(f.dir, name))
		}
	}
}

func NewFileID() string {
	b := make([]byte, 10)
	rand.Read(b)
	return "file_" + idEncoding.EncodeToString(b)[:16]
}
