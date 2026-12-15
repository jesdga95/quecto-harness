//go:build !unix

package main

import "os/exec"

func detachProc(cmd *exec.Cmd) {}
