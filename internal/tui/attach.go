package tui

import (
	"context"
	"encoding/base64"
	"fmt"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"time"
)

// pendingAttach is a local file or clipboard image queued on the current draft.
type pendingAttach struct {
	Tag     string // e.g. "[Image 1]" or "[File 1]"
	Name    string // display filename
	Path    string // absolute local path sent to /api/sessions/{id}/message
	IsImage bool
}

var imageExts = map[string]bool{
	".png":  true,
	".jpg":  true,
	".jpeg": true,
	".webp": true,
	".gif":  true,
	".bmp":  true,
	".tiff": true,
	".tif":  true,
}

func isImagePath(p string) bool {
	return imageExts[strings.ToLower(filepath.Ext(p))]
}

// extractDroppedPaths checks whether a bracketed paste consists solely of one
// or more existing local file paths (such as files dragged from Finder into a
// terminal). Returns nil when the paste is ordinary text.
func extractDroppedPaths(paste string) []string {
	trimmed := strings.TrimSpace(paste)
	if trimmed == "" || strings.Contains(trimmed, "\n") {
		// Multi-line text is almost always code/prose, not a Finder drop.
		// Still allow newline-separated file:// URIs if every line is a file.
		if !strings.Contains(trimmed, "\n") {
			return nil
		}
	}
	tokens := splitShellPaths(trimmed)
	if len(tokens) == 0 {
		return nil
	}
	var out []string
	for _, tok := range tokens {
		p := normalizeDroppedPath(tok)
		if p == "" {
			return nil
		}
		info, err := os.Stat(p)
		if err != nil || info.IsDir() {
			return nil
		}
		abs, err := filepath.Abs(p)
		if err == nil {
			p = abs
		}
		out = append(out, p)
	}
	return out
}

func normalizeDroppedPath(tok string) string {
	tok = strings.TrimSpace(tok)
	if tok == "" {
		return ""
	}
	if strings.HasPrefix(tok, "file://") {
		if u, err := url.Parse(tok); err == nil && u.Path != "" {
			tok = u.Path
		}
	}
	if strings.HasPrefix(tok, "~/") {
		if h, err := os.UserHomeDir(); err == nil {
			tok = filepath.Join(h, tok[2:])
		}
	}
	if !filepath.IsAbs(tok) {
		return ""
	}
	return tok
}

// splitShellPaths splits space-separated shell-escaped paths (handling "\ ",
// single quotes and double quotes as terminals format dragged files).
func splitShellPaths(s string) []string {
	var out []string
	var cur strings.Builder
	var quote rune
	escaped := false
	inTok := false
	for _, r := range s {
		switch {
		case escaped:
			cur.WriteRune(r)
			escaped = false
			inTok = true
		case quote == '\'':
			if r == '\'' {
				quote = 0
			} else {
				cur.WriteRune(r)
			}
		case quote == '"':
			if r == '"' {
				quote = 0
			} else if r == '\\' {
				escaped = true
			} else {
				cur.WriteRune(r)
			}
		case r == '\\':
			escaped = true
			inTok = true
		case r == '\'' || r == '"':
			quote = r
			inTok = true
		case r == ' ' || r == '\t' || r == '\n' || r == '\r':
			if inTok {
				out = append(out, cur.String())
				cur.Reset()
				inTok = false
			}
		default:
			cur.WriteRune(r)
			inTok = true
		}
	}
	if inTok {
		out = append(out, cur.String())
	}
	return out
}

// readClipboardImage reads raw PNG image bytes from the host clipboard using
// built-in OS tools (osascript/sips on macOS, wl-paste/xclip on Linux,
// PowerShell on Windows).
func readClipboardImage(ctx context.Context) (string, []byte, bool) {
	cctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	switch runtime.GOOS {
	case "darwin":
		return readMacClipboardImage(cctx)
	case "linux":
		return readLinuxClipboardImage(cctx)
	case "windows":
		return readWindowsClipboardImage(cctx)
	default:
		return "", nil, false
	}
}

func readWindowsClipboardImage(ctx context.Context) (string, []byte, bool) {
	tmp, err := os.CreateTemp("", "quecto-clip-*.png")
	if err != nil {
		return "", nil, false
	}
	tmpPath := tmp.Name()
	tmp.Close()
	defer os.Remove(tmpPath)
	script := fmt.Sprintf(
		`Add-Type -AssemblyName System.Windows.Forms; $img = [System.Windows.Forms.Clipboard]::GetImage(); if ($img -ne $null) { $img.Save('%s', [System.Drawing.Imaging.ImageFormat]::Png); Write-Output 'ok' }`,
		strings.ReplaceAll(tmpPath, "'", "''"),
	)
	out, err := exec.CommandContext(ctx, "powershell", "-NoProfile", "-Command", script).Output()
	if err != nil || strings.TrimSpace(string(out)) != "ok" {
		return "", nil, false
	}
	data, err := os.ReadFile(tmpPath)
	if err != nil || len(data) == 0 {
		return "", nil, false
	}
	return "clipboard.png", data, true
}

func readMacClipboardImage(ctx context.Context) (string, []byte, bool) {
	// Fast path if pngpaste is installed.
	if bin, err := exec.LookPath("pngpaste"); err == nil {
		if data, err := exec.CommandContext(ctx, bin, "-").Output(); err == nil && len(data) > 0 {
			return "clipboard.png", data, true
		}
	}
	tmp, err := os.CreateTemp("", "quecto-clip-*")
	if err != nil {
		return "", nil, false
	}
	tmpPath := tmp.Name()
	tmp.Close()
	defer os.Remove(tmpPath)

	// Try PNG first, then JPEG, then TIFF (converted to PNG via built-in sips).
	for _, spec := range []struct {
		asClass string
		ext     string
		convert bool
	}{
		{"«class PNGf»", ".png", false},
		{"JPEG picture", ".jpg", false},
		{"TIFF picture", ".tiff", true},
	} {
		script := fmt.Sprintf(
			`try
set imgData to the clipboard as %s
set outFile to open for access POSIX file %q with write permission
set eof outFile to 0
write imgData to outFile
close access outFile
return "ok"
on error
return "no"
end try`, spec.asClass, tmpPath)
		out, err := exec.CommandContext(ctx, "osascript", "-e", script).Output()
		if err != nil || strings.TrimSpace(string(out)) != "ok" {
			continue
		}
		if spec.convert {
			pngPath := tmpPath + ".png"
			defer os.Remove(pngPath)
			if exec.CommandContext(ctx, "sips", "-s", "format", "png", tmpPath, "--out", pngPath).Run() == nil {
				if data, err := os.ReadFile(pngPath); err == nil && len(data) > 0 {
					return "clipboard.png", data, true
				}
			}
		}
		if data, err := os.ReadFile(tmpPath); err == nil && len(data) > 0 {
			return "clipboard" + spec.ext, data, true
		}
	}
	return "", nil, false
}

func readLinuxClipboardImage(ctx context.Context) (string, []byte, bool) {
	if bin, err := exec.LookPath("wl-paste"); err == nil {
		if data, err := exec.CommandContext(ctx, bin, "--no-newline", "--type", "image/png").Output(); err == nil && len(data) > 0 {
			return "clipboard.png", data, true
		}
	}
	if bin, err := exec.LookPath("xclip"); err == nil {
		if data, err := exec.CommandContext(ctx, bin, "-selection", "clipboard", "-t", "image/png", "-o").Output(); err == nil && len(data) > 0 {
			return "clipboard.png", data, true
		}
	}
	return "", nil, false
}

// readClipboardFile checks if the file manager copied a file reference to the
// clipboard (Finder Cmd+C on macOS, Nautilus/Dolphin Ctrl+C text/uri-list on Linux).
func readClipboardFile(ctx context.Context) (string, bool) {
	cctx, cancel := context.WithTimeout(ctx, 2*time.Second)
	defer cancel()
	switch runtime.GOOS {
	case "darwin":
		out, err := exec.CommandContext(cctx, "osascript", "-e", `try
return POSIX path of (the clipboard as «class furl»)
on error
return ""
end try`).Output()
		if err != nil {
			return "", false
		}
		p := strings.TrimSpace(string(out))
		if p == "" {
			return "", false
		}
		if info, err := os.Stat(p); err == nil && !info.IsDir() {
			return p, true
		}
	case "linux":
		var raw []byte
		if bin, err := exec.LookPath("wl-paste"); err == nil {
			raw, _ = exec.CommandContext(cctx, bin, "--no-newline", "--type", "text/uri-list").Output()
		}
		if len(raw) == 0 {
			if bin, err := exec.LookPath("xclip"); err == nil {
				raw, _ = exec.CommandContext(cctx, bin, "-selection", "clipboard", "-t", "text/uri-list", "-o").Output()
			}
		}
		for _, line := range strings.Split(string(raw), "\n") {
			p := normalizeDroppedPath(line)
			if p != "" {
				if info, err := os.Stat(p); err == nil && !info.IsDir() {
					return p, true
				}
			}
		}
	}
	return "", false
}

func readClipboardText(ctx context.Context) (string, bool) {
	cctx, cancel := context.WithTimeout(ctx, 2*time.Second)
	defer cancel()
	switch runtime.GOOS {
	case "darwin":
		if out, err := exec.CommandContext(cctx, "pbpaste").Output(); err == nil && len(out) > 0 {
			return string(out), true
		}
	case "linux":
		if bin, err := exec.LookPath("wl-paste"); err == nil {
			if out, err := exec.CommandContext(cctx, bin, "--no-newline").Output(); err == nil && len(out) > 0 {
				return string(out), true
			}
		}
		if bin, err := exec.LookPath("xclip"); err == nil {
			if out, err := exec.CommandContext(cctx, bin, "-selection", "clipboard", "-o").Output(); err == nil && len(out) > 0 {
				return string(out), true
			}
		}
		if bin, err := exec.LookPath("xsel"); err == nil {
			if out, err := exec.CommandContext(cctx, bin, "--clipboard", "--output").Output(); err == nil && len(out) > 0 {
				return string(out), true
			}
		}
	case "windows":
		if out, err := exec.CommandContext(cctx, "powershell", "-NoProfile", "-Command", "Get-Clipboard -Raw").Output(); err == nil && len(out) > 0 {
			return string(out), true
		}
	}
	return "", false
}

// writeClipboardText copies plain text to the host clipboard using built-in
// OS tools (pbcopy on macOS, wl-copy/xclip/xsel on Linux, clip on Windows).
func writeClipboardText(ctx context.Context, text string) bool {
	if text == "" {
		return false
	}
	if ctx == nil {
		ctx = context.Background()
	}
	cctx, cancel := context.WithTimeout(ctx, 2*time.Second)
	defer cancel()
	runPipe := func(name string, args ...string) bool {
		bin, err := exec.LookPath(name)
		if err != nil {
			return false
		}
		cmd := exec.CommandContext(cctx, bin, args...)
		cmd.Stdin = strings.NewReader(text)
		return cmd.Run() == nil
	}
	switch runtime.GOOS {
	case "darwin":
		return runPipe("pbcopy")
	case "linux":
		if runPipe("wl-copy") {
			return true
		}
		if runPipe("xclip", "-selection", "clipboard") {
			return true
		}
		return runPipe("xsel", "--clipboard", "--input")
	case "windows":
		return runPipe("clip")
	}
	return false
}

// encodeBase64 encodes bytes for POST /api/fs/paste.
func encodeBase64(b []byte) string {
	return base64.StdEncoding.EncodeToString(b)
}

var attachTagRe = regexp.MustCompile(`\[(Image|File) \d+\]`)

// attachRuneSpans returns all [Image N] / [File N] token spans as [lo, hi)
// rune offsets inside input.
func attachRuneSpans(input string) [][2]int {
	byteLocs := attachTagRe.FindAllStringIndex(input, -1)
	if len(byteLocs) == 0 {
		return nil
	}
	out := make([][2]int, 0, len(byteLocs))
	for _, loc := range byteLocs {
		lo := len([]rune(input[:loc[0]]))
		hi := lo + len([]rune(input[loc[0]:loc[1]]))
		out = append(out, [2]int{lo, hi})
	}
	return out
}

// attachSpanTouchingBack returns the [lo, hi) rune span of an attachment token
// if cursor sits at its end or inside it, so one Backspace removes the whole
// token atomically.
func attachSpanTouchingBack(input string, cursor int) (int, int, bool) {
	for _, sp := range attachRuneSpans(input) {
		if cursor > sp[0] && cursor <= sp[1] {
			return sp[0], sp[1], true
		}
	}
	return 0, 0, false
}

// attachSpanTouchingForward returns the [lo, hi) rune span of an attachment
// token if cursor sits at its start or inside it, so one Delete removes the
// whole token atomically.
func attachSpanTouchingForward(input string, cursor int) (int, int, bool) {
	for _, sp := range attachRuneSpans(input) {
		if cursor >= sp[0] && cursor < sp[1] {
			return sp[0], sp[1], true
		}
	}
	return 0, 0, false
}

// stepOverAttach moves cursor by dir (-1 or +1) while jumping cleanly over
// [Image N] / [File N] tokens as single atomic units.
func stepOverAttach(input string, cursor, dir int) int {
	n := len([]rune(input))
	next := clamp(cursor+dir, 0, n)
	for _, sp := range attachRuneSpans(input) {
		if next > sp[0] && next < sp[1] {
			if dir < 0 {
				return sp[0]
			}
			return sp[1]
		}
	}
	return next
}

// styleComposerSelected paints one composer visual line with a high-contrast
// reverse highlight over the selected rune range [selLo, selHi).
func styleComposerSelected(s string, lineStart, selLo, selHi int, th Theme) string {
	runes := []rune(s)
	n := len(runes)
	lo := clamp(selLo-lineStart, 0, n)
	hi := clamp(selHi-lineStart, 0, n)
	if lo >= hi {
		return styleComposerText(s, th)
	}
	var b strings.Builder
	if lo > 0 {
		b.WriteString(styleComposerText(string(runes[:lo]), th))
	}
	b.WriteString("\x1b[7m" + th.Edge + string(runes[lo:hi]) + "\x1b[27m" + reset)
	if hi < n {
		b.WriteString(styleComposerText(string(runes[hi:]), th))
	}
	return b.String()
}

// styleComposerText highlights [Image N] and [File N] attachment badges inside
// the composer line without changing its visible column width.
func styleComposerText(s string, th Theme) string {
	if !strings.Contains(s, "[") {
		return th.Text + s + reset
	}
	locs := attachTagRe.FindAllStringIndex(s, -1)
	if len(locs) == 0 {
		return th.Text + s + reset
	}
	var b strings.Builder
	prev := 0
	for _, loc := range locs {
		if loc[0] > prev {
			b.WriteString(th.Text + s[prev:loc[0]])
		}
		// High-contrast badge matching OpenCode's [Image 1] pill.
		b.WriteString(th.BgSelect + bold + th.Warn + s[loc[0]:loc[1]] + boldOff + reset)
		prev = loc[1]
	}
	if prev < len(s) {
		b.WriteString(th.Text + s[prev:])
	}
	b.WriteString(reset)
	return b.String()
}
