//go:build windows

package mcp

import (
	"os/exec"
	"strconv"
	"strings"
	"syscall"
)

// newProcessGroup gives the server its own process group, so taskkill /T can
// take the whole tree it started.
func newProcessGroup(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: syscall.CREATE_NEW_PROCESS_GROUP}
}

// killGroup force-kills the server and any children it started. A process that
// has already gone is not a failure.
func killGroup(pid int, sig syscall.Signal) error {
	if pid <= 0 {
		return nil
	}
	out, err := exec.Command("taskkill", "/PID", strconv.Itoa(pid), "/T", "/F").CombinedOutput()
	if err != nil && strings.Contains(strings.ToLower(string(out)), "not found") {
		return nil
	}
	return err
}
