// Package service writes and loads the OS unit. The unit text is a pure
// function of a few paths, so both formats can be asserted on either
// platform.
package service

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"syscall"

	"github.com/jesdga95/quecto-harness/internal/config"
)

const label = "io.quecto.harness"

// taskName is the scheduled task Windows manages the harness under.
const taskName = "quecto-harness"

// Spec is everything the unit text needs.
type Spec struct {
	Binary string
	Home   string
	LogDir string
	Path   string
	Listen string
}

type Status struct {
	Installed bool
	Running   bool
	Unit      string
	Detail    string
	URL       string
}

// DefaultPath is what a service-managed process gets, since it inherits
// almost no environment and bash needs a usable PATH.
const DefaultPath = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"

// NewSpec resolves the running binary and the paths the unit refers to.
func NewSpec(home, listen string) (Spec, error) {
	exe, err := os.Executable()
	if err != nil {
		return Spec{}, errors.New("Find the running binary: install quecto-harness somewhere permanent and run it from there")
	}
	if real, err := filepath.EvalSymlinks(exe); err == nil {
		exe = real
	}
	if isTemporary(exe) {
		return Spec{}, fmt.Errorf("The binary is at %s: install it somewhere permanent first", exe)
	}
	return Spec{
		Binary: exe,
		Home:   home,
		LogDir: filepath.Join(home, "log"),
		Path:   pathWith(filepath.Dir(exe)),
		Listen: listen,
	}, nil
}

func isTemporary(p string) bool {
	for _, prefix := range []string{"/tmp/", "/var/folders/", "/private/var/folders/"} {
		if strings.HasPrefix(p, prefix) {
			return true
		}
	}
	if tmp := os.TempDir(); tmp != "" && strings.HasPrefix(p, tmp) {
		return true
	}
	return false
}

func pathWith(dir string) string {
	for _, part := range strings.Split(DefaultPath, ":") {
		if part == dir {
			return DefaultPath
		}
	}
	return dir + ":" + DefaultPath
}

// UnitPath is where the unit for this platform belongs.
func UnitPath(home string) (string, error) {
	base, err := os.UserHomeDir()
	if err != nil {
		return "", errors.New("Find your home directory: the unit has nowhere to live")
	}
	switch runtime.GOOS {
	case "darwin":
		return filepath.Join(base, "Library", "LaunchAgents", label+".plist"), nil
	case "linux":
		return filepath.Join(base, ".config", "systemd", "user", "quecto-harness.service"), nil
	case "windows":
		// The task lives in Task Scheduler, not in a file, so home holds a marker
		// that says the task was installed and what command it runs.
		return filepath.Join(home, "service.task"), nil
	}
	return "", fmt.Errorf("No service support on %s: run quecto-harness yourself", runtime.GOOS)
}

// UnitText renders the unit without touching the filesystem.
func UnitText(s Spec) (string, string, error) {
	path, err := UnitPath(s.Home)
	if err != nil {
		return "", "", err
	}
	switch runtime.GOOS {
	case "darwin":
		return path, plistText(s), nil
	case "linux":
		return path, systemdText(s), nil
	case "windows":
		return path, taskText(s), nil
	}
	return "", "", fmt.Errorf("No service support on %s: run quecto-harness yourself", runtime.GOOS)
}

func args(s Spec) []string {
	out := []string{s.Binary, "--no-open"}
	if s.Listen != "" {
		out = append(out, "--listen", s.Listen)
	}
	return out
}

// plistText renders the launchd agent. Every string is XML-escaped, so a home
// directory containing an ampersand still produces a valid plist.
func plistText(s Spec) string {
	home, _ := os.UserHomeDir()
	var b strings.Builder
	b.WriteString(`<?xml version="1.0" encoding="UTF-8"?>` + "\n")
	b.WriteString(`<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">` + "\n")
	b.WriteString("<plist version=\"1.0\">\n<dict>\n")
	b.WriteString("\t<key>Label</key>\n\t<string>" + xmlEscape(label) + "</string>\n")
	b.WriteString("\t<key>ProgramArguments</key>\n\t<array>\n")
	for _, a := range args(s) {
		b.WriteString("\t\t<string>" + xmlEscape(a) + "</string>\n")
	}
	b.WriteString("\t</array>\n")
	b.WriteString("\t<key>RunAtLoad</key>\n\t<true/>\n")
	b.WriteString("\t<key>KeepAlive</key>\n\t<true/>\n")
	b.WriteString("\t<key>ProcessType</key>\n\t<string>Background</string>\n")
	b.WriteString("\t<key>WorkingDirectory</key>\n\t<string>" + xmlEscape(s.Home) + "</string>\n")
	b.WriteString("\t<key>StandardOutPath</key>\n\t<string>" + xmlEscape(filepath.Join(s.LogDir, "harness.log")) + "</string>\n")
	b.WriteString("\t<key>StandardErrorPath</key>\n\t<string>" + xmlEscape(filepath.Join(s.LogDir, "harness.err")) + "</string>\n")
	b.WriteString("\t<key>EnvironmentVariables</key>\n\t<dict>\n")
	b.WriteString("\t\t<key>HOME</key>\n\t\t<string>" + xmlEscape(home) + "</string>\n")
	b.WriteString("\t\t<key>PATH</key>\n\t\t<string>" + xmlEscape(s.Path) + "</string>\n")
	b.WriteString("\t</dict>\n</dict>\n</plist>\n")
	return b.String()
}

var xmlEscaper = strings.NewReplacer(
	"&", "&amp;", "<", "&lt;", ">", "&gt;", `"`, "&#34;", "'", "&#39;",
)

func xmlEscape(s string) string { return xmlEscaper.Replace(s) }

// systemdText renders the user unit. ExecStart is quoted as one value so a
// path containing a space survives.
func systemdText(s Spec) string {
	var exec strings.Builder
	for i, a := range args(s) {
		if i > 0 {
			exec.WriteString(" ")
		}
		exec.WriteString(quoteUnit(a))
	}
	return "[Unit]\n" +
		"Description=quecto harness\n" +
		"After=network-online.target\n" +
		"\n[Service]\n" +
		"Type=simple\n" +
		"ExecStart=" + exec.String() + "\n" +
		"WorkingDirectory=" + s.Home + "\n" +
		"Environment=PATH=" + s.Path + "\n" +
		"Restart=on-failure\n" +
		"RestartSec=3\n" +
		"StandardOutput=append:" + filepath.Join(s.LogDir, "harness.log") + "\n" +
		"StandardError=append:" + filepath.Join(s.LogDir, "harness.err") + "\n" +
		"\n[Install]\n" +
		"WantedBy=default.target\n"
}

func quoteUnit(s string) string {
	if !strings.ContainsAny(s, " \t\"\\") {
		return s
	}
	r := strings.NewReplacer(`\`, `\\`, `"`, `\"`)
	return `"` + r.Replace(s) + `"`
}

// taskCommand is what the scheduled task runs, quoted the way schtasks wants
// it: the program in quotes so a path with a space survives.
func taskCommand(s Spec) string {
	var b strings.Builder
	b.WriteString(`"` + s.Binary + `"`)
	for _, a := range args(s)[1:] {
		b.WriteString(" " + a)
	}
	return b.String()
}

// taskText is the marker file home holds on Windows. It records the command so
// a reader can see what the task would run even when the task itself is gone.
func taskText(s Spec) string {
	return "task=" + taskName + "\ncommand=" + taskCommand(s) + "\n"
}

// quotedProgram pulls the quoted program out of a marker's command line.
func quotedProgram(raw string) string {
	_, after, ok := strings.Cut(raw, "command=")
	if !ok {
		return ""
	}
	line, _, _ := strings.Cut(after, "\n")
	line = strings.TrimSpace(line)
	if !strings.HasPrefix(line, `"`) {
		return ""
	}
	rest := line[1:]
	end := strings.Index(rest, `"`)
	if end < 0 {
		return ""
	}
	return rest[:end]
}

// Install writes the unit and hands it to the init system.
func Install(s Spec) error {
	path, body, err := UnitText(s)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return fmt.Errorf("Create %s: check the permissions on its parent", filepath.Dir(path))
	}
	if err := config.WriteAtomic(path, []byte(body), 0o644); err != nil {
		return err
	}
	uid := strconv.Itoa(os.Getuid())
	switch runtime.GOOS {
	case "darwin":
		target := "gui/" + uid + "/" + label
		// bootout first so a reinstall over a loaded agent works, and enable
		// before bootstrap because enable acts on the service identifier.
		run("launchctl", "bootout", target)
		run("launchctl", "enable", target)
		if out, err := runOut("launchctl", "bootstrap", "gui/"+uid, path); err != nil {
			return fmt.Errorf("Load the launch agent: %s", strings.TrimSpace(out))
		}
		run("launchctl", "kickstart", target)
	case "linux":
		if out, err := runOut("systemctl", "--user", "daemon-reload"); err != nil {
			return fmt.Errorf("Reload the user units: %s", strings.TrimSpace(out))
		}
		if out, err := runOut("systemctl", "--user", "enable", "--now", "quecto-harness"); err != nil {
			return fmt.Errorf("Enable the unit: %s", strings.TrimSpace(out))
		}
	case "windows":
		// The scheduled task is the full backend: it runs at logon and its state
		// can be queried. Task Scheduler is often locked down by policy, so the
		// Run key is the fallback: it also fires at logon and needs no privilege.
		// Either way the binary is started now, so the URL appears at once.
		out, err := runOut("schtasks", "/Create", "/TN", taskName,
			"/TR", taskCommand(s), "/SC", "ONLOGON", "/RL", "LIMITED", "/F")
		if err == nil {
			run("schtasks", "/Run", "/TN", taskName)
			return nil
		}
		if !strings.Contains(strings.ToLower(out), "access is denied") &&
			!strings.Contains(strings.ToLower(out), "access denied") {
			return fmt.Errorf("Create the scheduled task: %s", strings.TrimSpace(out))
		}
		runKey := `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
		cmdline := taskCommand(s)
		if out, err := runOut("reg", "add", runKey, "/v", taskName, "/d", cmdline, "/f"); err != nil {
			return fmt.Errorf("Add the Run key: %s", strings.TrimSpace(out))
		}
		// Launch it detached and without a console window, so it outlives the
		// install and stays out of the way, in the same home the install used.
		cmd := exec.Command(s.Binary, append(args(s)[1:], "--home", s.Home)...)
		cmd.Dir = s.Home
		cmd.SysProcAttr = &syscall.SysProcAttr{
			// DETACHED_PROCESS (0x8) with CREATE_NO_WINDOW (0x8000000): no console,
			// and the process outlives the installer.
			CreationFlags: 0x00000008 | 0x08000000,
		}
		if err := cmd.Start(); err != nil {
			return fmt.Errorf("Start the harness now: %w", err)
		}
		go cmd.Wait()
		// The marker records which backend holds the service and the pid the
		// immediate start produced, so status can say whether it is alive.
		marker := taskText(s) + "backend=runkey\npid=" + strconv.Itoa(cmd.Process.Pid) + "\n"
		if err := config.WriteAtomic(path, []byte(marker), 0o644); err != nil {
			return err
		}
	}
	return nil
}

// Uninstall unloads the unit and removes it. Configuration, the token and the
// sessions are left alone.
func Uninstall(home string) error {
	path, err := UnitPath(home)
	if err != nil {
		return err
	}
	uid := strconv.Itoa(os.Getuid())
	switch runtime.GOOS {
	case "darwin":
		run("launchctl", "bootout", "gui/"+uid+"/"+label)
	case "linux":
		run("systemctl", "--user", "disable", "--now", "quecto-harness")
	case "windows":
		run("schtasks", "/Delete", "/TN", taskName, "/F")
		run("reg", "delete", `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,
			"/v", taskName, "/f")
		// The immediate-start fallback leaves a process behind, so stop it the way
		// disable --now would. The marker carries the pid it launched.
		if raw, err := os.ReadFile(path); err == nil {
			if pid := markerPID(string(raw)); pid > 0 {
				run("taskkill", "/F", "/PID", strconv.Itoa(pid))
			} else if exe := quotedProgram(string(raw)); exe != "" {
				run("taskkill", "/F", "/IM", exe)
			}
		}
	}
	if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("Remove %s: check the permissions on the folder", path)
	}
	if runtime.GOOS == "linux" {
		run("systemctl", "--user", "daemon-reload")
	}
	os.Remove(filepath.Join(home, "url"))
	return nil
}

// Report says whether the unit is present and running.
func Report(home string) (Status, error) {
	path, err := UnitPath(home)
	if err != nil {
		return Status{}, err
	}
	st := Status{Unit: path}
	if _, err := os.Stat(path); err == nil {
		st.Installed = true
	}
	uid := strconv.Itoa(os.Getuid())
	switch runtime.GOOS {
	case "darwin":
		out, err := runOut("launchctl", "print", "gui/"+uid+"/"+label)
		if err == nil {
			st.Running, st.Detail = ParseLaunchctl(out)
		}
	case "linux":
		out, _ := runOut("systemctl", "--user", "is-active", "quecto-harness")
		st.Detail = strings.TrimSpace(out)
		st.Running = st.Detail == "active"
	case "windows":
		out, err := runOut("schtasks", "/Query", "/TN", taskName, "/FO", "LIST")
		if err == nil {
			st.Running, st.Detail = ParseSchtasks(out)
			break
		}
		// No task means the Run key backend may have been installed instead, or
		// nothing at all. The marker file says which, and carries the pid of the
		// process install started immediately.
		raw, _ := os.ReadFile(path)
		if pid := markerPID(string(raw)); pid > 0 && processAlive(pid) {
			st.Running = true
			st.Detail = fmt.Sprintf("pid %d running; the Run key also starts it at logon", pid)
		} else if strings.Contains(string(raw), "runkey") {
			st.Detail = "Run key installed: it starts at the next logon"
		}
	}
	if raw, err := os.ReadFile(filepath.Join(home, "url")); err == nil {
		st.URL = strings.TrimSpace(string(raw))
	}
	return st, nil
}

// ParseLaunchctl reads a launchctl print block: a pid line means running, and
// the state line is the detail worth showing.
func ParseLaunchctl(out string) (bool, string) {
	running, detail := false, ""
	for _, line := range strings.Split(out, "\n") {
		t := strings.TrimSpace(line)
		if strings.HasPrefix(t, "pid = ") {
			running = true
			if detail == "" {
				detail = t
			}
		}
		if strings.HasPrefix(t, "state = ") {
			detail = t
		}
	}
	return running, detail
}

// ParseSchtasks reads a schtasks /Query /FO LIST block. Its Status line says
// whether the task is Running, and the text is shown as the detail.
func ParseSchtasks(out string) (bool, string) {
	running, detail := false, ""
	for _, line := range strings.Split(out, "\n") {
		t := strings.TrimSpace(line)
		if strings.HasPrefix(t, "Status:") {
			status := strings.TrimSpace(strings.TrimPrefix(t, "Status:"))
			detail = status
			running = strings.EqualFold(status, "Running")
		}
	}
	return running, detail
}

// markerPID pulls the pid of the process install started immediately out of a
// marker file.
func markerPID(raw string) int {
	_, after, ok := strings.Cut(raw, "pid=")
	if !ok {
		return 0
	}
	line, _, _ := strings.Cut(after, "\n")
	pid, err := strconv.Atoi(strings.TrimSpace(line))
	if err != nil {
		return 0
	}
	return pid
}

// processAlive asks tasklist whether a pid is present. The "no tasks match"
// reply carries no digits, so a hit is the pid itself.
func processAlive(pid int) bool {
	out, err := runOut("tasklist", "/NH", "/FI", "PID eq "+strconv.Itoa(pid))
	return err == nil && strings.Contains(out, strconv.Itoa(pid))
}

func run(name string, args ...string) {
	_, _ = runOut(name, args...)
}

func runOut(name string, args ...string) (string, error) {
	cmd := exec.Command(name, args...)
	out, err := cmd.CombinedOutput()
	return string(out), err
}
