//go:build unix

package main

import (
	"os/exec"
	"syscall"
)

// detachProc puts the background daemon in its own session so closing the TUI
// or pressing Ctrl+C never terminates the harness server.
func detachProc(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
}
