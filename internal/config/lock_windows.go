//go:build windows

package config

import (
	"errors"
	"fmt"
	"path/filepath"
	"syscall"
)

// sharingViolation is ERROR_SHARING_VIOLATION, which the syscall package
// does not name.
const sharingViolation = syscall.Errno(32)

// lockDirectoryEntry holds the lock file open with no sharing, so a second
// quecto-harness cannot open it while the first lives. The lock releases when
// the process exits, crash included, the way flock does on other platforms.
func lockDirectoryEntry(dir, name string) (release func(), err error) {
	path := filepath.Join(dir, name)
	p, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return nil, fmt.Errorf("Lock %s: %w", path, err)
	}
	h, err := syscall.CreateFile(p,
		syscall.GENERIC_WRITE,
		0, // exclusive sharing: no other handle may open it
		nil,
		syscall.OPEN_ALWAYS,
		syscall.FILE_ATTRIBUTE_NORMAL,
		0)
	if err != nil {
		if errors.Is(err, sharingViolation) {
			if name == sessionsLockName {
				return nil, fmt.Errorf("Another quecto-harness is using the sessions directory %s: stop it or choose a separate sessions directory", dir)
			}
			return nil, fmt.Errorf("Another quecto-harness is already running on the state in %s: stop it first, or pass --home to use another state directory", dir)
		}
		return nil, fmt.Errorf("Lock %s: check the permissions on %s: %w", path, dir, err)
	}
	return func() { syscall.CloseHandle(h) }, nil
}
