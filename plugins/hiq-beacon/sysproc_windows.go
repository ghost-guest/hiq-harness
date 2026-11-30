//go:build windows

package main

import (
	"os/exec"
	"syscall"
)

// hideWindow keeps the Go launcher's console-subsystem child from flashing a
// console window when HIQ is running as a GUI-subsystem process.
func hideWindow(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{
		HideWindow:    true,
		CreationFlags: 0x08000000,
	}
}
