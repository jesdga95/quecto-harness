package tui

import (
	"fmt"
	"io"
	"strings"
	"unicode/utf8"
)

const (
	reset   = "\x1b[0m"
	bold    = "\x1b[1m"
	dim     = "\x1b[2m"
	red     = "\x1b[31m"
	green   = "\x1b[32m"
	yellow  = "\x1b[33m"
	blue    = "\x1b[34m"
	cyan    = "\x1b[36m"
	inverse = "\x1b[7m"
)

// logo is drawn when a conversation has no rows yet.
var logo = []string{
	"█▀▀█ █  █ █▀▀ █▀▀ ▀▀█▀ █▀▀█",
	"█  █ █  █ █▀▀ █     █  █  █",
	"▀▀▀▀ ▀▀▀▀ ▀▀▀ ▀▀▀   ▀  ▀▀▀▀",
}

// draw paints one frame at a size. Long content is wrapped and the transcript
// is cut to the rows the frame leaves.
func draw(out io.Writer, m *Model, w, h int, editing bool, input string) int {
	if w < 20 {
		w = 20
	}
	if h < 8 {
		h = 8
	}
	body := composer(*m, w, editing, input)
	transRows := h - 1 - len(body)
	if transRows < 1 {
		transRows = 1
	}
	lines := transcript(*m, w)
	start := m.Scroll
	if m.Follow || start > len(lines)-transRows {
		start = len(lines) - transRows
	}
	if start < 0 {
		start = 0
	}
	m.Scroll = start
	frame := []string{header(*m, w)}
	for i := start; i < start+transRows; i++ {
		if i < len(lines) {
			frame = append(frame, lines[i])
			continue
		}
		frame = append(frame, "")
	}
	frame = append(frame, body...)
	// Every row is placed absolutely, so a frame never scrolls the screen.
	for i := 0; i < h; i++ {
		var s string
		if i < len(frame) {
			s = frame[i]
		}
		fmt.Fprintf(out, "\x1b[%d;1H", i+1)
		writeLine(out, s, w)
	}
	io.WriteString(out, "\x1b[?25l")
	return start
}

// writeLine writes one clipped row, erasing what the previous frame left.
func writeLine(out io.Writer, s string, w int) {
	if utf8.RuneCountInString(strip(s)) > w {
		s = clip(s, w)
	}
	io.WriteString(out, s)
	if pad := w - utf8.RuneCountInString(strip(s)); pad > 0 {
		io.WriteString(out, strings.Repeat(" ", pad))
	}
	io.WriteString(out, "\x1b[K")
}

// header is the session tab and the new-session button.
func header(m Model, w int) string {
	dot := green + "●" + reset
	if !m.Connection {
		dot = red + "○" + reset
	}
	tab := " " + m.Title
	if tab == " " {
		tab = " Session"
	}
	tab = clip(tab, w/2)
	right := dim + "＋ " + reset + "New session"
	left := dot + "\x1b[48;5;236m " + bold + tab + reset + "\x1b[0m"
	pad := w - utf8.RuneCountInString(strip(left)) - utf8.RuneCountInString(strip(right))
	if pad < 1 {
		pad = 1
	}
	return left + strings.Repeat(" ", pad) + right
}

// transcript builds the scrollable rows. It is the welcome block on a fresh
// conversation, or every item followed by any waiting card.
func transcript(m Model, w int) []string {
	if len(m.Items) == 0 && m.Perm == nil && m.Question == nil {
		return welcome(m, w)
	}
	var lines []string
	for _, it := range m.Items {
		lines = append(lines, itemLines(it, w)...)
		lines = append(lines, "")
	}
	lines = append(lines, dockLines(m, w)...)
	return lines
}

// welcome fills a conversation that has no rows.
func welcome(m Model, w int) []string {
	var out []string
	out = append(out, "", "")
	if w >= utf8.RuneCountInString(logo[0])+2 {
		pad := strings.Repeat(" ", max(0, (w-utf8.RuneCountInString(logo[0]))/2))
		for _, l := range logo {
			out = append(out, pad+dim+l+reset)
		}
	} else {
		out = append(out, dim+"  quecto"+reset)
	}
	out = append(out, "", "", "")
	out = append(out, dim+"  A quiet session. Press Enter to ask anything."+reset)
	return out
}

func itemLines(it Item, w int) []string {
	var out []string
	switch it.Kind {
	case itemUser:
		who := ""
		if it.Agent != "" {
			who = dim + " (" + it.Agent + ")" + reset
		}
		if it.Steer {
			who += dim + " steered" + reset
		}
		out = append(out, cyan+bold+"❯ "+reset+cyan+clip(firstLine(it.Text), w-2)+reset+who)
		for _, l := range wrap(dropFirst(it.Text), w-2) {
			out = append(out, "  "+l)
		}
	case itemAssistant:
		for _, l := range wrap(it.Text, w-2) {
			out = append(out, "  "+l)
		}
	case itemReasoning:
		out = append(out, dim+"… "+reset+dim+clip(firstLine(it.Text), w-3)+reset)
		for _, l := range wrap(dropFirst(it.Text), w-4) {
			out = append(out, dim+"    "+l+reset)
		}
	case itemTool:
		mark := yellow + "●" + reset
		state := ""
		if it.Running {
			state = dim + " running" + reset
		}
		out = append(out, mark+" "+bold+clip(it.Name, w-4)+reset+dim+" "+clip(oneLine(it.Args), max(1, w/3))+reset+state)
		if it.Output != "" {
			body := lines(it.Output)
			if len(body) > 8 {
				body = append(body[:8], dim+fmt.Sprintf("… %d more lines", len(body)-8)+reset)
			}
			for _, l := range body {
				out = append(out, dim+"  │ "+reset+clip(l, w-4))
			}
		}
		if it.Exit != nil && *it.Exit != 0 {
			out = append(out, red+"  │ exit "+fmt.Sprint(*it.Exit)+reset)
		}
		if it.Truncated {
			out = append(out, dim+"  │ output cut"+reset)
		}
	case itemPermission:
		out = append(out, yellow+"⚿ "+clip(it.Name+" "+it.Text, w-2)+reset+dim+" "+it.Outcome+reset)
	case itemCompaction:
		out = append(out, dim+"─── "+clip(it.Text, w-5)+" ───"+reset)
	case itemStatus:
		out = append(out, dim+clip(it.Text, w-2)+reset)
	case itemProc:
		out = append(out, blue+"▸ shell "+clip(it.ID, 10)+reset+dim+" "+it.Text+reset)
		for _, l := range lines2(it.Output, 6) {
			out = append(out, dim+"  │ "+clip(l, w-4)+reset)
		}
	case itemReport:
		out = append(out, green+"▸ "+clip(it.Name+" "+it.Text, w-2)+reset)
	}
	return out
}

func dockLines(m Model, w int) []string {
	var out []string
	if m.Question != nil {
		out = append(out, "")
		out = append(out, bold+yellow+"⚿ Question"+reset)
		for _, l := range wrap(m.Question.Ask, w-2) {
			out = append(out, "  "+l)
		}
		for i, o := range m.Question.Option {
			out = append(out, fmt.Sprintf("  %s%d)%s %s", yellow, i+1, reset, o))
		}
		out = append(out, dim+"  Enter picks the first, or type an answer"+reset)
	}
	if m.Perm != nil {
		out = append(out, "")
		who := "Wants"
		if m.Perm.Agent != "" {
			who = m.Perm.Agent + " wants"
		}
		out = append(out, bold+yellow+"⚿ "+clip(who+" to run", w)+reset)
		if m.Perm.Description != "" {
			out = append(out, dim+"  "+clip(m.Perm.Description, w-2)+reset)
		}
		for _, l := range wrap(m.Perm.Command, w-2) {
			out = append(out, "  "+l)
		}
		keys := "  Enter once"
		if m.Perm.Tool == "bash" || strings.HasPrefix(m.Perm.Tool, "mcp__") {
			keys += " · a always"
		}
		keys += " · d deny"
		out = append(out, dim+keys+reset)
	}
	if m.Notice != "" {
		out = append(out, "", red+clip(m.Notice, w)+reset)
	}
	return out
}

func composer(m Model, w int, editing bool, input string) []string {
	var out []string
	for _, s := range m.Steers {
		out = append(out, dim+"⏳ queued: "+clip(s.Text, w-10)+reset)
	}
	edge := dim
	if editing {
		edge = green
	}
	inner := max(1, w-4)
	line := clip(input, inner)
	if !editing && line == "" {
		line = dim + clip(`Ask anything... "What is the test stack of this project?"`, inner) + reset
	}
	top := edge + "┌" + strings.Repeat("─", max(0, w-2)) + "┐" + reset
	mid := edge + "│ " + reset + line
	if pad := inner - utf8.RuneCountInString(strip(line)); pad > 0 {
		mid += strings.Repeat(" ", pad)
	}
	mid += " " + edge + "│" + reset
	bot := edge + "└" + strings.Repeat("─", max(0, w-2)) + "┘" + reset
	out = append(out, top, mid, bot)

	build := "Build"
	if m.Agent != "" {
		build += " · " + m.Agent
	}
	if m.Effort != "" {
		build += " · " + m.Effort
	}
	out = append(out, dim+"  "+build+reset)

	state := m.Status
	if state == "" {
		state = "idle"
	}
	left := dim + state + reset
	if m.NCtx > 0 {
		left += dim + fmt.Sprintf(" · ctx %d%%", m.Fill*100/m.NCtx) + reset
	}
	mode := "EXECUTE"
	if m.Mode == "plan" {
		mode = "PLAN"
	}
	tag := " NORMAL "
	if editing {
		tag = " INSERT "
	}
	right := inverse + tag + reset + "  " + blue + mode + reset
	gap := w - utf8.RuneCountInString(strip(left)) - utf8.RuneCountInString(strip(right))
	if gap < 1 {
		gap = 1
	}
	out = append(out, left+strings.Repeat(" ", gap)+right)

	tail := shortProject(m.Project, max(8, w/2))
	if tail != "" {
		tail += "   "
	}
	tail += "enter type · j/k scroll · p plan · q quit"
	out = append(out, dim+clip(tail, w)+reset)
	return out
}

// shortProject trims the project path to its last folders.
func shortProject(p string, w int) string {
	if p == "" {
		return ""
	}
	parts := strings.Split(strings.TrimRight(p, "/"), "/")
	if len(parts) > 3 {
		parts = parts[len(parts)-2:]
		parts[0] = "…/" + parts[0]
	}
	s := strings.Join(parts, "/")
	return clip(s, w)
}

func wrap(s string, w int) []string {
	if w < 1 {
		w = 1
	}
	var out []string
	for _, para := range strings.Split(s, "\n") {
		para = strings.ReplaceAll(para, "\t", "  ")
		for utf8.RuneCountInString(para) > w {
			cut := runeCut(para, w)
			out = append(out, para[:cut])
			para = strings.TrimLeft(para[cut:], " ")
		}
		out = append(out, para)
	}
	return out
}

func runeCut(s string, w int) int {
	n := 0
	for i := range s {
		if n == w {
			return i
		}
		n++
	}
	return len(s)
}

func clip(s string, w int) string {
	if w < 1 {
		return ""
	}
	if utf8.RuneCountInString(strip(s)) <= w {
		return s
	}
	plain := strip(s)
	cut := runeCut(plain, max(0, w-1))
	return plain[:cut] + "…"
}

// strip removes ANSI sequences so widths count visible runes.
func strip(s string) string {
	var b strings.Builder
	in := false
	for _, r := range s {
		if in {
			if r == 'm' || r == 'K' {
				in = false
			}
			continue
		}
		if r == '\x1b' {
			in = true
			continue
		}
		b.WriteRune(r)
	}
	return b.String()
}

func firstLine(s string) string {
	if i := strings.IndexByte(s, '\n'); i >= 0 {
		return s[:i]
	}
	return s
}

func dropFirst(s string) string {
	if i := strings.IndexByte(s, '\n'); i >= 0 {
		return s[i+1:]
	}
	return ""
}

func lines(s string) []string {
	return strings.Split(strings.TrimRight(s, "\n"), "\n")
}

func lines2(s string, n int) []string {
	l := lines(s)
	if len(l) > n {
		return l[len(l)-n:]
	}
	return l
}

func oneLine(s string) string {
	s = strings.ReplaceAll(s, "\n", " ")
	return strings.Join(strings.Fields(s), " ")
}

func max(a, b int) int {
	if a > b {
		return a
	}
	return b
}
