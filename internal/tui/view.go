package tui

import (
	"fmt"
	"io"
	"strings"
	"unicode/utf8"
)

const (
	reset  = "\x1b[0m"
	bold   = "\x1b[1m"
	dim    = "\x1b[2m"
	red    = "\x1b[31m"
	green  = "\x1b[32m"
	yellow = "\x1b[33m"
	blue   = "\x1b[34m"
	cyan   = "\x1b[36m"
	edge   = "\x1b[38;5;110m"
)

// logo is drawn above the input of a conversation with no rows yet.
var logo = []string{
	"█▀▀█ █  █ █▀▀ █▀▀ ▀▀█▀ █▀▀█",
	"█  █ █  █ █▀▀ █     █  █  █",
	"▀▀▀▀ ▀▀▀▀ ▀▀▀ ▀▀▀   ▀  ▀▀▀▀",
}

const placeholder = `Ask anything... "What is the test stack of this project?"`

// draw paints one frame at a size. A live conversation keeps the input at the
// bottom; an empty one centres it under the logo.
func draw(out io.Writer, m *Model, w, h int, editing bool, input string, over *palette) int {
	if w < 20 {
		w = 20
	}
	if h < 8 {
		h = 8
	}
	if over != nil {
		frame := []string{header(*m, w)}
		frame = append(frame, paletteFrame(*over, w, h-1)...)
		for i := 0; i < h; i++ {
			var s string
			if i < len(frame) {
				s = frame[i]
			}
			fmt.Fprintf(out, "\x1b[%d;1H", i+1)
			writeLine(out, s, w)
		}
		io.WriteString(out, "\x1b[?25l")
		return 0
	}
	bw := w
	if bw > 88 {
		bw = 88
	}
	left := max(2, (w-bw)/2)
	field, crow, ccol := inputBox(*m, bw, editing, input)
	box := prefixBox(field, left)
	start := 0
	var frame []string
	if empty(*m) {
		frame = emptyFrame(m, w, h, box)
	} else {
		transRows := h - 1 - len(box)
		if transRows < 1 {
			transRows = 1
		}
		lines := transcript(*m, w)
		start = m.Scroll
		if m.Follow || start > len(lines)-transRows {
			start = len(lines) - transRows
		}
		if start < 0 {
			start = 0
		}
		m.Scroll = start
		frame = []string{header(*m, w)}
		for i := start; i < start+transRows; i++ {
			if i < len(lines) {
				frame = append(frame, lines[i])
				continue
			}
			frame = append(frame, "")
		}
		m.BoxTop = len(frame) + 1
		frame = append(frame, box...)
	}
	m.BoxRows, m.CursorRow, m.CursorCol = len(box), crow, ccol
	// Every row is placed absolutely, so a frame never scrolls the screen.
	for i := 0; i < h; i++ {
		var s string
		if i < len(frame) {
			s = frame[i]
		}
		fmt.Fprintf(out, "\x1b[%d;1H", i+1)
		writeLine(out, s, w)
	}
	// The cursor is the terminal's own, so a selection does not copy it.
	if m.BoxRows > 0 {
		y := clamp(m.BoxTop+m.CursorRow, 1, h)
		fmt.Fprintf(out, "\x1b[%d;%dH\x1b[?25h", y, left+3+m.CursorCol)
		return start
	}
	io.WriteString(out, "\x1b[?25l")
	return start
}

// empty reports a conversation with nothing to show.
func empty(m Model) bool {
	return len(m.Items) == 0 && m.Perm == nil && m.Question == nil && m.Notice == ""
}

// emptyFrame centres the logo and the input box, both in the middle column.
func emptyFrame(m *Model, w, h int, box []string) []string {
	showLogo := w >= utf8.RuneCountInString(logo[0])+2
	logoRows := 0
	if showLogo {
		logoRows = len(logo) + 1
	}
	above := (h - 1 - logoRows - len(box)) / 2
	if above < 0 {
		above = 0
	}
	out := []string{header(*m, w)}
	for i := 0; i < above; i++ {
		out = append(out, "")
	}
	if showLogo {
		for _, l := range logo {
			out = append(out, centre(dim+l+reset, w))
		}
	}
	out = append(out, "")
	m.BoxTop = len(out) + 1
	out = append(out, box...)
	for i := 0; i < above; i++ {
		out = append(out, "")
	}
	return out
}

// prefixBox indents a whole box, so its frame keeps one width on any screen.
func prefixBox(box []string, n int) []string {
	if n <= 0 {
		return box
	}
	out := make([]string, len(box))
	pad := strings.Repeat(" ", n)
	for i, l := range box {
		out[i] = pad + l
	}
	return out
}

func centre(s string, w int) string {
	pad := (w - utf8.RuneCountInString(strip(s))) / 2
	if pad < 0 {
		pad = 0
	}
	return strings.Repeat(" ", pad) + s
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

// header is the session tab and its button, both against the left edge.
func header(m Model, w int) string {
	dot := green + "●" + reset
	if !m.Connection {
		dot = red + "○" + reset
	}
	tab := m.Title
	if tab == "" {
		tab = " Session"
	}
	tab = clip(tab, max(4, w/2))
	left := dot + " " + bold + "\x1b[4m" + tab + reset + "   " + dim + "+ " + reset + "New session"
	state := m.Status
	if state == "" {
		state = "idle"
	}
	if m.NCtx > 0 {
		state += fmt.Sprintf(" · %d%%", m.Fill*100/m.NCtx)
	}
	return clip(left, max(1, w-len(state)-3)) + "   " + dim + state + reset
}

// transcript builds the scrollable rows, with any waiting card after them.
func transcript(m Model, w int) []string {
	var lines []string
	for _, it := range m.Items {
		lines = append(lines, itemLines(it, w)...)
		lines = append(lines, "")
	}
	if len(lines) == 0 {
		lines = append(lines, "")
	}
	lines = append(lines, dockLines(m, w)...)
	return lines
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

// inputBox is the input zone: a highlighted block whose field grows with the
// text, what the session runs with underneath, and the keys outside it.
func inputBox(m Model, w int, editing bool, input string) ([]string, int, int) {
	inner := max(1, w-4)
	tone := edge
	if editing {
		tone = green
	}
	empty := input == ""
	text := input
	if empty {
		text = placeholder
	}
	rows := wrap(text, max(1, inner-2))
	if len(rows) == 0 {
		rows = []string{""}
	}
	clipped := false
	if len(rows) > 16 {
		rows = rows[len(rows)-16:]
		clipped = true
	}
	bar := tone + "┃" + reset
	line := func(s string) string {
		pad := inner - utf8.RuneCountInString(strip(s))
		if pad < 0 {
			pad = 0
		}
		if utf8.RuneCountInString(strip(s)) > inner {
			s = clip(s, inner)
			pad = 0
		}
		return bar + " " + s + strings.Repeat(" ", pad) + " "
	}
	out := make([]string, 0, len(rows)+4)
	for i, r := range rows {
		if clipped && i == 0 {
			r = "… " + r
		}
		content := r
		if empty {
			content = dim + r + reset
		}
		out = append(out, line(content))
	}
	col := 0
	if !empty {
		col = utf8.RuneCountInString(rows[len(rows)-1])
	}
	row := len(rows) - 1

	mode := "EXECUTE"
	if m.Mode == "plan" {
		mode = "PLAN"
	}
	model := m.Model
	if model == "" {
		model = "no model"
	}
	preset := m.Effort
	if preset == "" {
		preset = "auto"
	}
	meta := blue + mode + reset + dim + " │ " + reset + model + dim + " │ " + reset + yellow + preset + reset
	out = append(out, bar+" ")
	out = append(out, line(meta))
	out = append(out, tone+strings.Repeat("▔", w))

	tail := shortProject(m.Project, w/3)
	right := "ctrl+x commands"
	gap := w - utf8.RuneCountInString(strip(tail)) - len(right) - 2
	if gap < 1 {
		gap = 1
	}
	footer := dim + " " + tail + strings.Repeat(" ", gap) + right + " " + reset
	return append(out, footer), row, col
}

// command is one palette entry. The run side owns what it does.
type command struct {
	Category string
	Name     string
	run      func() bool
}

// palette is the command window: what was typed, the highlighted row and the
// entries left after the filter.
type palette struct {
	Query  string
	Cursor int
	Items  []command
}

// paletteFrame draws the command window against the left edge.
func paletteFrame(p palette, w, h int) []string {
	bw := w - 4
	if bw > 64 {
		bw = 64
	}
	if bw < 20 {
		bw = 20
	}
	pad := "  "
	head := "▌ Search commands"
	if p.Query != "" {
		head = "▌ " + p.Query
	}
	esc := "esc"
	gap := bw - utf8.RuneCountInString(strip(head)) - len(esc) - 1
	if gap < 1 {
		gap = 1
	}
	out := []string{"", pad + " " + bold + head + reset + strings.Repeat(" ", gap) + dim + esc + reset, ""}
	if len(p.Items) == 0 {
		out = append(out, pad+"  "+dim+"No command matches"+reset)
		return out
	}
	last := ""
	for i, it := range p.Items {
		if i >= h-len(out)-2 {
			break
		}
		if it.Category != last {
			last = it.Category
			out = append(out, pad+"  "+dim+it.Category+reset)
		}
		name := " " + it.Name
		if i == p.Cursor {
			name = edge + "▌" + reset + bold + it.Name + reset
		}
		s := pad + "  " + name
		if clipW := bw - 4; utf8.RuneCountInString(strip(s)) > clipW+4 {
			s = clip(s, clipW+4)
		}
		out = append(out, s)
	}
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
