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
	boldOff = "\x1b[22m"
	dim     = "\x1b[2m"
	// fgReset clears the colour but leaves a background painted.
	fgReset = "\x1b[39m"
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
	Page    string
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
		Page:   "\x1b[48;2;8;8;8m",
		BgCode: "\x1b[48;2;18;18;18m", BgThink: "\x1b[48;2;15;15;15m",
		BgUser: "\x1b[48;2;22;22;22m", BgCard: "\x1b[48;2;20;20;20m",
	},
	{
		Name: "quecto",
		Edge: "\x1b[38;5;110m", Teal: "\x1b[38;5;73m", Vivid: "\x1b[38;5;51m",
		Mid: "\x1b[38;5;45m", Muted: "\x1b[38;5;37m", Warn: "\x1b[33m",
		Red: "\x1b[31m", Ok: "\x1b[32m", Accent: "\x1b[34m",
		Page:   "\x1b[48;2;23;23;23m",
		BgCode: "\x1b[48;2;39;39;39m", BgThink: "\x1b[48;2;34;34;34m",
		BgUser: "\x1b[48;2;44;44;44m", BgCard: "\x1b[48;2;42;42;42m",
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

// boxLeft is the side margin of the input box and of a waiting card.
const boxLeft = 2

const placeholder = `Ask anything... "What is the test stack of this project?"`

// draw paints one frame at a size. The input sits at the bottom above the key
// hints; an empty conversation centres it.
func draw(out io.Writer, m *Model, w, h int, editing bool, input string, over *palette, phase int, th Theme) int {
	if w < 20 {
		w = 20
	}
	if h < 8 {
		h = 8
	}
	if over != nil {
		// The window is a card of a fixed width, not a full frame row.
		bw := min(w-4, 64)
		frame := paletteFrame(*over, w, h, th)
		frame = append(frame, "")
		frame = span(frame, th.BgCard, min(w, bw+2*boxLeft), boxLeft, boxLeft, th.Page)
		for i := 0; i < h; i++ {
			var s string
			if i < len(frame) {
				s = frame[i]
			}
			fmt.Fprintf(out, "\x1b[%d;1H", i+1)
			writeLine(out, s, w, th.Page)
		}
		io.WriteString(out, "\x1b[?25l")
		return 0
	}
	left := boxLeft
	if empty(*m) {
		bw := min(w-4, 88)
		left = max(1, (w-bw)/2)
	}
	card := m.Perm != nil || m.Question != nil
	box, crow, ccol := inputBox(*m, w, editing, input, phase, th, card, left)
	blank := empty(*m)
	// The hints keep one blank row under them, so they never touch the edge.
	transRows := h - len(box) - 2
	if transRows < 1 {
		transRows = 1
	}
	var lines []string
	var owner []int
	if !blank {
		lines, owner = transcript(*m, w, th)
	}
	if m.Notice != "" {
		lines = append(lines, "", th.Red+clip(m.Notice, w-4)+reset)
		owner = append(owner, -1, -1)
	}
	start := 0
	var frame []string
	var frameItem []int

	// RowItem maps a screen row back to the item it draws, so a click
	// knows what it hit. Owner does the same over the whole transcript,
	// which is what a scroll position indexes.
	m.Owner = owner
	m.RowItem = make([]int, h)
	for i := range m.RowItem {
		m.RowItem[i] = -1
	}
	if blank {
		above := max(0, (h-len(box)-2-len(lines))/2)
		for i := 0; i < above; i++ {
			frame = append(frame, "")
			frameItem = append(frameItem, -1)
		}
		frame = append(frame, lines...)
		frameItem = append(frameItem, owner...)
	} else {
		start = m.Scroll
		switch {
		case m.Follow:
			start = len(lines) - transRows
		case m.Anchor != 0 || m.AnchorIdx >= 0:
			first := -1
			if m.Anchor != 0 {
				first = firstSeq(owner, m.Items, m.Anchor)
			}
			if first < 0 {
				first = firstRow(owner, m.AnchorIdx)
			}
			if first >= 0 {
				start = first + m.AnchorOff
			}
		}
		if start > len(lines)-transRows && !m.Follow {
			start = len(lines) - transRows
		}
		if start < 0 {
			start = 0
		}
		m.Scroll = start
		for i := start; i < start+transRows; i++ {
			if i < len(lines) {
				frame = append(frame, lines[i])
				frameItem = append(frameItem, owner[i])
				continue
			}
			frame = append(frame, "")
			frameItem = append(frameItem, -1)
		}
	}
	for i := range frame {
		if i < len(frameItem) {
			m.RowItem[i] = frameItem[i]
		}
	}
	m.BoxTop = len(frame) + 1
	frame = append(frame, box...)
	for blank && len(frame) < h-2 {
		frame = append(frame, "")
	}
	m.BoxRows, m.CursorRow, m.CursorCol = len(box), crow, ccol
	// The key hints sit above the last row, which stays blank.
	frame = append(frame, footer(*m, w), "")
	// Every row is placed absolutely, so a frame never scrolls the screen.
	for i := 0; i < h; i++ {
		var s string
		if i < len(frame) {
			s = frame[i]
		}
		fmt.Fprintf(out, "\x1b[%d;1H", i+1)
		writeLine(out, s, w, th.Page)
	}
	// The cursor is the terminal's own, so a selection does not copy it.
	if m.BoxRows > 0 {
		y := clamp(m.BoxTop+m.CursorRow, 1, h)
		fmt.Fprintf(out, "\x1b[%d;%dH\x1b[?25h", y, left+5+m.CursorCol)
		return start
	}
	io.WriteString(out, "\x1b[?25l")
	return start
}

// footer is the project path and the keys, on the last row of the frame.
func footer(m Model, w int) string {
	tail := shortProject(m.Project, w/4)
	right := "shift+tab plan   ctrl+s sessions   ctrl+x commands"
	gap := w - utf8.RuneCountInString(strip(tail)) - len(right) - 2
	if gap < 1 {
		gap = 1
	}
	return dim + " " + tail + strings.Repeat(" ", gap) + right + " " + reset
}

// empty reports a conversation with nothing to show. A notice floats over the
// input without ending the empty layout.
func empty(m Model) bool {
	return len(m.Items) == 0 && m.Perm == nil && m.Question == nil
}

// span paints a block on a background, over the whole frame width. The block
// owns the left margin so the colour reaches the screen edge.
func span(lines []string, bg string, w, left, right int, page string) []string {
	if bg == "" || len(lines) == 0 {
		return lines
	}
	out := make([]string, len(lines))
	for i, l := range lines {
		if utf8.RuneCountInString(strip(l)) > w-left-right {
			l = clip(l, w-left-right)
		}
		// A reset inside a line would drop the colour for the rest of
		// it, so the background is put back after each one.
		if bg != "" {
			l = strings.ReplaceAll(l, reset, reset+bg)
		}
		pad := max(0, w-left-right-utf8.RuneCountInString(strip(l)))
		out[i] = page + strings.Repeat(" ", left) + bg + l + strings.Repeat(" ", pad) + reset + page + strings.Repeat(" ", right) + reset
	}
	return out
}

// firstRow is the first transcript row of one item, or -1 when it is gone.
func firstRow(owner []int, id int) int {
	for i, o := range owner {
		if o == id {
			return i
		}
	}
	return -1
}

// firstSeq is the first row of the item with that seq. Seq survives the item
// being moved, which an index does not.
func firstSeq(owner []int, items []Item, seq int64) int {
	for i, o := range owner {
		if o >= 0 && o < len(items) && items[o].Seq == seq {
			return i
		}
	}
	return -1
}

// indent pushes every line of a block right by n page-coloured columns.
func indent(lines []string, n int, page string) []string {
	if n <= 0 {
		return lines
	}
	// The page colour is put back after the reset, so content that
	// starts with an escape still sits on the page.
	pad := page + strings.Repeat(" ", n) + reset + page
	out := make([]string, len(lines))
	for i, l := range lines {
		out[i] = pad + l
	}
	return out
}

// writeLine writes one clipped row, erasing what the previous frame left.
func writeLine(out io.Writer, s string, w int, page string) {
	if utf8.RuneCountInString(strip(s)) > w {
		s = clip(s, w)
	}
	// Leading spaces are written plain, so the row opens on the page.
	io.WriteString(out, page)
	// A reset inside a row would drop the colour for the rest of it, so
	// the page is put back after each one.
	if strings.Contains(s, reset) {
		s = strings.ReplaceAll(s, reset, reset+page)
	}
	io.WriteString(out, s)
	// The rest of the row takes the page colour, so a block never floats
	// on whatever background the terminal happens to use.
	if pad := w - utf8.RuneCountInString(strip(s)); pad > 0 {
		io.WriteString(out, page+strings.Repeat(" ", pad)+reset)
	}
}

// transcript builds the scrollable rows and the item each belongs to, with
// any waiting card after them. A row without an item carries -1.
func transcript(m Model, w int, th Theme) ([]string, []int) {
	inner := max(1, w-5)
	var lines []string
	var owner []int
	add := func(text []string, of int) {
		lines = append(lines, text...)
		for range text {
			owner = append(owner, of)
		}
	}
	gap := func() {
		lines = append(lines, "")
		owner = append(owner, -1)
	}
	for i, it := range m.Items {
		bg := ""
		switch it.Kind {
		case itemUser, itemReport:
			bg = th.BgUser
		case itemReasoning:
			bg = th.BgThink
		case itemTool, itemProc:
			bg = th.BgCode
		}
		wItem := inner
		if bg == "" {
			wItem = max(1, w-4)
		}
		body := itemLines(it, wItem, th)
		if bg != "" {
			// A card keeps blank rows and side insets inside its colour,
			// so the text never touches the block edge.
			body = indent(append([]string{""}, append(body, "")...), 1, bg)
			add(span(body, bg, w, boxLeft, boxLeft, th.Page), i)
			gap()
			continue
		}
		add(indent(body, 2, th.Page), i)
		gap()
	}
	if len(lines) == 0 {
		gap()
	}
	for _, block := range dockBlocks(m, max(1, w-2*boxLeft-3), th) {
		block = indent(append([]string{""}, append(block, "")...), boxLeft+2, th.Page)
		add(span(block, th.BgCard, w, boxLeft, boxLeft, th.Page), -1)
	}
	return lines, owner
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
		body := wrap(it.Text, w-4)
		if len(body) == 0 {
			body = []string{""}
		}
		for k, l := range body {
			if k == 0 {
				out = append(out, th.Teal+"┃"+reset+" "+bold+l+reset+who)
				continue
			}
			out = append(out, th.Teal+"┃"+reset+"  "+l)
		}
	case itemAssistant:
		for _, l := range wrap(it.Text, w-2) {
			out = append(out, "  "+l)
		}
	case itemReasoning:
		full := wrap(it.Text, w-4)
		if it.Expanded {
			for k, l := range full {
				mark := "    "
				if k == 0 {
					mark = "… "
				}
				out = append(out, dim+mark+reset+dim+l+reset)
			}
			break
		}
		out = append(out, dim+"… "+reset+dim+clip(firstLine(it.Text), w-3)+reset)
		if len(full) > 1 {
			out = append(out, dim+fmt.Sprintf("    … %d more lines", len(full)-1)+reset)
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
			show := len(body)
			if !it.Expanded && show > 8 {
				show = 8
			}
			for _, l := range body[:show] {
				out = append(out, dim+"  │ "+reset+clip(expand(l), w-4))
			}
			if show < len(body) {
				out = append(out, dim+"  │ "+reset+fmt.Sprintf("… %d more lines", len(body)-show)+reset)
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
		body := lines(it.Output)
		show := len(body)
		if !it.Expanded && show > 6 {
			show = 6
		}
		for _, l := range body[:show] {
			out = append(out, dim+"  │ "+clip(expand(l), w-4)+reset)
		}
		if show < len(body) {
			out = append(out, dim+fmt.Sprintf("  │ … %d more lines", len(body)-show)+reset)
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
// text, what the session runs with underneath. It paints its own side margins
// so a card background reaches both edges.
func inputBox(m Model, w int, editing bool, input string, phase int, th Theme, card bool, left int) ([]string, int, int) {
	// The field always paints its own background, so the terminal colour
	// never shows through the box.
	bg := th.Page
	if card {
		bg = th.BgCard
	}
	margin := strings.Repeat(" ", left)
	gap := reset + th.Page + strings.Repeat(" ", left)
	inner := max(1, w-2*left-5)
	empty := input == ""
	text := input
	if empty {
		text = placeholder
	}
	rows := wrap(text, inner)
	if len(rows) == 0 {
		rows = []string{""}
	}
	clipped := false
	if len(rows) > 16 {
		rows = rows[len(rows)-16:]
		clipped = true
	}
	line := func(s string, i int) string {
		if utf8.RuneCountInString(strip(s)) > inner {
			s = clip(s, inner)
		}
		if bg != "" {
			s = strings.ReplaceAll(s, reset, reset+bg)
		}
		pad := max(0, inner-utf8.RuneCountInString(strip(s)))
		return th.Page + margin + bg + toneFor(m, phase, i, th) + "┃" + fgReset + "   " + s + strings.Repeat(" ", pad) + " " + reset + gap
	}
	title := statusLabel(m.Status)
	dashes := max(0, w-2*left-len(title)-2)
	top := th.Page + margin + bg + toneFor(m, phase, 0, th) + strings.Repeat("─", dashes) + " " + bold + title + boldOff + " " + reset + gap
	out := make([]string, 0, len(rows)+5)
	out = append(out, top)
	for i, r := range rows {
		if clipped && i == 0 {
			r = "… " + r
		}
		content := r
		if empty {
			content = dim + r + boldOff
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
	out = append(out, line("", len(rows)+1))
	out = append(out, line(meta, len(rows)+2))
	out = append(out, th.Page+margin+bg+toneFor(m, phase, len(rows)+3, th)+strings.Repeat("▔", w-2*left-2)+reset+gap)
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
	gap := bw - utf8.RuneCountInString(strip(head)) - len(esc) - len(pad)
	if gap < 1 {
		gap = 1
	}
	out := []string{"", pad + bold + head + reset + strings.Repeat(" ", gap) + dim + esc + reset, ""}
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

// expand turns tabs into spaces on a stop of eight. A tab covers several
// cells but counts as one rune, so a width computed on the raw text leaves
// unpainted cells behind it.
func expand(s string) string {
	if !strings.Contains(s, "\t") {
		return s
	}
	var b strings.Builder
	col := 0
	for _, r := range s {
		if r != '\t' {
			b.WriteRune(r)
			col++
			continue
		}
		n := 8 - col%8
		b.WriteString(strings.Repeat(" ", n))
		col += n
	}
	return b.String()
}

// wrap breaks a paragraph on spaces, and only inside a word when the word is
// wider than the frame.
func wrap(s string, w int) []string {
	if w < 1 {
		w = 1
	}
	var out []string
	for _, para := range strings.Split(s, "\n") {
		para = strings.ReplaceAll(para, "\t", "  ")
		if para == "" {
			out = append(out, "")
			continue
		}
		for {
			if utf8.RuneCountInString(para) <= w {
				out = append(out, para)
				break
			}
			cut := runeCut(para, w)
			head := para[:cut]
			if at := strings.LastIndexByte(head, ' '); at > 0 {
				out = append(out, strings.TrimRight(head[:at], " "))
				para = strings.TrimLeft(para[at:], " ")
				continue
			}
			out = append(out, head)
			para = strings.TrimLeft(para[cut:], " ")
		}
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
