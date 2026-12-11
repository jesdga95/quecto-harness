package server

import (
	"context"
	"errors"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"

	"github.com/jesdga95/quecto-harness/internal/tools"
)

// fileActionTimeout bounds the launchers, which return as soon as they have
// handed the request to the desktop.
const fileActionTimeout = 10 * time.Second

// postFileAction acts on a file or folder of the session's project through
// the desktop of the machine the harness runs on: reveal shows it in the file
// manager, copy puts the file on the clipboard, open shows a page in the
// default browser.
func (s *Server) postFileAction(w http.ResponseWriter, r *http.Request) {
	sess, ok := s.session(w, r)
	if !ok {
		return
	}
	action := r.PathValue("action")
	if action != "reveal" && action != "copy" && action != "open" {
		writeError(w, http.StatusNotFound, "No such file action: "+action)
		return
	}
	abs, rel, err := tools.Locate(sess.Project, r.URL.Query().Get("path"))
	switch {
	case errors.Is(err, tools.ErrOutside):
		writeError(w, http.StatusForbidden, "That path is outside the project")
		return
	case errors.Is(err, tools.ErrMissing):
		writeError(w, http.StatusNotFound, "No such file: "+rel)
		return
	case err != nil:
		writeError(w, http.StatusInternalServerError, err.Error())
		return
	}
	info, err := os.Stat(abs)
	if err != nil {
		writeError(w, http.StatusNotFound, "No such file: "+rel)
		return
	}

	ctx, cancel := context.WithTimeout(r.Context(), fileActionTimeout)
	defer cancel()
	switch action {
	case "reveal":
		err = reveal(ctx, abs, info.IsDir())
	case "copy":
		if info.IsDir() {
			writeError(w, http.StatusBadRequest, rel+" is a folder, not a file")
			return
		}
		err = copyFile(ctx, abs)
	case "open":
		// Opening hands the file to whatever the desktop runs for its type,
		// which for a script is the script itself, so only pages are opened.
		ext := strings.ToLower(filepath.Ext(abs))
		if info.IsDir() || (ext != ".html" && ext != ".htm") {
			writeError(w, http.StatusBadRequest, "Only an HTML file opens in the browser")
			return
		}
		err = openFile(ctx, abs)
	}
	if err != nil {
		writeError(w, http.StatusNotImplemented, err.Error())
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// reveal selects the path in Finder or Explorer. Elsewhere there is no
// common way to select a file, so the folder holding it is opened.
func reveal(ctx context.Context, abs string, dir bool) error {
	switch runtime.GOOS {
	case "darwin":
		return desktop(exec.CommandContext(ctx, "open", "-R", abs))
	case "windows":
		return desktop(exec.CommandContext(ctx, "explorer", "/select,"+abs))
	}
	if !dir {
		abs = filepath.Dir(abs)
	}
	return desktop(exec.CommandContext(ctx, "xdg-open", abs))
}

// copyFile puts the file itself on the clipboard, as copying it in the file
// manager would. The path travels as an argument so nothing is quoted.
func copyFile(ctx context.Context, abs string) error {
	switch runtime.GOOS {
	case "darwin":
		return desktop(exec.CommandContext(ctx, "osascript",
			"-e", "on run argv",
			"-e", "set the clipboard to (POSIX file (item 1 of argv))",
			"-e", "end run", abs))
	case "windows":
		cmd := exec.CommandContext(ctx, "powershell", "-NoProfile", "-Command",
			"Set-Clipboard -LiteralPath $env:QH_COPY_PATH")
		cmd.Env = append(os.Environ(), "QH_COPY_PATH="+abs)
		return desktop(cmd)
	}
	return errors.New("Copying a file is only supported on macOS and Windows")
}

// openFile opens the file with the desktop's default application.
func openFile(ctx context.Context, abs string) error {
	switch runtime.GOOS {
	case "darwin":
		return desktop(exec.CommandContext(ctx, "open", abs))
	case "windows":
		return desktop(exec.CommandContext(ctx, "explorer", abs))
	}
	return desktop(exec.CommandContext(ctx, "xdg-open", abs))
}

// desktop runs a launcher and reports a failure in words.
func desktop(cmd *exec.Cmd) error {
	err := cmd.Run()
	// Explorer exits with 1 even when it did what it was asked.
	var exit *exec.ExitError
	if runtime.GOOS == "windows" && filepath.Base(cmd.Path) == "explorer.exe" && errors.As(err, &exit) {
		return nil
	}
	if errors.Is(err, exec.ErrNotFound) {
		return errors.New("The desktop program for this is not installed: " + filepath.Base(cmd.Args[0]))
	}
	if err != nil {
		return errors.New("The desktop did not answer: " + err.Error())
	}
	return nil
}
