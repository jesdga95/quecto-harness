package tools

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/jesdga95/quecto-harness/internal/config"
)

// symlinkOut makes a link and skips the test when Windows refuses symlinks
// without developer mode or administrator rights.
func symlinkOut(t *testing.T, target, link string) {
	t.Helper()
	if err := os.Symlink(target, link); err != nil {
		if runtime.GOOS == "windows" && strings.Contains(err.Error(), "privilege") {
			t.Skip("symlinks need developer mode or admin on Windows")
		}
		t.Fatal(err)
	}
}

// testRoot builds the layout the path guard table is written against.
func testRoot(t *testing.T, base string) *Runner {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(base, "sub"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(base, "file.txt"), []byte("one\ntwo\nthree\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	symlinkOut(t, filepath.Join(base, "sub"), filepath.Join(base, "link_in"))
	symlinkOut(t, "/etc", filepath.Join(base, "link_out"))
	symlinkOut(t, "/etc", filepath.Join(base, "sub", "link_out"))
	cfg := config.Defaults()
	cfg.CommandTimeout = 5 * time.Second
	r, err := NewRunner(base, cfg)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func TestPathGuard(t *testing.T) {
	// The /tmp copy only passes because the root is symlink-resolved at
	// construction; on macOS /tmp is itself a symlink. Windows has neither,
	// so it uses its temp dir and a file that exists outside the project.
	tmpDir, outsideFile := "/tmp", "/etc/passwd"
	if runtime.GOOS == "windows" {
		tmpDir = os.TempDir()
		outsideFile = `C:\Windows\System32\drivers\etc\hosts`
	}
	tmpBase, err := os.MkdirTemp(tmpDir, "quecto-guard-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(tmpBase)

	for _, base := range []string{t.TempDir(), tmpBase} {
		r := testRoot(t, base)
		// A path outside the project resolves, and Outside says so for the
		// policy to ask about.
		cases := []struct {
			arg     string
			allowed bool
			outside bool
			says    string
		}{
			{"file.txt", true, false, ""},
			{"sub/new.txt", true, false, ""},
			{"sub/deep/new.txt", true, false, ""},
			{"./file.txt", true, false, ""},
			{"../outside.txt", true, true, ""},
			{"sub/../../outside.txt", true, true, ""},
			{outsideFile, true, true, ""},
			{"link_in/x.txt", true, false, ""},
			{"link_out/passwd", true, true, ""},
			{"sub/link_out/passwd", true, true, ""},
			{"", false, false, "path is empty"},
			{"a\x00b", false, false, "null byte"},
		}
		for _, tc := range cases {
			if got := r.Outside(tc.arg); got != tc.outside {
				t.Errorf("%s: Outside(%q) = %v, want %v", base, tc.arg, got, tc.outside)
			}
			got, err := r.resolve(tc.arg)
			if tc.allowed {
				if err != nil {
					t.Errorf("%s: resolve(%q) = %v, want allowed", base, tc.arg, err)
				} else if strings.HasPrefix(got, r.Root) == tc.outside {
					t.Errorf("%s: resolve(%q) = %q, want outside the root %v", base, tc.arg, got, tc.outside)
				}
				continue
			}
			if err == nil {
				t.Errorf("%s: resolve(%q) = %q, want refused", base, tc.arg, got)
				continue
			}
			if !strings.Contains(err.Error(), tc.says) {
				t.Errorf("%s: resolve(%q) said %q, want %q", base, tc.arg, err, tc.says)
			}
		}
	}
}

func TestRootItselfIsRefusedAsAFile(t *testing.T) {
	r := testRoot(t, t.TempDir())
	if _, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"."}`)); err == nil || !strings.Contains(err.Error(), "directory") {
		t.Errorf("read on the root = %v, want a directory refusal", err)
	}
	if _, err := r.WriteFile(context.Background(), json.RawMessage(`{"path":".","content":"x"}`)); err == nil || !strings.Contains(err.Error(), "directory") {
		t.Errorf("write on the root = %v, want a directory refusal", err)
	}
}

func TestReadFileNumbering(t *testing.T) {
	r := testRoot(t, t.TempDir())
	res, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"file.txt"}`))
	if err != nil {
		t.Fatal(err)
	}
	want := "     1\tone\n     2\ttwo\n     3\tthree\n"
	if res.Output != want {
		t.Errorf("output = %q, want %q", res.Output, want)
	}
}

func TestReadFileOffsetAndLimit(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	var b strings.Builder
	for i := 1; i <= 100; i++ {
		b.WriteString("line\n")
	}
	os.WriteFile(filepath.Join(base, "big.txt"), []byte(b.String()), 0o644)

	res, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"big.txt","offset":10,"limit":3}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(res.Output, "    10\tline\n") {
		t.Errorf("output starts %q, want line 10 first", res.Output[:20])
	}
	if !strings.Contains(res.Output, "... 88 more lines, use offset 13") {
		t.Errorf("output does not report the remainder: %q", res.Output)
	}
	if !res.Truncated {
		t.Error("truncated flag not set")
	}
}

func TestReadFileByteCap(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	r.ReadLimit = 200
	var b strings.Builder
	for i := 0; i < 200; i++ {
		b.WriteString("a line of text\n")
	}
	os.WriteFile(filepath.Join(base, "wide.txt"), []byte(b.String()), 0o644)
	res, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"wide.txt"}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(res.Output, "stopped at") {
		t.Errorf("output does not report the byte cap: %q", res.Output)
	}
}

func TestReadFileEdgeCases(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	os.WriteFile(filepath.Join(base, "empty.txt"), nil, 0o644)
	os.WriteFile(filepath.Join(base, "bin.dat"), []byte{'a', 0, 'b', 'c'}, 0o644)

	res, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"empty.txt"}`))
	if err != nil || !strings.Contains(res.Output, "is empty") {
		t.Errorf("empty file: %q %v", res.Output, err)
	}
	if _, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"bin.dat"}`)); err == nil || !strings.Contains(err.Error(), "binary") {
		t.Errorf("binary file = %v", err)
	}
	if _, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"sub"}`)); err == nil || !strings.Contains(err.Error(), "directory") {
		t.Errorf("directory = %v", err)
	}
	if _, err := r.ReadFile(context.Background(), json.RawMessage(`{}`)); err == nil || !strings.Contains(err.Error(), "needs a path") {
		t.Errorf("missing path = %v", err)
	}
	if _, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"file.txt","nonsense":1}`)); err != nil {
		t.Errorf("an invented field must not fail the call: %v", err)
	}
}

func TestWriteFileCreatesParentsAndPreservesMode(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	res, err := r.WriteFile(context.Background(), json.RawMessage(`{"path":"sub/deep/new.txt","content":"hello\nthere\n"}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(res.Output, "wrote sub/deep/new.txt (12 bytes, 2 lines)") {
		t.Errorf("output = %q", res.Output)
	}
	if res.Meta["added"] != 2 || res.Meta["removed"] != 0 {
		t.Errorf("meta = %v, want 2 added and 0 removed for a new file", res.Meta)
	}
	got, err := os.ReadFile(filepath.Join(base, "sub", "deep", "new.txt"))
	if err != nil || string(got) != "hello\nthere\n" {
		t.Errorf("file = %q %v", got, err)
	}

	target := filepath.Join(base, "exec.sh")
	os.WriteFile(target, []byte("old"), 0o755)
	res, err = r.WriteFile(context.Background(), json.RawMessage(`{"path":"exec.sh","content":"new"}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(res.Output, "replaced exec.sh") {
		t.Errorf("output = %q, want the replaced wording", res.Output)
	}
	if res.Meta["added"] != 1 || res.Meta["removed"] != 1 {
		t.Errorf("meta = %v, want the one line swapped", res.Meta)
	}
	info, _ := os.Stat(target)
	if info.Mode().Perm() != 0o755 {
		t.Errorf("mode = %v, want the existing 0755 preserved", info.Mode().Perm())
	}
}

func TestWriteFileRefusesOutsideProject(t *testing.T) {
	r := testRoot(t, t.TempDir())
	if _, err := r.WriteFile(context.Background(), json.RawMessage(`{"path":"link_out/x","content":"x"}`)); err == nil {
		t.Fatal("a symlink out of the project must be refused")
	}
	if _, err := os.Stat("/etc/x"); err == nil {
		t.Fatal("the write escaped the project")
	}
}

func TestRunShellExitCodeAndMergedStreams(t *testing.T) {
	r := testRoot(t, t.TempDir())
	res, err := r.RunShell(context.Background(), json.RawMessage(`{"command":"echo out; echo err 1>&2; exit 3"}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.ExitCode == nil || *res.ExitCode != 3 {
		t.Errorf("exit code = %v", res.ExitCode)
	}
	if !strings.Contains(res.Output, "out") || !strings.Contains(res.Output, "err") {
		t.Errorf("output = %q, both streams must be kept", res.Output)
	}
	if !strings.HasSuffix(res.Output, "exit code: 3") {
		t.Errorf("output = %q, want the exit code line last", res.Output)
	}
}

func TestRunShellRunsInProjectRoot(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	res, err := r.RunShell(context.Background(), json.RawMessage(`{"command":"pwd"}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(res.Output, r.Root) {
		t.Errorf("output = %q, want the resolved root %q", res.Output, r.Root)
	}
}

func TestRunShellTimeoutKillsTheGroup(t *testing.T) {
	r := testRoot(t, t.TempDir())
	start := time.Now()
	res, err := r.RunShell(context.Background(), json.RawMessage(`{"command":"sleep 30","timeout_s":1}`))
	if err != nil {
		t.Fatal(err)
	}
	if elapsed := time.Since(start); elapsed > 8*time.Second {
		t.Errorf("took %v, the timeout did not kill the command", elapsed)
	}
	if !strings.Contains(res.Output, "timed out after 1s") {
		t.Errorf("output = %q", res.Output)
	}
}

func TestRunShellForkedChildIsKilled(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	marker := filepath.Join(base, "marker")
	cmd := "sh -c 'sleep 3; echo late > " + marker + "' & sleep 30"
	if _, err := r.RunShell(context.Background(), json.RawMessage(`{"command":`+mustJSON(cmd)+`,"timeout_s":1}`)); err != nil {
		t.Fatal(err)
	}
	time.Sleep(4 * time.Second)
	if _, err := os.Stat(marker); err == nil {
		t.Error("a forked child outlived the process group kill")
	}
}

func TestRunShellStopped(t *testing.T) {
	r := testRoot(t, t.TempDir())
	ctx, cancel := context.WithCancel(context.Background())
	go func() {
		time.Sleep(200 * time.Millisecond)
		cancel()
	}()
	res, err := r.RunShell(ctx, json.RawMessage(`{"command":"sleep 30"}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.ExitCode != nil {
		t.Errorf("exit code = %v, a stop reports none", *res.ExitCode)
	}
	if !strings.HasSuffix(res.Output, "stopped") {
		t.Errorf("output = %q", res.Output)
	}
}

// A background command carries no deadline, reports its lines as they arrive,
// and keeps its whole output on disk.
func TestSpawnShellRunsOn(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	r.SpillTo(filepath.Join(base, "spill"))
	var lines []string
	p, err := r.SpawnShell(context.Background(), RunShellArgs{Command: "echo a; sleep 6; echo b", Background: true},
		func(line string) { lines = append(lines, line) })
	if err != nil {
		t.Fatal(err)
	}
	if p.PID() == 0 {
		t.Error("the process has no pid")
	}
	code, timedOut, _, _ := p.Wait()
	if code != 0 || timedOut {
		t.Errorf("exit code %d, timed out %v, want 0 and no deadline", code, timedOut)
	}
	if strings.Join(lines, "\n") != "a\nb" {
		t.Errorf("lines = %v, want a then b", lines)
	}
	if p.SpillPath() == "" {
		t.Error("a background command keeps its output file")
	}
	data, err := os.ReadFile(p.SpillPath())
	if err != nil || !strings.Contains(string(data), "b") {
		t.Errorf("spill file %q: %v", p.SpillPath(), err)
	}
}

// A line longer than any buffer is still read to the end: the command
// finishes, every byte is counted and saved, and onLine gets it in pieces.
func TestShellDrainsALineOverOneMegabyte(t *testing.T) {
	const size = 3000000
	cmd := fmt.Sprintf("head -c %d /dev/zero | tr '\\0' a", size)
	base := t.TempDir()
	r := testRoot(t, base)
	r.SpillTo(filepath.Join(base, "spill"))

	res, err := r.RunShell(context.Background(), json.RawMessage(`{"command":`+mustJSON(cmd)+`,"timeout_s":20}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.ExitCode == nil || *res.ExitCode != 0 {
		t.Errorf("exit code = %v, want 0: %q", res.ExitCode, tail(res.Output, 200))
	}
	if res.Bytes != size {
		t.Errorf("bytes = %d, want %d", res.Bytes, size)
	}

	got := 0
	p, err := r.SpawnShell(context.Background(), RunShellArgs{Command: cmd, Background: true},
		func(line string) {
			if len(line) > maxLine {
				t.Errorf("a piece of %d bytes, want at most %d", len(line), maxLine)
			}
			got += len(line)
		})
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan int, 1)
	go func() {
		code, _, _, _ := p.Wait()
		done <- code
	}()
	select {
	case code := <-done:
		if code != 0 {
			t.Errorf("exit code = %d, want 0", code)
		}
	case <-time.After(20 * time.Second):
		_ = p.Stop()
		t.Fatal("the background command never finished")
	}
	if p.Total() != size || got != size {
		t.Errorf("total = %d, onLine saw %d, want %d", p.Total(), got, size)
	}
	if info, err := os.Stat(p.SpillPath()); err != nil || info.Size() != size {
		t.Errorf("spill file = %v, %v, want %d bytes", info, err, size)
	}
}

// Stop ends a background command's process group.
func TestSpawnShellStop(t *testing.T) {
	r := testRoot(t, t.TempDir())
	p, err := r.SpawnShell(context.Background(), RunShellArgs{Command: "sleep 30", Background: true}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := p.Stop(); err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	code, _, _, _ := p.Wait()
	if elapsed := time.Since(start); elapsed > 8*time.Second {
		t.Errorf("took %v, the stop did not end the command", elapsed)
	}
	if code >= 0 {
		t.Errorf("exit code %d, a stopped command reports a signal", code)
	}
}

// The clamp is what the command runs under and what the turn publishes before
// it starts, so the two cannot disagree about how long a call has.
func TestRunShellTimeoutIsClamped(t *testing.T) {
	r := testRoot(t, t.TempDir())
	if r.MaxTimeout != 600*time.Second {
		t.Errorf("MaxTimeout = %v, want the 600s floor", r.MaxTimeout)
	}
	cases := []struct {
		args string
		want time.Duration
	}{
		{`{"command":"true"}`, 5 * time.Second},
		{`{"command":"true","timeout_s":60}`, 60 * time.Second},
		{`{"command":"true","timeout_s":100000}`, 600 * time.Second},
		{`{"command":"true","timeout_s":0}`, time.Second},
		{`{"command":"true","timeout_s":-5}`, time.Second},
		{`not json`, 5 * time.Second},
	}
	for _, c := range cases {
		if got := r.ShellTimeout(json.RawMessage(c.args)); got != c.want {
			t.Errorf("ShellTimeout(%s) = %v, want %v", c.args, got, c.want)
		}
	}
	if _, err := r.RunShell(context.Background(), json.RawMessage(`{"command":"true","timeout_s":100000}`)); err != nil {
		t.Fatal(err)
	}
}

func TestRunShellNeedsACommand(t *testing.T) {
	r := testRoot(t, t.TempDir())
	if _, err := r.RunShell(context.Background(), json.RawMessage(`{"command":"  "}`)); err == nil {
		t.Error("an empty command must be refused")
	}
}

// A boolean written as a string or a number is the model's mistake: the call
// names the field, what it held and what it takes, and no command runs.
func TestRunShellRefusesABackgroundThatIsNotABoolean(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	cases := []struct {
		args string
		want string
	}{
		{`{"command":"touch ran","background":"True"}`, `bash: background got string "True", expected JSON boolean true or false`},
		{`{"command":"touch ran","background":"TRUE"}`, `bash: background got string "TRUE", expected JSON boolean true or false`},
		{`{"command":"touch ran","background":"true"}`, `bash: background got string "true", expected JSON boolean true or false`},
		{`{"command":"touch ran","background":1}`, `bash: background got number 1, expected JSON boolean true or false`},
		{`{"command":"touch ran","background":0}`, `bash: background got number 0, expected JSON boolean true or false`},
		{`{"command":"touch ran","background":{"yes":true}}`, `bash: background got object {"yes":true}, expected JSON boolean true or false`},
		{`{"command":"touch ran","timeout_s":"120"}`, `bash: timeout_s got string "120", expected JSON integer`},
	}
	for _, c := range cases {
		_, err := r.RunShell(context.Background(), json.RawMessage(c.args))
		if err == nil || err.Error() != c.want {
			t.Errorf("%s answered %v, want %s", c.args, err, c.want)
		}
		if r.ShellBackground(json.RawMessage(c.args)) {
			t.Errorf("%s was read as a background call", c.args)
		}
	}
	if _, err := os.Stat(filepath.Join(base, "ran")); err == nil {
		t.Error("a refused bash call ran its command")
	}
	res, err := r.RunShell(context.Background(), json.RawMessage(`{"command":"touch ran","background":true}`))
	if err != nil || (res.ExitCode != nil && *res.ExitCode != 0) {
		t.Errorf("background true answered %v with %v", res.ExitCode, err)
	}
	if _, err := os.Stat(filepath.Join(base, "ran")); err != nil {
		t.Errorf("the command background true runs left no file: %v", err)
	}
}

// A field inside a list is named by its path, and the element shown is the one
// holding the value that failed.
func TestFieldErrorNamesAFieldInsideAList(t *testing.T) {
	var v struct {
		Questions []struct {
			Multi bool `json:"multi_select"`
		} `json:"questions"`
	}
	raw := json.RawMessage(`{"questions":[{"multi_select":true},{"multi_select":"True"}]}`)
	msg, ok := FieldError(raw, json.Unmarshal(raw, &v))
	// Newer Go releases put the element's index in the path, older ones leave it out.
	want := []string{
		`questions.multi_select got string "True", expected JSON boolean true or false`,
		`questions.1.multi_select got string "True", expected JSON boolean true or false`,
	}
	if !ok || (msg != want[0] && msg != want[1]) {
		t.Errorf("a bad multi_select was reported as %q, ok %v", msg, ok)
	}
}

func TestRunShellTruncation(t *testing.T) {
	r := testRoot(t, t.TempDir())
	r.OutputLimit = 1024
	res, err := r.RunShell(context.Background(), json.RawMessage(`{"command":"for i in $(seq 1 500); do echo line $i; done"}`))
	if err != nil {
		t.Fatal(err)
	}
	if !res.Truncated {
		t.Fatal("truncated flag not set")
	}
	if !strings.Contains(res.Output, "bytes omitted") {
		t.Errorf("output = %q", res.Output)
	}
	if !strings.Contains(res.Output, "line 1\n") || !strings.Contains(res.Output, "line 500") {
		t.Error("truncation must keep the head and the tail")
	}
}

func TestTruncateBoundaries(t *testing.T) {
	if got, tr := Truncate("short", 100); got != "short" || tr {
		t.Errorf("short input = %q %v", got, tr)
	}
	long := strings.Repeat("abcdefghij\n", 200)
	got, tr := Truncate(long, 300)
	if !tr {
		t.Fatal("long input not truncated")
	}
	if !strings.HasPrefix(got, "abcdefghij\n") || !strings.HasSuffix(got, "abcdefghij\n") {
		t.Errorf("cuts did not land on line boundaries: %q", got[:30])
	}
	unicodeText := strings.Repeat("こんにちは", 200)
	got, _ = Truncate(unicodeText, 300)
	if strings.Contains(got, "�") {
		t.Error("truncation split a rune")
	}
}

func TestLooksBinary(t *testing.T) {
	cases := []struct {
		in   []byte
		want bool
	}{
		{[]byte("plain text\n"), false},
		{[]byte("héllo wörld, still text"), false},
		{[]byte{'a', 0, 'b'}, true},
		{[]byte{0xff, 0xfe, 0xff, 0xfe}, true},
		{nil, false},
	}
	for _, tc := range cases {
		if got := looksBinary(tc.in); got != tc.want {
			t.Errorf("looksBinary(%q) = %v, want %v", tc.in, got, tc.want)
		}
	}
}

func TestSchemasMatchTheDescriptions(t *testing.T) {
	s := Schemas(Offer{Mode: config.WorkExecute, Ask: true, Agents: true, Message: true, Search: true, Schedule: true})
	names := []string{"read", "read_image", "grep", "web_search", "write", "edit", "remember", "schedule", "todo_write",
		"ask_user_question", "write_plan", "exit_plan_mode", "subagent", "send_message", "bash", "processes"}
	if len(s) != len(names) {
		t.Fatalf("got %d schemas, want %d", len(s), len(names))
	}
	for i, want := range names {
		if s[i].Function.Name != want {
			t.Errorf("schema %d = %q, want %q", i, s[i].Function.Name, want)
		}
		if s[i].Function.Description == "" {
			t.Errorf("%s has no description", want)
		}
		var params map[string]any
		if err := json.Unmarshal(s[i].Function.Parameters, &params); err != nil {
			t.Errorf("%s parameters do not parse: %v", want, err)
		}
		if params["additionalProperties"] != false {
			t.Errorf("%s allows extra properties", want)
		}
	}
}

func mustJSON(s string) string {
	b, _ := json.Marshal(s)
	return string(b)
}

func TestReadAttachment(t *testing.T) {
	dir := t.TempDir()
	text := filepath.Join(dir, "notes.md")
	if err := os.WriteFile(text, []byte("one\ntwo\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	got, err := ReadAttachment(text)
	if err != nil {
		t.Fatalf("read a text file: %v", err)
	}
	if got.Kind != "text" || got.Content != "one\ntwo\n" {
		t.Errorf("attached = %+v", got)
	}

	binary := filepath.Join(dir, "blob.bin")
	if err := os.WriteFile(binary, []byte{0x00, 0x01, 0x02, 0x03}, 0o644); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadAttachment(binary); err == nil {
		t.Error("a binary file was attached")
	}

	big := filepath.Join(dir, "big.txt")
	if err := os.WriteFile(big, bytes.Repeat([]byte("x"), MaxAttachment+1), 0o644); err != nil {
		t.Fatal(err)
	}
	if _, err := ReadAttachment(big); err == nil {
		t.Error("a file over the cap was attached")
	}

	if _, err := ReadAttachment("notes.md"); err == nil {
		t.Error("a relative path was attached")
	}
	if _, err := ReadAttachment(dir); err == nil {
		t.Error("a folder was attached")
	}

	// A png sniffs as an image, which is read as bytes rather than as text
	// and is left on disk for the file store to copy.
	png := filepath.Join(dir, "shot.png")
	if err := os.WriteFile(png, onePixelPNG(), 0o644); err != nil {
		t.Fatal(err)
	}
	image, err := ReadAttachment(png)
	if err != nil {
		t.Fatalf("attach a png: %v", err)
	}
	if image.Kind != "image" || image.Mime != "image/png" || image.Content != "" {
		t.Errorf("attached = %+v", image)
	}
}

// onePixelPNG is the smallest file that sniffs as a png.
func onePixelPNG() []byte {
	return []byte{
		0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a,
		0x00, 0x00, 0x00, 0x0d, 'I', 'H', 'D', 'R',
		0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
		0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
		0x89,
	}
}

func TestReplaceInFileChangesOneRun(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	target := filepath.Join(base, "hub.go")
	os.WriteFile(target, []byte("one\ntwo\nthree\n"), 0o640)

	res, err := r.ReplaceInFile(context.Background(),
		json.RawMessage(`{"path":"hub.go","old_string":"two","new_string":"TWO"}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.Output != "edited hub.go at line 2 (-1 +1)" {
		t.Errorf("output = %q", res.Output)
	}
	if res.Meta["added"] != 1 || res.Meta["removed"] != 1 {
		t.Errorf("meta = %v", res.Meta)
	}
	got, _ := os.ReadFile(target)
	if string(got) != "one\nTWO\nthree\n" {
		t.Errorf("file = %q", got)
	}
	info, _ := os.Stat(target)
	if info.Mode().Perm() != 0o640 {
		t.Errorf("mode = %v, want 0640 preserved", info.Mode().Perm())
	}
}

// A match that is not unique is the case the tool exists to refuse: replacing
// the first of several is a silent wrong edit.
func TestReplaceInFileRefusesAmbiguityAndMisses(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	original := "x = 1\ny = 2\nx = 1\n"
	target := filepath.Join(base, "twice.txt")
	os.WriteFile(target, []byte(original), 0o644)

	_, err := r.ReplaceInFile(context.Background(),
		json.RawMessage(`{"path":"twice.txt","old_string":"x = 1","new_string":"x = 9"}`))
	if err == nil || !strings.Contains(err.Error(), "appears 2 times in twice.txt, at lines 1 and 3") {
		t.Errorf("ambiguous match = %v", err)
	}
	_, err = r.ReplaceInFile(context.Background(),
		json.RawMessage(`{"path":"twice.txt","old_string":"z = 3","new_string":"z = 4"}`))
	if err == nil || !strings.Contains(err.Error(), "not in twice.txt") {
		t.Errorf("missing match = %v", err)
	}
	if got, _ := os.ReadFile(target); string(got) != original {
		t.Errorf("a refused edit still wrote: %q", got)
	}
}

func TestReplaceInFileRefusesWhatItCannotEdit(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	os.WriteFile(filepath.Join(base, "blob.bin"), []byte("a\x00b\x00c"), 0o644)
	os.WriteFile(filepath.Join(base, "ok.txt"), []byte("keep\n"), 0o644)

	cases := []struct {
		name, args, want string
	}{
		{"missing file", `{"path":"gone.txt","old_string":"a","new_string":"b"}`, "no such file"},
		{"binary", `{"path":"blob.bin","old_string":"a","new_string":"b"}`, "binary file"},
		{"no old_string", `{"path":"ok.txt","new_string":"b"}`, "needs old_string"},
		{"nothing to change", `{"path":"ok.txt","old_string":"keep","new_string":"keep"}`, "already what you asked for"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			_, err := r.ReplaceInFile(context.Background(), json.RawMessage(c.args))
			if err == nil || !strings.Contains(err.Error(), c.want) {
				t.Errorf("err = %v, want it to mention %q", err, c.want)
			}
		})
	}
}

// replace_all changes every occurrence and says where they were.
func TestReplaceInFileReplacesAll(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	target := filepath.Join(base, "twice.txt")
	os.WriteFile(target, []byte("x = 1\ny = 2\nx = 1\n"), 0o644)

	res, err := r.ReplaceInFile(context.Background(),
		json.RawMessage(`{"path":"twice.txt","old_string":"x = 1","new_string":"x = 9","replace_all":true}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.Output != "edited twice.txt in 2 places, at lines 1 and 3" {
		t.Errorf("output = %q", res.Output)
	}
	if got, _ := os.ReadFile(target); string(got) != "x = 9\ny = 2\nx = 9\n" {
		t.Errorf("file = %q", got)
	}
}

// Deleting a run of text is an edit with an empty new_string.
func TestReplaceInFileDeletes(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	target := filepath.Join(base, "list.txt")
	os.WriteFile(target, []byte("keep\ndrop\nkeep too\n"), 0o644)

	res, err := r.ReplaceInFile(context.Background(),
		json.RawMessage(`{"path":"list.txt","old_string":"drop\n","new_string":""}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(res.Output, "(-1 +0)") {
		t.Errorf("output = %q, want one line out and none in", res.Output)
	}
	if got, _ := os.ReadFile(target); string(got) != "keep\nkeep too\n" {
		t.Errorf("file = %q", got)
	}
}

// grep skips a link that leads out of the project, and no tool reaches the
// state directory even when the project contains it.
func TestToolsStayOutOfLinksAndTheStateDir(t *testing.T) {
	base := t.TempDir()
	outside := t.TempDir()
	os.WriteFile(filepath.Join(outside, "secret.txt"), []byte("needle outside\n"), 0o644)
	symlinkOut(t, filepath.Join(outside, "secret.txt"), filepath.Join(base, "link.txt"))
	os.WriteFile(filepath.Join(base, "inside.txt"), []byte("needle inside\n"), 0o644)
	state := filepath.Join(base, ".quecto-harness")
	os.MkdirAll(state, 0o700)
	os.WriteFile(filepath.Join(state, "token"), []byte("needle token\n"), 0o600)
	r := testRoot(t, base)
	r.Hide(state)

	res, err := r.Find(context.Background(), json.RawMessage(`{"text":"needle"}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(res.Output, "inside.txt") || strings.Contains(res.Output, "outside") || strings.Contains(res.Output, "token") {
		t.Errorf("grep = %q, want the file inside only", res.Output)
	}
	if _, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":".quecto-harness/token"}`)); err == nil || !strings.Contains(err.Error(), "state folder") {
		t.Errorf("read of the state dir = %v, want it refused", err)
	}
	if _, err := r.WriteFile(context.Background(), json.RawMessage(`{"path":".quecto-harness/allowlist.json","content":"{}"}`)); err == nil {
		t.Error("a write into the state dir was allowed")
	}
}

// With a read record, a file is changed only after it was read, and not once
// it has changed since. A new file needs no read.
func TestWritesNeedAFreshRead(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	r.Seen = NewSeen()
	target := filepath.Join(base, "file.txt")
	os.WriteFile(target, []byte("one\n"), 0o644)
	ctx := context.Background()

	edit := json.RawMessage(`{"path":"file.txt","old_string":"one","new_string":"two"}`)
	if _, err := r.ReplaceInFile(ctx, edit); err == nil || !strings.Contains(err.Error(), "has not been read") {
		t.Fatalf("edit before a read = %v", err)
	}
	if _, err := r.WriteFile(ctx, json.RawMessage(`{"path":"file.txt","content":"x"}`)); err == nil || !strings.Contains(err.Error(), "has not been read") {
		t.Fatalf("write over an unread file = %v", err)
	}
	if _, err := r.ReadFile(ctx, json.RawMessage(`{"path":"file.txt"}`)); err != nil {
		t.Fatal(err)
	}
	if _, err := r.ReplaceInFile(ctx, edit); err != nil {
		t.Fatalf("edit after a read = %v", err)
	}
	// The session's own edit keeps the record current.
	if _, err := r.ReplaceInFile(ctx, json.RawMessage(`{"path":"file.txt","old_string":"two","new_string":"three"}`)); err != nil {
		t.Fatalf("second edit = %v", err)
	}
	os.WriteFile(target, []byte("changed elsewhere, longer\n"), 0o644)
	if _, err := r.ReplaceInFile(ctx, json.RawMessage(`{"path":"file.txt","old_string":"changed","new_string":"x"}`)); err == nil || !strings.Contains(err.Error(), "changed since") {
		t.Fatalf("edit of a file changed since = %v", err)
	}
	if _, err := r.WriteFile(ctx, json.RawMessage(`{"path":"new.txt","content":"x"}`)); err != nil {
		t.Fatalf("a new file = %v", err)
	}
}

// A command whose output is cut saves all of it, and read and grep reach the
// saved file by the path the result names while the rest of the state
// directory stays out of reach.
func TestCutOutputIsSaved(t *testing.T) {
	base := t.TempDir()
	state := t.TempDir()
	r := testRoot(t, base)
	r.OutputLimit = 1024
	r.Hide(state)
	r.SpillTo(filepath.Join(state, "sessions", "s.files", "spill"))
	os.WriteFile(filepath.Join(state, "token"), []byte("secret\n"), 0o600)
	ctx := context.Background()

	res, err := r.RunShell(ctx, json.RawMessage(`{"command":"seq 1 5000"}`))
	if err != nil {
		t.Fatal(err)
	}
	m := regexp.MustCompile(`saved to (\S+):`).FindStringSubmatch(res.Output)
	if m == nil {
		t.Fatalf("the saved file is not named: %q", tail(res.Output, 200))
	}
	saved, _ := os.ReadFile(m[1])
	if !strings.HasPrefix(string(saved), "1\n2\n") || !strings.HasSuffix(string(saved), "4999\n5000\n") {
		t.Errorf("the saved file is not the whole output: %d bytes", len(saved))
	}
	got, err := r.ReadFile(ctx, json.RawMessage(`{"path":"`+m[1]+`","offset":2500,"limit":1}`))
	if err != nil || !strings.Contains(got.Output, "2500") {
		t.Errorf("read of the saved file = %q, %v", got.Output, err)
	}
	found, err := r.Find(ctx, json.RawMessage(`{"path":"`+m[1]+`","text":"4321"}`))
	if err != nil || !strings.Contains(found.Output, "4321") {
		t.Errorf("grep of the saved file = %q, %v", found.Output, err)
	}
	if _, err := r.ReadFile(ctx, json.RawMessage(`{"path":"`+filepath.Join(state, "token")+`"}`)); err == nil {
		t.Error("the rest of the state directory was readable")
	}

	short, err := r.RunShell(ctx, json.RawMessage(`{"command":"echo short"}`))
	if err != nil || strings.Contains(short.Output, "saved to") {
		t.Errorf("uncut output = %q, %v", short.Output, err)
	}
	if entries, _ := os.ReadDir(r.Spill); len(entries) != 1 {
		t.Errorf("spill folder holds %d files, want only the cut one", len(entries))
	}
}

// A CRLF file is matched with its endings folded, since read shows it with LF,
// and written back with CRLF throughout.
func TestReplaceInFileMatchesCRLF(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	target := filepath.Join(base, "win.txt")
	os.WriteFile(target, []byte("one\r\ntwo\r\nthree\r\n"), 0o644)

	res, err := r.ReplaceInFile(context.Background(),
		json.RawMessage(`{"path":"win.txt","old_string":"one\ntwo\n","new_string":"one\n2\nand a half\n"}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.Output != "edited win.txt at line 1 (-2 +3)" {
		t.Errorf("output = %q", res.Output)
	}
	if got, _ := os.ReadFile(target); string(got) != "one\r\n2\r\nand a half\r\nthree\r\n" {
		t.Errorf("file = %q", got)
	}
}

// A file past the snapshot limit is still edited.
func TestReplaceInFileEditsALargeFile(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	target := filepath.Join(base, "big.txt")
	big := strings.Repeat("filler line\n", snapshotLimit/12+10) + "needle\n"
	os.WriteFile(target, []byte(big), 0o644)

	if _, err := r.ReplaceInFile(context.Background(),
		json.RawMessage(`{"path":"big.txt","old_string":"needle","new_string":"found"}`)); err != nil {
		t.Fatal(err)
	}
	if got, _ := os.ReadFile(target); !strings.HasSuffix(string(got), "found\n") {
		t.Errorf("the edit did not land at the end of the file")
	}
}

// TestLimitBufferRenderCounts pins the byte count the model is told. Cutting
// once in the buffer and again in Truncate used to report only the second cut,
// which named 114631 bytes for a command that had produced 100 MB.
func TestLimitBufferRenderCounts(t *testing.T) {
	kept := func(s string) int {
		i := strings.Index(s, "\n... ")
		j := strings.Index(s, " bytes omitted ...\n")
		if i < 0 || j < 0 {
			t.Fatalf("no marker in %q", s)
		}
		n := 0
		if _, err := fmt.Sscanf(s[i+5:j], "%d", &n); err != nil {
			t.Fatal(err)
		}
		return len(s) - (j + len(" bytes omitted ...\n") - i) + n
	}

	// Small enough to survive whole: byte-exact, and no marker.
	b := newLimitBuffer(4096)
	b.Write([]byte("hello\nworld\n"))
	if got, tr := b.Render(4096); got != "hello\nworld\n" || tr {
		t.Errorf("small output = %q %v", got, tr)
	}

	// Past the limit but inside the buffer's window, and far past it: the
	// omitted count plus what survived must be the true total either way.
	for _, lines := range []int{30, 100000} {
		b := newLimitBuffer(4096)
		for i := 0; i < lines; i++ {
			b.Write([]byte(strings.Repeat("y", 999) + "\n"))
		}
		out, tr := b.Render(4096)
		if !tr {
			t.Fatalf("%d lines: not truncated", lines)
		}
		if got := kept(out); got != b.Total() {
			t.Errorf("%d lines: marker accounts for %d bytes, total is %d", lines, got, b.Total())
		}
	}
}

// TestReadFileLongLine covers a minified file, which is one line longer than
// any scan buffer. It used to fail the whole read with "bufio.Scanner: token
// too long", and worse, a long line just past the page silently ended the
// output as though the file had ended there.
func TestReadFileLongLine(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	long := strings.Repeat("m", 3<<20)

	// A long line inside the page: the read survives it and says what it cut.
	body := strings.Repeat("short\n", 10) + long + "\nafter\n"
	if err := os.WriteFile(filepath.Join(base, "early.txt"), []byte(body), 0o644); err != nil {
		t.Fatal(err)
	}
	res, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"early.txt"}`))
	if err != nil {
		t.Fatalf("a long line must not fail the read: %v", err)
	}
	if !strings.Contains(res.Output, "more bytes on this line") {
		t.Errorf("the clip was not named: %q", tail(res.Output, 120))
	}
	if len(res.Output) > 4*r.ReadLimit {
		t.Errorf("output is %d bytes, the clip did not bound it", len(res.Output))
	}

	// A long line just past the page must still be counted as more to come.
	var page strings.Builder
	for i := 1; i <= 400; i++ {
		fmt.Fprintf(&page, "line %d\n", i)
	}
	page.WriteString(long + "\n" + strings.Repeat("tail\n", 50))
	if err := os.WriteFile(filepath.Join(base, "late.txt"), []byte(page.String()), 0o644); err != nil {
		t.Fatal(err)
	}
	res, err = r.ReadFile(context.Background(), json.RawMessage(`{"path":"late.txt"}`))
	if err != nil {
		t.Fatal(err)
	}
	if !res.Truncated || !strings.Contains(res.Output, "use offset 401") {
		t.Fatalf("the rest of the file was not announced: %q", tail(res.Output, 120))
	}
	res, err = r.ReadFile(context.Background(), json.RawMessage(`{"path":"late.txt","offset":402,"limit":2}`))
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(res.Output, "   402\ttail") {
		t.Errorf("reading past the long line = %q", res.Output)
	}
}

// TestReadFileLineEndings keeps the reader on bufio.ScanLines behaviour.
func TestReadFileLineEndings(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	if err := os.WriteFile(filepath.Join(base, "crlf.txt"), []byte("one\r\ntwo\r\nthree"), 0o644); err != nil {
		t.Fatal(err)
	}
	res, err := r.ReadFile(context.Background(), json.RawMessage(`{"path":"crlf.txt"}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.Output != "     1\tone\n     2\ttwo\n     3\tthree\n" {
		t.Errorf("output = %q", res.Output)
	}
}

func tail(s string, n int) string {
	if len(s) > n {
		return "..." + s[len(s)-n:]
	}
	return s
}

func findTree(t *testing.T) *Runner {
	t.Helper()
	base := t.TempDir()
	files := map[string]string{
		"web/Chat.tsx":              "const line = 1\n<div class=\"chat-line\">\n",
		"web/Chat.css":              ".chat-line { color: red }\n",
		"web/Chat.module.css":       ".x {}\n",
		"web/other.tsx":             "nothing here\n",
		"node_modules/dep/index.js": "chat-line lives here too\n",
		"internal/thing.go":         "package thing\n\nfunc Chat() {}\n",
	}
	for name, body := range files {
		p := filepath.Join(base, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	r, err := NewRunner(base, config.Defaults())
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func find(t *testing.T, r *Runner, args string) string {
	t.Helper()
	res, err := r.Find(context.Background(), json.RawMessage(args))
	if err != nil {
		t.Fatalf("grep %s: %v", args, err)
	}
	// The output prints paths the way the platform does; the assertions are
	// written with forward slashes.
	return strings.ReplaceAll(res.Output, "\\", "/")
}

func TestFindTextIgnoresCaseAndIsLiteral(t *testing.T) {
	r := findTree(t)
	out := find(t, r, `{"text":"CHAT-LINE"}`)
	for _, want := range []string{"web/Chat.css:1:", "web/Chat.tsx:2:", "2 matches in 2 files"} {
		if !strings.Contains(out, want) {
			t.Errorf("output does not contain %q:\n%s", want, out)
		}
	}
	// Text that compiles is also read as an expression.
	if out := find(t, r, `{"text":"chat.line"}`); !strings.Contains(out, "2 matches") {
		t.Errorf("regex search did not match:\n%s", out)
	}
}

func TestFindTextMatchesAsWrittenWhenTheExpressionDoesNot(t *testing.T) {
	base := t.TempDir()
	body := "v := x[0] + y\nstrings.Repeat(s, 2)\nopen(\n"
	if err := os.WriteFile(filepath.Join(base, "a.go"), []byte(body), 0o644); err != nil {
		t.Fatal(err)
	}
	r, err := NewRunner(base, config.Defaults())
	if err != nil {
		t.Fatal(err)
	}
	for _, text := range []string{"x[0] + y", `strings\\.`, "open("} {
		if out := find(t, r, `{"text":"`+text+`"}`); !strings.Contains(out, "1 match in 1 file") {
			t.Errorf("%s did not match once:\n%s", text, out)
		}
	}
}

func TestFindSkipsInstalledCodeUntilNamed(t *testing.T) {
	r := findTree(t)
	out := find(t, r, `{"text":"chat-line"}`)
	if strings.Contains(out, "node_modules") == false || !strings.Contains(out, "passed over") {
		t.Errorf("the skip was not reported:\n%s", out)
	}
	if strings.Contains(out, "node_modules/dep/index.js") {
		t.Errorf("node_modules was searched without being named:\n%s", out)
	}
	named := find(t, r, `{"text":"chat-line","path":"node_modules"}`)
	if !strings.Contains(named, "node_modules/dep/index.js:1:") {
		t.Errorf("naming the folder did not search it:\n%s", named)
	}
	if strings.Contains(named, "passed over") {
		t.Errorf("a named path still reported a skip:\n%s", named)
	}
}

func TestFindKeepsSkippingUnderANamedPath(t *testing.T) {
	r := findTree(t)
	if err := os.MkdirAll(filepath.Join(r.Root, "web", "node_modules", "dep"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(r.Root, "web", "node_modules", "dep", "x.js"), []byte("chat-line\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	out := find(t, r, `{"text":"chat-line","path":"web"}`)
	if strings.Contains(out, "web/node_modules/dep/x.js") || !strings.Contains(out, "passed over node_modules") {
		t.Errorf("a named path searched installed code inside it:\n%s", out)
	}
	if !strings.Contains(out, "web/Chat.css:1:") {
		t.Errorf("the named path itself was not searched:\n%s", out)
	}
	inside := find(t, r, `{"text":"chat-line","path":"web/node_modules/dep"}`)
	if !strings.Contains(inside, "web/node_modules/dep/x.js:1:") {
		t.Errorf("a path inside a skipped folder was not searched:\n%s", inside)
	}
}

func TestFindRelatedFilesAreSiblingsOfAMatch(t *testing.T) {
	r := findTree(t)
	out := find(t, r, `{"text":"const line"}`)
	if !strings.Contains(out, "related files:") {
		t.Fatalf("no related files for a search in one file:\n%s", out)
	}
	for _, want := range []string{"web/Chat.css", "web/Chat.module.css"} {
		if !strings.Contains(out, want) {
			t.Errorf("related files omit %s:\n%s", want, out)
		}
	}
	if strings.Contains(out, "web/other.tsx") {
		t.Errorf("a file with another name was called related:\n%s", out)
	}
}

func TestFindRelatedIsSuppressedWhenTheSearchIsBroad(t *testing.T) {
	base := t.TempDir()
	for _, name := range []string{"a", "b", "c"} {
		if err := os.WriteFile(filepath.Join(base, name+".go"), []byte("hit\n"), 0o644); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(base, name+".css"), []byte("x\n"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	r, err := NewRunner(base, config.Defaults())
	if err != nil {
		t.Fatal(err)
	}
	if out := find(t, r, `{"text":"hit"}`); strings.Contains(out, "related files:") {
		t.Errorf("related files listed for a search in three files:\n%s", out)
	}
}

func TestFindByNameListsPaths(t *testing.T) {
	r := findTree(t)
	out := find(t, r, `{"name":"*.css"}`)
	if !strings.Contains(out, "web/Chat.css") || !strings.Contains(out, "2 files") {
		t.Errorf("name search did not list the stylesheets:\n%s", out)
	}
	if strings.Contains(out, ":1:") {
		t.Errorf("name search returned lines:\n%s", out)
	}
	if out := find(t, r, `{"name":"*.rs"}`); !strings.Contains(out, "no file named *.rs") {
		t.Errorf("a name that matches nothing did not say so:\n%s", out)
	}
}

func TestFindNameAndTextTogetherNarrow(t *testing.T) {
	r := findTree(t)
	out := find(t, r, `{"text":"chat-line","name":"*.css"}`)
	if !strings.Contains(out, "web/Chat.css:1:") || !strings.Contains(out, "1 match in 1 file") {
		t.Errorf("the name did not narrow the text search:\n%s", out)
	}
	if strings.Contains(out, "web/Chat.tsx:2:") {
		t.Errorf("a file outside the name pattern was searched:\n%s", out)
	}
}

func TestFindBadInput(t *testing.T) {
	r := findTree(t)
	if _, err := r.Find(context.Background(), json.RawMessage(`{}`)); err == nil {
		t.Error("grep with no name and no text was accepted")
	}
	if _, err := r.Find(context.Background(), json.RawMessage(`{"text":"x","path":"../outside"}`)); err == nil {
		t.Error("grep escaped the project")
	}
	if _, err := r.Find(context.Background(), json.RawMessage(`{"text":"x","path":"nope"}`)); err == nil {
		t.Error("grep accepted a path that does not exist")
	}
	// An argument of the wrong type names the field and what it takes.
	_, err := r.Find(context.Background(), json.RawMessage(`{"text":5}`))
	if err == nil || err.Error() != "grep: text got number 5, expected JSON string" {
		t.Errorf("a number in text was reported as %v", err)
	}
}

func TestFindClipsAndCaps(t *testing.T) {
	base := t.TempDir()
	long := "needle " + strings.Repeat("x", 900)
	var many strings.Builder
	for i := 0; i < 50; i++ {
		many.WriteString("needle\n")
	}
	if err := os.WriteFile(filepath.Join(base, "long.txt"), []byte(long+"\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(base, "many.txt"), []byte(many.String()), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(base, "bin.dat"), []byte("needle\x00needle"), 0o644); err != nil {
		t.Fatal(err)
	}
	r, err := NewRunner(base, config.Defaults())
	if err != nil {
		t.Fatal(err)
	}
	out := find(t, r, `{"text":"needle"}`)
	for _, line := range strings.Split(out, "\n") {
		if len(line) > findLineClip+64 {
			t.Errorf("a result line was not clipped: %d bytes", len(line))
		}
	}
	if strings.Count(out, "many.txt:") > findMaxPerFile+1 {
		t.Errorf("the per-file cap did not hold:\n%s", out)
	}
	if strings.Contains(out, "bin.dat") {
		t.Errorf("a binary file was searched:\n%s", out)
	}
}

// A turn is sent the tools it offers and no others, so a session that cannot
// run an agent is never handed the schema for it.
func TestSchemasFollowTheOffer(t *testing.T) {
	names := func(o Offer) []string {
		var out []string
		for _, s := range Schemas(o) {
			out = append(out, s.Function.Name)
		}
		return out
	}
	base := []string{"read", "read_image", "grep", "write", "edit", "todo_write", "bash", "processes"}
	optional := map[string]Offer{
		"ask_user_question": {Mode: config.WorkExecute, Ask: true},
		"subagent":          {Mode: config.WorkExecute, Agents: true},
		"send_message":      {Mode: config.WorkExecute, Message: true},
		"web_search":        {Mode: config.WorkExecute, Search: true},
		"schedule":          {Mode: config.WorkExecute, Schedule: true},
	}

	none := names(Offer{Mode: config.WorkExecute})
	if len(none) != len(base) {
		t.Errorf("an empty offer sent %v, want %v", none, base)
	}
	for _, want := range base {
		if !slices.Contains(none, want) {
			t.Errorf("an empty offer left out %s, which every session has", want)
		}
	}
	// Asking a person also sends remember and the plan tools, since each puts a card to one.
	for name, only := range optional {
		got := names(only)
		if !slices.Contains(got, name) {
			t.Errorf("%s was offered and not sent: %v", name, got)
		}
		extra := 1
		if name == "ask_user_question" {
			extra = 4
		}
		if len(got) != len(base)+extra {
			t.Errorf("offering %s sent %v", name, got)
		}
	}

	all := names(Offer{Mode: config.WorkExecute, Ask: true, Agents: true, Message: true, Search: true, Schedule: true})
	if len(all) != len(base)+len(optional)+3 {
		t.Errorf("every offer sent %v", all)
	}
	// The order the model sees is the order they are declared, whichever are
	// left out.
	if !slices.IsSorted([]int{indexOf(all, "read"), indexOf(all, "bash")}) {
		t.Errorf("the order moved: %v", all)
	}
}

func indexOf(in []string, want string) int {
	for i, v := range in {
		if v == want {
			return i
		}
	}
	return -1
}

// Every mode sends the same tools, so a mode switch keeps the head of the
// prompt. What a mode runs is narrower: plan mode runs no tool that writes a
// file, and is the only mode that runs write_plan and exit_plan_mode.
func TestSchemasAreTheSameInEveryMode(t *testing.T) {
	every := Offer{Ask: true, Agents: true, Message: true, Search: true}
	plan, exec := every, every
	plan.Mode, exec.Mode = config.WorkPlan, config.WorkExecute

	if !slices.Equal(Names(plan), Names(exec)) {
		t.Errorf("plan sent %v, execute sent %v", Names(plan), Names(exec))
	}
	for _, name := range []string{"write", "edit", "todo_write"} {
		if plan.InMode(name) || !exec.InMode(name) {
			t.Errorf("%s runs in plan %v, in execute %v", name, plan.InMode(name), exec.InMode(name))
		}
	}
	for _, name := range []string{"write_plan", "exit_plan_mode"} {
		if !plan.InMode(name) || exec.InMode(name) {
			t.Errorf("%s runs in plan %v, in execute %v", name, plan.InMode(name), exec.InMode(name))
		}
	}
	if !(Offer{Mode: config.WorkExecute}).InMode("subagent") {
		t.Error("subagent left the mode when the offer left it out")
	}
}

// A tool the toolset withholds is neither sent nor run, whatever the mode
// runs. An empty set stands at full.
func TestTheToolsetWithholdsItsTools(t *testing.T) {
	names := func(o Offer) []string {
		var out []string
		for _, s := range Schemas(o) {
			out = append(out, s.Function.Name)
		}
		return out
	}

	minimal := Offer{Set: config.ToolsetMinimal, Mode: config.WorkExecute}
	want := []string{"read", "write", "edit", "bash", "processes"}
	if !slices.Equal(names(minimal), want) {
		t.Errorf("minimal sent %v, want %v", names(minimal), want)
	}
	for _, withheld := range []string{"grep", "web_search", "remember", "todo_write", "ask_user_question", "subagent"} {
		if minimal.InSet(withheld) {
			t.Errorf("%s escaped the minimal toolset", withheld)
		}
	}

	// A tool the mode withholds stays withheld in the full toolset, and a tool
	// the full toolset offers is offered in execute.
	full := Offer{Set: config.ToolsetFull, Mode: config.WorkExecute, Ask: true, Message: true}
	if full.InMode("write_plan") || !full.InSet("read") {
		t.Errorf("full offer: write_plan in mode %v, read in set %v", full.InMode("write_plan"), full.InSet("read"))
	}
	if !InSet(config.ToolsetFull, nil, "send_message") {
		t.Error("InSet answered against the wrong list")
	}
	if !InSet("", nil, "grep") {
		t.Error("an empty set withheld the full toolset")
	}
}

// A model writes arguments in the order the schema lists them, and the file
// panel can only draw a write once it has the path, so path comes first.
func TestWriteSchemasListThePathFirst(t *testing.T) {
	for _, tool := range Schemas(Offer{Mode: config.WorkExecute}) {
		name := tool.Function.Name
		if name != "write" && name != "edit" {
			continue
		}
		raw := string(tool.Function.Parameters)
		path := strings.Index(raw, `"path"`)
		other := strings.Index(raw, `"content"`)
		if name == "edit" {
			other = strings.Index(raw, `"old_string"`)
		}
		if path == -1 || other == -1 || path > other {
			t.Errorf("%s lists its properties as %s, want path first", name, raw)
		}
	}
}

// A subagent run is filed under the title its call gives, so the call cannot
// leave it out.
func TestSubagentRequiresATitle(t *testing.T) {
	for _, tool := range Schemas(Offer{Mode: config.WorkExecute, Agents: true}) {
		if tool.Function.Name != "subagent" {
			continue
		}
		var params struct {
			Properties map[string]map[string]any `json:"properties"`
			Required   []string                  `json:"required"`
		}
		if err := json.Unmarshal(tool.Function.Parameters, &params); err != nil {
			t.Fatal(err)
		}
		if params.Properties["title"]["type"] != "string" {
			t.Errorf("title is %v, want a string", params.Properties["title"])
		}
		if !slices.Equal(params.Required, []string{"agent", "title", "task"}) {
			t.Errorf("required = %v, want agent, title and task", params.Required)
		}
		return
	}
	t.Fatal("no subagent schema was offered")
}

func TestReadImage(t *testing.T) {
	r := testRoot(t, t.TempDir())
	png := []byte{0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 'I', 'H', 'D', 'R'}
	if err := os.WriteFile(filepath.Join(r.Root, "sub", "shot.png"), png, 0o644); err != nil {
		t.Fatal(err)
	}
	// The name says image and the bytes do not, which is what is believed.
	if err := os.WriteFile(filepath.Join(r.Root, "fake.png"), []byte("hello"), 0o644); err != nil {
		t.Fatal(err)
	}

	res, err := r.ReadImage(context.Background(), json.RawMessage(`{"path":"sub/shot.png"}`))
	if err != nil {
		t.Fatal(err)
	}
	if res.Image == nil || res.Image.Mime != "image/png" || res.Image.Bytes != len(png) || res.Image.Path != "sub/shot.png" {
		t.Fatalf("image = %+v", res.Image)
	}
	if res.Output != "sub/shot.png, PNG, 1 KB." {
		t.Errorf("output = %q", res.Output)
	}

	for _, c := range []struct{ path, says string }{
		{"fake.png", "not a PNG, JPEG, GIF or WebP"},
		{"file.txt", "use read"},
		{"sub", "is a directory"},
		{"gone.png", "no such file"},
	} {
		raw, _ := json.Marshal(ReadImageArgs{Path: c.path})
		if _, err := r.ReadImage(context.Background(), raw); err == nil || !strings.Contains(err.Error(), c.says) {
			t.Errorf("%s: err = %v, want it to say %q", c.path, err, c.says)
		}
	}
}

// A list of replacements is made in order in one write. One that does not
// match is reported by number and the rest still land.
func TestReplaceInFileAppliesAListAndReportsMisses(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	target := filepath.Join(base, "a.go")
	os.WriteFile(target, []byte("one\ntwo\nthree\nfour\n"), 0o644)

	res, err := r.ReplaceInFile(context.Background(), json.RawMessage(`{"path":"a.go","edits":[
		{"old_string":"one","new_string":"ONE"},
		{"old_string":"missing","new_string":"x"},
		{"old_string":"ONE\ntwo","new_string":"ONE\nTWO"},
		{"old_string":"four","new_string":"four"}]}`))
	if err != nil {
		t.Fatal(err)
	}
	if got, _ := os.ReadFile(target); string(got) != "ONE\nTWO\nthree\nfour\n" {
		t.Errorf("file = %q", got)
	}
	for _, want := range []string{"edited a.go: 2 of 4 replacements applied", "not applied:\n2: old_string is not in a.go"} {
		if !strings.Contains(res.Output, want) {
			t.Errorf("output %q does not say %q", res.Output, want)
		}
	}
	if res.Meta["added"] != 2 || res.Meta["removed"] != 2 {
		t.Errorf("meta = %v", res.Meta)
	}

	// When nothing matches the file is left alone and the call fails.
	_, err = r.ReplaceInFile(context.Background(), json.RawMessage(`{"path":"a.go","edits":[
		{"old_string":"nope","new_string":"x"},{"old_string":"three\nthree","new_string":"x"}]}`))
	if err == nil || !strings.Contains(err.Error(), "no replacement was applied to a.go:\n1: ") {
		t.Errorf("err = %v", err)
	}
	if got, _ := os.ReadFile(target); string(got) != "ONE\nTWO\nthree\nfour\n" {
		t.Errorf("a failed call changed the file to %q", got)
	}
}

// A CRLF file takes replacements copied from what read showed, with LF.
func TestReplaceInFileKeepsCRLFAcrossAList(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	target := filepath.Join(base, "w.txt")
	os.WriteFile(target, []byte("a\r\nb\r\nc\r\n"), 0o644)
	if _, err := r.ReplaceInFile(context.Background(), json.RawMessage(`{"path":"w.txt","edits":[
		{"old_string":"a\nb","new_string":"A\nB"},{"old_string":"c","new_string":"C\nD"}]}`)); err != nil {
		t.Fatal(err)
	}
	if got, _ := os.ReadFile(target); string(got) != "A\r\nB\r\nC\r\nD\r\n" {
		t.Errorf("file = %q", got)
	}
}

// A file shown by a printing command in bash counts as read, so the edit
// after it is taken. Other arguments, and other commands, record nothing.
func TestShellPrintCountsAsRead(t *testing.T) {
	base := t.TempDir()
	r := testRoot(t, base)
	r.Seen = NewSeen()
	for _, name := range []string{"a.go", "b.go", "c.go", "d.go"} {
		os.WriteFile(filepath.Join(base, name), []byte("x\n"), 0o644)
	}
	r.NoteShellReads(`cd sub; sed -n '1,20p' a.go | grep x && head -n 5 "b.go"; ls c.go`)

	read := func(name string) bool {
		info, _ := os.Stat(filepath.Join(base, name))
		path, _ := r.resolve(name)
		seen, _ := r.Seen.check(path, info)
		return seen
	}
	if !read("a.go") || !read("b.go") {
		t.Error("a file printed by sed or head was not counted as read")
	}
	if read("c.go") || read("d.go") {
		t.Error("a file ls named, or one nothing named, was counted as read")
	}
	if got := shellSegments(`FOO=1 cat 'a b' x\ y`); len(got) != 1 || strings.Join(got[0], "|") != "FOO=1|cat|a b|x y" {
		t.Errorf("segments = %q", got)
	}
}

// A write outside the project lands. The saved output folder is not outside.
func TestWriteOutsideTheProject(t *testing.T) {
	base, other := t.TempDir(), t.TempDir()
	r := testRoot(t, base)
	r.SpillTo(filepath.Join(other, "spill"))
	target := filepath.Join(other, "out", "file.txt")
	raw, _ := json.Marshal(WriteFileArgs{Path: target, Content: "one\n"})
	if _, err := r.WriteFile(context.Background(), raw); err != nil {
		t.Fatal(err)
	}
	if got, _ := os.ReadFile(target); string(got) != "one\n" {
		t.Errorf("file = %q", got)
	}
	if !r.Outside(target) || r.Outside(filepath.Join(other, "spill", "x.txt")) {
		t.Error("Outside got the written file or the saved output folder wrong")
	}
}

func TestReadAttachmentMedia(t *testing.T) {
	dir := t.TempDir()
	write := func(name string, data []byte) string {
		p := filepath.Join(dir, name)
		if err := os.WriteFile(p, data, 0o644); err != nil {
			t.Fatal(err)
		}
		return p
	}
	zip := append([]byte("PK\x03\x04"), make([]byte, 64)...)
	cases := []struct {
		name string
		data []byte
		kind string
		mime string
	}{
		{"paper.pdf", []byte("%PDF-1.7\n"), "document", "application/pdf"},
		{"Notes.DOCX", zip, "document", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"},
		{"deck.pptx", zip, "document", "application/vnd.openxmlformats-officedocument.presentationml.presentation"},
		{"sheet.xlsx", zip, "document", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"},
		{"clip.mp4", append([]byte{0, 0, 0, 0x20}, []byte("ftypisom\x00\x00\x02\x00")...), "video", "video/mp4"},
		{"clip.mov", append([]byte{0, 0, 0, 0x14}, []byte("ftypqt  ")...), "video", "video/quicktime"},
		{"old.mov", append([]byte{0, 0, 0, 0x08}, []byte("wide")...), "video", "video/quicktime"},
		{"clip.mkv", []byte{0x1a, 0x45, 0xdf, 0xa3, 0x01}, "video", "video/x-matroska"},
		{"clip.webm", []byte{0x1a, 0x45, 0xdf, 0xa3, 0x01}, "video", "video/webm"},
	}
	for _, tc := range cases {
		got, err := ReadAttachment(write(tc.name, tc.data))
		if err != nil {
			t.Errorf("%s: %v", tc.name, err)
			continue
		}
		if got.Kind != tc.kind || got.Mime != tc.mime || got.Content != "" || got.Bytes != len(tc.data) {
			t.Errorf("%s: got %+v", tc.name, got)
		}
	}

	// The extension alone is not enough: text named .pdf is read as text,
	// and a zip that is not named as an Office file is refused as before.
	if got, err := ReadAttachment(write("fake.pdf", []byte("hello\n"))); err != nil || got.Kind != "text" {
		t.Errorf("text named .pdf: %+v %v", got, err)
	}
	if _, err := ReadAttachment(write("archive.zip", zip)); err == nil {
		t.Error("a zip was attached")
	}
}

// A custom toolset offers what was picked, with the partners of linked tools,
// in the order tools are sent.
func TestPick(t *testing.T) {
	got, err := Pick([]string{"bash", "read"})
	if err != nil || !slices.Equal(got, []string{"read", "bash", "processes"}) {
		t.Fatalf("Pick = %v, %v", got, err)
	}
	o := Offer{Set: config.ToolsetCustom, Custom: got, Mode: config.WorkExecute}
	if !slices.Equal(Names(o), got) || o.InSet("write") {
		t.Errorf("offer sends %v", Names(o))
	}
	if _, err := Pick([]string{"teleport"}); err == nil {
		t.Error("an unknown tool was accepted")
	}
}
