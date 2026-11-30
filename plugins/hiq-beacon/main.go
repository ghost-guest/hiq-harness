// hiq-beacon is the Go process boundary between HIQ and Asymptote Labs'
// agent-beacon.
//
// The launcher exists because the upstream binaries intentionally resolve their
// state and endpoint log from the user's home directory. HIQ must not mix its
// local telemetry with a user-installed Beacon, and the plugin must work both
// from the repository (`plugins/hiq-beacon/bin`) and from HIQ.app. It therefore
// owns only path discovery, argument construction and HOME isolation; the
// event mapper, MCP server, memory store and Intel implementation all remain
// upstream code.
package main

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
)

const (
	upstreamVersion = "1.3.68"
	launcherVersion = "0.2.26"
)

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "hiq-beacon:", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	if len(args) == 1 && (args[0] == "--version" || args[0] == "version") {
		fmt.Printf("hiq-beacon %s (agent-beacon %s)\n", launcherVersion, upstreamVersion)
		return nil
	}
	if len(args) == 1 && (args[0] == "--help" || args[0] == "-h" || args[0] == "help") {
		fmt.Print(`hiq-beacon: HIQ's agent-beacon process boundary

Usage:
  hiq-beacon [mcp]        serve Beacon MCP over stdio (default)
  hiq-beacon hook         record one Pi-family envelope from stdin
  hiq-beacon --version    print versions

Environment:
  HIQ_BEACON_HOME   HIQ-owned Beacon data root
  HIQ_BEACON_LOG    runtime JSONL path
  HIQ_BEACON_BIN    upstream beacon CLI
  HIQ_BEACON_HOOKS  upstream beacon-hooks CLI
`)
		return nil
	}

	home, err := beaconHome()
	if err != nil {
		return err
	}
	logPath := beaconLogPath(home)
	if err := os.MkdirAll(filepath.Dir(logPath), 0o700); err != nil {
		return fmt.Errorf("create Beacon log directory: %w", err)
	}

	mode := "mcp"
	if len(args) > 0 {
		mode = args[0]
	}
	// Beacon's CLI has its own product telemetry switch. HIQ's contract is
	// local-only capture, so both the MCP server and the hook writer inherit
	// the off switch from the process boundary rather than from a user config.
	isolatedHome := filepath.Join(home, "home")
	if err := os.MkdirAll(isolatedHome, 0o700); err != nil {
		return fmt.Errorf("create isolated Beacon home: %w", err)
	}
	baseEnv := beaconEnvironment(os.Environ(), isolatedHome, logPath)
	switch mode {
	case "mcp":
		beacon, err := locate("HIQ_BEACON_BIN", "beacon")
		if err != nil {
			return err
		}
		cmd := exec.Command(beacon, "mcp", "serve", "--transport", "stdio", "--log-path", logPath)
		cmd.Stdin, cmd.Stdout, cmd.Stderr = os.Stdin, os.Stdout, os.Stderr
		cmd.Env = baseEnv
		hideWindow(cmd)
		return runCommand(cmd)
	case "hook":
		hooks, err := locate("HIQ_BEACON_HOOKS", "beacon-hooks")
		if err != nil {
			return err
		}
		// beacon-hooks creates its own ~/.beacon/<platform>/logs state before it
		// writes the endpoint log. Point that home at HIQ's data root so an
		// installed Beacon and HIQ never share dedupe/session state.
		cmd := exec.Command(hooks, "pi-event", "--platform", "pi", "--log", logPath)
		cmd.Stdin, cmd.Stdout, cmd.Stderr = os.Stdin, os.Stdout, os.Stderr
		cmd.Env = baseEnv
		hideWindow(cmd)
		return runCommand(cmd)
	default:
		return fmt.Errorf("unknown command %q (expected mcp or hook)", mode)
	}
}

func runCommand(cmd *exec.Cmd) error {
	err := cmd.Run()
	if err == nil {
		return nil
	}
	var exit *exec.ExitError
	if errors.As(err, &exit) {
		os.Exit(exit.ExitCode())
	}
	return err
}

func beaconHome() (string, error) {
	if value := strings.TrimSpace(os.Getenv("HIQ_BEACON_HOME")); value != "" {
		return filepath.Abs(value)
	}
	if value := strings.TrimSpace(os.Getenv("HIQ_DIM_ROOT")); value != "" {
		return filepath.Join(filepath.Dir(value), "beacon"), nil
	}
	if runtime.GOOS == "windows" {
		if value := strings.TrimSpace(os.Getenv("LOCALAPPDATA")); value != "" {
			return filepath.Join(value, "HIQ", "beacon"), nil
		}
		if value := strings.TrimSpace(os.Getenv("USERPROFILE")); value != "" {
			return filepath.Join(value, "HIQ", "beacon"), nil
		}
		return "", errors.New("LOCALAPPDATA/USERPROFILE is empty")
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return "", fmt.Errorf("resolve home directory: %w", err)
	}
	if runtime.GOOS == "darwin" {
		return filepath.Join(home, "Library", "Application Support", "HIQ", "beacon"), nil
	}
	return filepath.Join(home, ".hiq", "beacon"), nil
}

func beaconLogPath(home string) string {
	if value := strings.TrimSpace(os.Getenv("HIQ_BEACON_LOG")); value != "" {
		return value
	}
	return filepath.Join(home, "runtime.jsonl")
}

func locate(envName, name string) (string, error) {
	if value := strings.TrimSpace(os.Getenv(envName)); value != "" {
		if fileExists(value) {
			return value, nil
		}
		return "", fmt.Errorf("%s points to a missing file: %s", envName, value)
	}
	exe, err := os.Executable()
	if err != nil {
		return "", fmt.Errorf("locate launcher executable: %w", err)
	}
	dir := filepath.Dir(exe)
	candidates := []string{
		filepath.Join(dir, executableName(name)),
		filepath.Join(dir, "..", "Resources", "bin", executableName(name)),
		filepath.Join(dir, "..", "..", "Resources", "bin", executableName(name)),
		filepath.Join(dir, "..", "..", "vendor", "bin", executableName(name)),
	}
	for _, candidate := range candidates {
		if fileExists(candidate) {
			return candidate, nil
		}
	}
	if found, err := exec.LookPath(executableName(name)); err == nil {
		return found, nil
	}
	return "", fmt.Errorf("cannot find upstream %s; set %s", name, envName)
}

func executableName(name string) string {
	if runtime.GOOS == "windows" {
		return name + ".exe"
	}
	return name
}

func fileExists(path string) bool {
	info, err := os.Stat(path)
	return err == nil && !info.IsDir()
}

func withEnv(base []string, additions map[string]string) []string {
	next := make([]string, 0, len(base)+len(additions))
	for _, item := range base {
		key, _, ok := strings.Cut(item, "=")
		if ok {
			if _, replaced := additions[key]; replaced {
				continue
			}
		}
		next = append(next, item)
	}
	for key, value := range additions {
		next = append(next, key+"="+value)
	}
	return next
}

func beaconEnvironment(base []string, isolatedHome, logPath string) []string {
	return withEnv(base, map[string]string{
		"HOME":                 isolatedHome,
		"USERPROFILE":          isolatedHome,
		"BEACON_ENDPOINT_LOG":  logPath,
		"BEACON_ENDPOINT_MODE": "1",
		"BEACON_TELEMETRY":     "0",
	})
}
