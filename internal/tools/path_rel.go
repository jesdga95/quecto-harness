package tools

import (
	"fmt"
	"path/filepath"
	"strings"
)

// RelPath checks that p names a place the project can hold a file, outside
// .git, and returns it relative to the project root. The file need not exist.
func (r *Runner) RelPath(p string) (string, error) {
	abs, err := r.resolveInside(p)
	if err != nil {
		return "", err
	}
	rel := r.rel(abs)
	for _, part := range strings.Split(filepath.ToSlash(rel), "/") {
		if strings.EqualFold(part, ".git") {
			return "", fmt.Errorf("%s is under .git", p)
		}
	}
	return filepath.ToSlash(rel), nil
}
