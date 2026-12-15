package tui

import (
	"fmt"
	"io"
	"strings"
	"unicode/utf8"
)

const (
	reset = "\x1b[0m"
	bold  = "\x1b[1m"
	dim   = "\x1b[2m"
)

// Theme is one colour set. BgCode, BgThink, BgUser and BgCard separate a tool
// block, a thought, a person's message and a waiting card from the prose.
type Theme struct {
	Name    string
	Edge    string
	Teal    string
	Vivid   string
	Mid     string
	Muted   string
	Warn    string
	Red     string
	Ok      string
	Accent  string
	BgCode  string
	BgThink string
	BgUser  string
	BgCard  string
}

var themes = []Theme{
	{
		Name: "basalt",
		Edge: "\x1b[38;5;180m", Teal: "\x1b[38;5;144m", Vivid: "\x1b[38;5;220m",
		Mid: "\x1b[38;5;178m", Muted: "\x1b[38;5;95m", Warn: "\x1b[38;5;214m",
		Red: "\x1b[38;5;167m", Ok: "\x1b[38;5;108m", Accent: "\x1b[38;5;180m",
		BgCode: "\x1b[48;5;236m", BgThink: "\x1b[48;5;235m",
		BgUser: "\x1b[48;5;237m", BgCard: "\x1b[48;5;237m",
	},
	{
		Name: "quecto",
		Edge: "\x1b[38;5;110m", Teal: "\x1b[38;5;73m", Vivid: "\x1b[38;5;51m",
		Mid: "\x1b[38;5;45m", Muted: "\x1b[38;5;37m", Warn: "\x1b[33m",
		Red: "\x1b[31m", Ok: "\x1b[32m", Accent: "\x1b[34m",
		BgCode: "\x1b[48;5;236m", BgThink: "\x1b[48;5;235m",
		BgUser: "\x1b[48;5;237m", BgCard: "\x1b[48;5;237m",
	},
}

func themeByName(name string) Theme {
	for _, t := range themes {
		if t.Name == name {
			return t
		}
	}
	return themes[0]
}

const placeholder = `Ask anything... "What is the test stack of this project?"`

// draw paints one frame at a size. A live conversation keeps the input at the
// bottom; an empty one centres it.
func draw(out io.Writer, m *Model, w, h int, editing bool, input string, over *palette, phase int, th Theme) int {
	if w < 20 {
		w = 20
	}
	if h < 8 {
		h = 8
	}
	if over != nil {
		frame := paletteFrame(*over, w, h, th)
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
	bw := w - 6
	left := 3
	if empty(*m) {
		bw = min(w-4, 88)
		left = max(1, (w-bw)/2)
	}
	card := m.Perm != nil || m.Question != nil
	field, crow, ccol := inputBox(*m, bw, editing, input, phase, th, card)
	box := prefixBox(field, left)
	start := 0
	var frame []string
	if empty(*m) {
		frame = emptyFrame(m, w, h, box)
	} else {
		transRows := h - len(box)
		if transRows < 1 {
			transRows = 1
		}
		lines := transcript(*m, w, th)
		start = m.Scroll
		if m.Follow || start > len(lines)-transRows {
			start = len(lines) - transRows
		}
		if start < 0 {
			start = 0
		}
		m.Scroll = start
		for i := start; i < start+transRows; i++ {
			if i < len(lines) {
				frame = append(frame, "  "+lines[i])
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

// emptyFrame centres the input box alone.
func emptyFrame(m *Model, w, h int, box []string) []string {
	above := (h - len(box)) / 2
	if above < 0 {
		above = 0
	}
	out := []string{}
	for i := 0; i < above; i++ {
		out = append(out, "")
	}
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

// span paints a block on a background, padded to the frame. Lines already
// clipped elsewhere are cut again here.
func span(lines []string, bg string, w int) []string {
	if bg == "" || len(lines) == 0 {
		return lines
	}
	inner := max(1, w-4)
	out := make([]string, len(lines))
	for i, l := range lines {
		if utf8.RuneCountInString(strip(l)) > inner {
			l = clip(l, inner)
		}
		pad := inner - utf8.RuneCountInString(strip(l))
		out[i] = bg + " " + l + strings.Repeat(" ", pad) + " " + reset
	}
	return out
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

// transcript builds the scrollable rows, with any waiting card after them.
func transcript(m Model, w int, th Theme) []string {
	var lines []string
	for _, it := range m.Items {
		bg := ""
		switch it.Kind {
		case itemUser, itemReport:
			bg = th.BgUser
		case itemReasoning:
			bg = th.BgThink
		case itemTool, itemProc:
			bg = th.BgCode
		}
		body := itemLines(it, w, th)
		if bg != "" {
			// The block owns a blank row above and below it, so the
			// background reads as one card, not one stripe per row.
			body = append([]string{""}, append(body, "")...)
			lines = append(lines, span(body, bg, w)...)
			lines = append(lines, "")
			continue
		}
		lines = append(lines, body...)
		lines = append(lines, "")
	}
	if len(lines) == 0 {
		lines = append(lines, "")
	}
	for _, block := range dockBlocks(m, w, th) {
		block = append([]string{""}, append(block, "")...)
		lines = append(lines, span(block, th.BgCard, w)...)
	}
	if m.Notice != "" {
		lines = append(lines, "", th.Red+clip(m.Notice, w)+reset)
	}
	return lines
}

func itemLines(it Item, w int, th Theme) []string {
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
		out = append(out, th.Accent+bold+"❯ "+reset+th.Accent+clip(firstLine(it.Text), w-2)+reset+who)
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
		mark := th.Warn + "●" + reset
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
			out = append(out, th.Red+"  │ exit "+fmt.Sprint(*it.Exit)+reset)
		}
		if it.Truncated {
			out = append(out, dim+"  │ output cut"+reset)
		}
	case itemPermission:
		out = append(out, th.Warn+"⚿ "+clip(it.Name+" "+it.Text, w-2)+reset+dim+" "+it.Outcome+reset)
	case itemCompaction:
		out = append(out, dim+"─── "+clip(it.Text, w-5)+" ───"+reset)
	case itemStatus:
		out = append(out, dim+clip(it.Text, w-2)+reset)
	case itemProc:
		out = append(out, th.Accent+"▸ shell "+clip(it.ID, 10)+reset+dim+" "+it.Text+reset)
		for _, l := range lines2(it.Output, 6) {
			out = append(out, dim+"  │ "+clip(l, w-4)+reset)
		}
	}
	return out
}

// dockBlocks is the waiting question and permission as separate blocks.
func dockBlocks(m Model, w int, th Theme) [][]string {
	var blocks [][]string
	if m.Question != nil {
		var b []string
		b = append(b, bold+th.Warn+"⚿ Question"+reset)
		for _, l := range wrap(m.Question.Ask, w-2) {
			b = append(b, "  "+l)
		}
		for i, o := range m.Question.Option {
			mark := "  "
			if i == clamp(m.QIdx, 0, len(m.Question.Option)-1) {
				mark = th.Warn + "▌ " + reset
			}
			b = append(b, fmt.Sprintf("%s%d) %s", mark, i+1, o))
		}
		b = append(b, dim+"  ↑↓ pick · Enter answers, or type your own"+reset)
		blocks = append(blocks, b)
	}
	if m.Perm != nil {
		var b []string
		who := "Wants"
		if m.Perm.Agent != "" {
			who = m.Perm.Agent + " wants"
		}
		b = append(b, bold+th.Warn+"⚿ "+clip(who+" to run", w)+reset)
		if m.Perm.Description != "" {
			b = append(b, dim+"  "+clip(m.Perm.Description, w-2)+reset)
		}
		for _, l := range wrap(m.Perm.Command, w-2) {
			b = append(b, "  "+l)
		}
		acts := []string{"once"}
		if m.Perm.Tool == "bash" || strings.HasPrefix(m.Perm.Tool, "mcp__") {
			acts = append(acts, "always")
		}
		acts = append(acts, "deny")
		sel := clamp(m.PermIdx, 0, len(acts)-1)
		for i, a := range acts {
			mark := "  "
			if i == sel {
				mark = th.Warn + "▌ " + reset
			}
			b = append(b, mark+a)
		}
		b = append(b, dim+"  ↑↓ pick · Enter answers"+reset)
		blocks = append(blocks, b)
	}
	return blocks
}

// inputBox is the input zone: a highlighted block whose field grows with the
// text, what the session runs with underneath, and the keys outside it.
func inputBox(m Model, w int, editing bool, input string, phase int, th Theme, card bool) ([]string, int, int) {
	inner := max(1, w-4)
	bg := ""
	if card {
		bg = th.BgCard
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
	line := func(s string, i int) string {
		pad := inner - utf8.RuneCountInString(strip(s))
		if pad < 0 {
			pad = 0
		}
		if utf8.RuneCountInString(strip(s)) > inner {
			s = clip(s, inner)
			pad = 0
		}
		return bg + toneFor(m, phase, i, th) + "┃" + reset + " " + s + strings.Repeat(" ", pad) + " "
	}
	title := statusLabel(m.Status)
	top := bg + toneFor(m, phase, 0, th) + strings.Repeat("─", max(0, w-len(title)-2)) + " " + bold + title + reset
	out := make([]string, 0, len(rows)+5)
	out = append(out, top)
	for i, r := range rows {
		if clipped && i == 0 {
			r = "… " + r
		}
		content := r
		if empty {
			content = dim + r + reset
		}
		out = append(out, line(content, i+1))
	}
	col := 0
	if !empty {
		col = utf8.RuneCountInString(rows[len(rows)-1])
	}
	row := len(rows)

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
	meta := th.Accent + mode + reset + dim + " │ " + reset + model + dim + " │ " + reset + th.Warn + preset + reset
	out = append(out, bg+toneFor(m, phase, len(rows)+1, th)+"┃"+reset+" ")
	out = append(out, line(meta, len(rows)+2))
	out = append(out, bg+toneFor(m, phase, len(rows)+3, th)+strings.Repeat("▔", w)+reset)

	tail := shortProject(m.Project, w/4)
	right := "shift+tab plan   ctrl+s sessions   ctrl+x commands"
	gap := w - utf8.RuneCountInString(strip(tail)) - len(right) - 2
	if gap < 1 {
		gap = 1
	}
	out = append(out, dim+" "+tail+strings.Repeat(" ", gap)+right+" "+reset)
	out = append(out, "")
	return out, row, col
}

// statusLabel is what the input corner names the turn is doing.
func statusLabel(status string) string {
	switch status {
	case "thinking":
		return "THINKING"
	case "streaming":
		return "WRITING"
	case "running":
		return "CODING"
	case "waiting":
		return "WAITING"
	case "loading":
		return "LOADING"
	case "compacting":
		return "COMPACTING"
	}
	return "QUECTO"
}

// toneFor is the box colour for one row. Thinking and coding run a colour wave
// down the frame, writing runs it slower, and waiting pulses flat.
func toneFor(m Model, phase, row int, th Theme) string {
	switch m.Status {
	case "thinking", "running":
		return wave(phase+row, th)
	case "streaming":
		return wave(phase/3+row, th)
	case "loading", "compacting":
		return wave(phase/2+row, th)
	case "waiting":
		if (phase/4)%2 == 0 {
			return th.Vivid
		}
		return th.Edge
	}
	return th.Teal
}

func wave(p int, th Theme) string {
	const period = 14
	x := p % period
	if x > period/2 {
		x = period - x
	}
	switch {
	case x >= 5:
		return th.Vivid
	case x >= 3:
		return th.Mid
	}
	return th.Muted
}

// command is one palette entry. The run side owns what it does.
type command struct {
	Category string
	Name     string
	run      func() bool
}

// palette is a window over a list: what was typed, the highlighted row and
// the entries left after the filter.
type palette struct {
	Title  string
	Query  string
	Cursor int
	Items  []command
}

// paletteFrame draws a list window against the left edge.
func paletteFrame(p palette, w, h int, th Theme) []string {
	bw := w - 4
	if bw > 64 {
		bw = 64
	}
	if bw < 20 {
		bw = 20
	}
	pad := "  "
	head := "▌ Search commands"
	switch {
	case p.Query != "":
		head = "▌ " + p.Query
	case p.Title != "":
		head = "▌ " + p.Title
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
		if it.Category != last && it.Category != "" {
			last = it.Category
			out = append(out, pad+"  "+dim+it.Category+reset)
		}
		name := " " + it.Name
		if i == p.Cursor {
			name = th.Edge + "▌" + reset + bold + it.Name + reset
		}
		out = append(out, pad+"  "+name)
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
