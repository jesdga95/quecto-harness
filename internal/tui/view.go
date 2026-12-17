package tui

import (
	"bytes"
	"fmt"
	"io"
	"path/filepath"
	"strings"
	"time"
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

// boxLeft is the side margin of the input box, cards and waiting dock.
const boxLeft = 2

const placeholder = `Ask anything... "SHIP IT!!!" ( / commands )`

var spinnerFrames = []string{"⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"}

// draw paints one complete frame into a single buffer wrapped in synchronized
// output escapes so the terminal never flickers or flashes the cursor while
// scrolling or animating.
func draw(out io.Writer, m *Model, w, h int, editing bool, input string, cursor int, over *overlay, slash *slashMenuState, drawerRows []string, phase int, th Theme) int {
	if w < 24 {
		w = 24
	}
	if h < 10 {
		h = 10
	}
	blank := empty(*m)
	left := boxLeft
	if blank {
		bw := min(w-4, 84)
		left = max(1, (w-bw)/2)
	}

	// Build bottom pinned dock: toast notice + todos strip + queued prompt cards +
	// waiting permission/question cards + composer box (or activity drawer) + footer.
	var dockLines []string
	var relQueueHits []queueHit
	stripOffset := -1
	if m.Notice != "" {
		col := th.Ok
		if m.NoticeErr {
			col = th.Red
		} else if strings.HasPrefix(m.Notice, "Press ") {
			col = th.Warn
		}
		bw := max(12, w-2*left)
		dockLines = append(dockLines, strings.Repeat(" ", left)+col+"● "+clip(m.Notice, max(4, bw-2))+reset)
	}
	if len(drawerRows) == 0 {
		if stripRow := statusStrip(*m, w, left, th); stripRow != "" {
			stripOffset = len(dockLines)
			dockLines = append(dockLines, stripRow)
		}
		for qi, st := range m.Steers {
			startOff := len(dockLines)
			qCard := queuedPromptCard(st, qi, len(m.Steers), w, left, th)
			dockLines = append(dockLines, qCard...)
			relQueueHits = append(relQueueHits, queueHit{Top: startOff, Bot: len(dockLines) - 1, Index: qi})
		}
	}
	for _, block := range dockBlocks(*m, max(1, w-2*boxLeft-6), th) {
		card := indentCard(block, th.BgCard, th.Warn)
		dockLines = append(dockLines, span(card, th.BgCard, w, boxLeft, boxLeft, th.Page)...)
		dockLines = append(dockLines, "")
	}

	hasCard := m.Perm != nil || m.Question != nil
	var box []string
	var crow, ccol int
	var cvis bool
	if len(drawerRows) > 0 {
		box = drawerRows
	} else {
		box, crow, ccol, cvis = inputBoxAt(m, w, h, editing, input, cursor, phase, th, hasCard, left)
	}

	// Header takes 2 rows (bar + thin rule) when a conversation is open.
	var headerLines []string
	if !blank {
		headerLines = headerBar(*m, w, th)
	}

	// Reserve rows for header, pinned dock, composer box and 2-row footer area.
	transRows := h - len(headerLines) - len(dockLines) - len(box) - 2
	if transRows < 1 {
		transRows = 1
	}

	var lines []string
	var owner []int
	if !blank {
		lines, owner = transcriptCached(m, w, phase, th)
	}

	start := 0
	var frame []string
	var frameItem []int

	m.Owner = owner
	m.HeaderRows = len(headerLines)
	m.TotalRows = len(lines)
	m.ViewRows = transRows
	if len(lines) > 0 {
		plain := make([]string, len(lines))
		for i, l := range lines {
			plain[i] = strip(l)
		}
		m.TransPlain = plain
	} else {
		m.TransPlain = nil
	}
	m.RowItem = make([]int, h)
	for i := range m.RowItem {
		m.RowItem[i] = -1
	}

	if blank {
		hero := heroBlock(*m, w, th)
		contentH := len(hero) + len(lines) + len(dockLines) + len(box)
		above := max(0, (h-2-contentH)/2)
		for i := 0; i < above; i++ {
			frame = append(frame, "")
			frameItem = append(frameItem, -1)
		}
		for _, hl := range hero {
			frame = append(frame, hl)
			frameItem = append(frameItem, -1)
		}
		for i, nl := range lines {
			frame = append(frame, nl)
			frameItem = append(frameItem, owner[i])
		}
	} else {
		for _, hl := range headerLines {
			frame = append(frame, hl)
			frameItem = append(frameItem, -1)
		}
		maxStart := max(0, len(lines)-transRows)
		start = m.Scroll
		switch {
		case m.Follow:
			start = maxStart
		case m.AnchorIdx >= 0:
			if first := firstRow(owner, m.AnchorIdx); first >= 0 {
				start = first + m.AnchorOff
			}
		}
		start = clamp(start, 0, maxStart)
		m.Scroll = start

		for rowIdx := 0; rowIdx < transRows; rowIdx++ {
			i := start + rowIdx
			var row string
			var own = -1
			if i < len(lines) {
				row = lines[i]
				own = owner[i]
				if m.ChatSel != nil {
					if lo, hi, ok := m.ChatSel.rowCols(i, utf8.RuneCountInString(m.TransPlain[i])); ok {
						row = highlightANSIRange(row, lo, hi, th)
					}
				}
			}
			frame = append(frame, row)
			frameItem = append(frameItem, own)
		}
	}

	for i := range frame {
		if i < len(frameItem) && i < len(m.RowItem) {
			m.RowItem[i] = frameItem[i]
		}
	}

	m.DockTop = len(frame) + 1
	m.DockRows = len(dockLines)
	if stripOffset >= 0 {
		m.StripRow = m.DockTop + stripOffset
	} else {
		m.StripRow = 0
	}
	if len(relQueueHits) > 0 {
		hits := make([]queueHit, len(relQueueHits))
		for i, h := range relQueueHits {
			hits[i] = queueHit{Top: m.DockTop + h.Top, Bot: m.DockTop + h.Bot, Index: h.Index}
		}
		m.QueueHits = hits
	} else {
		m.QueueHits = nil
	}
	frame = append(frame, dockLines...)

	// If scrolled away from the bottom, show a subtle jump-to-bottom indicator
	// right on the composer top border.
	if len(drawerRows) == 0 && !blank && !m.Follow && len(lines) > transRows && start < len(lines)-transRows {
		below := len(lines) - transRows - start
		box = patchScrollBadge(box, below, w, left, th)
	}

	m.BoxTop = len(frame) + 1
	frame = append(frame, box...)
	for blank && len(frame) < h-2 {
		frame = append(frame, "")
	}
	m.BoxRows, m.CursorRow, m.CursorCol, m.CursorVisible = len(box), crow, ccol, cvis

	// Key hints and context indicator sit on the penultimate row.
	frame = append(frame, footer(*m, w, th), "")

	// Overlay inline / slash autocomplete directly above the composer box
	// without shifting the composer position.
	popTop := -1
	if over == nil && slash != nil && len(slash.Items) > 0 && m.BoxTop > 2 {
		maxPop := max(1, m.BoxTop-2)
		pop := renderSlashPopup(*slash, w, left, maxPop, th)
		popStart := m.BoxTop - 1 - len(pop)
		popTop = popStart
		for i, pl := range pop {
			idx := popStart + i
			if idx >= 0 && idx < len(frame) {
				frame[idx] = pl
			}
		}
	}

	// Render entire frame atomically into one buffer.
	var buf bytes.Buffer
	buf.Grow(w * h * 2)
	buf.WriteString("\x1b[?2026h\x1b[?25l")
	for i := 0; i < h; i++ {
		var s string
		if i < len(frame) {
			s = frame[i]
		}
		fmt.Fprintf(&buf, "\x1b[%d;1H", i+1)
		if over != nil {
			scrim := backdropScrim(s, w, th, over.LivePreview)
			if over.LivePreview {
				writeLine(&buf, scrim, w, th.Page)
			} else {
				buf.WriteString(scrim)
			}
		} else {
			writeLine(&buf, s, w, th.Page)
		}
	}

	// Paint scrollbar in the rightmost margin column without clipping card ANSI.
	if over == nil && !blank && len(lines) > transRows {
		thumbTop, thumbBot := scrollThumb(start, transRows, len(lines))
		barBase := len(headerLines)
		for rowIdx := 0; rowIdx < transRows; rowIdx++ {
			frameRow := barBase + rowIdx
			if popTop >= 0 && frameRow >= popTop {
				continue
			}
			barChar := th.Muted + "│" + reset
			if rowIdx >= thumbTop && rowIdx < thumbBot {
				barChar = th.Edge + "┃" + reset
			}
			fmt.Fprintf(&buf, "\x1b[%d;%dH%s%s", frameRow+1, w, th.Page, barChar)
		}
	}

	if over != nil {
		ovBox, top, ovLeft := buildOverlay(*over, w, h, th)
		bw := 0
		if len(ovBox) > 0 {
			bw = utf8.RuneCountInString(strip(ovBox[0]))
		}
		const shadowBG = "\x1b[48;2;2;2;4m"
		for i, line := range ovBox {
			row := top + i + 1
			if row < 1 || row > h {
				continue
			}
			fmt.Fprintf(&buf, "\x1b[%d;%dH%s", row, ovLeft+1, line)
			// Right drop shadow (2 columns wide, starting on the second modal row).
			if i >= 1 && bw > 0 && ovLeft+bw+1 <= w {
				sw := min(2, w-(ovLeft+bw))
				fmt.Fprintf(&buf, "\x1b[%d;%dH%s%s%s", row, ovLeft+bw+1, shadowBG, strings.Repeat(" ", sw), reset)
			}
		}
		// Bottom drop shadow (1 row high, offset by 2 columns).
		botRow := top + len(ovBox) + 1
		if bw > 0 && botRow >= 1 && botRow <= h && ovLeft+3 <= w {
			sw := min(bw, w-(ovLeft+2))
			fmt.Fprintf(&buf, "\x1b[%d;%dH%s%s%s", botRow, ovLeft+3, shadowBG, strings.Repeat(" ", sw), reset)
		}
		buf.WriteString("\x1b[?25l\x1b[?2026l")
		_, _ = out.Write(buf.Bytes())
		return start
	}

	// Place the terminal's own cursor inside the composer field when visible.
	if len(drawerRows) == 0 && m.BoxRows > 0 && m.CursorVisible {
		y := clamp(m.BoxTop+m.CursorRow, 1, h)
		x := clamp(left+3+m.CursorCol, 1, w)
		fmt.Fprintf(&buf, "\x1b[%d;%dH\x1b[?25h\x1b[?2026l", y, x)
		_, _ = out.Write(buf.Bytes())
		return start
	}
	buf.WriteString("\x1b[?25l\x1b[?2026l")
	_, _ = out.Write(buf.Bytes())
	return start
}

// heroBlock draws the centered Quecto { } squircle emblem (or a custom ASCII
// banner from ~/.quecto-harness/tui-banner.txt), wordmark badge and metadata.
func heroBlock(m Model, w int, th Theme) []string {
	var styled []string
	custom := len(m.Banner) > 0
	if custom {
		styled = styleBanner(m.Banner, th)
	} else {
		styled = renderQuectoLogo(th)
	}
	var out []string
	for _, row := range styled {
		rw := utf8.RuneCountInString(strip(row))
		pad := max(0, (w-rw)/2)
		out = append(out, strings.Repeat(" ", pad)+row)
	}
	if !custom {
		mark := bold + th.Text + "Q U E C T O" + reset + "  " + th.BgSelect + th.Accent + " HARNESS " + reset
		mw := utf8.RuneCountInString(strip(mark))
		out = append(out, "", strings.Repeat(" ", max(0, (w-mw)/2))+mark)
	}
	// Compact telemetry line under the emblem.
	var parts []string
	if m.Agent != "" {
		parts = append(parts, th.Accent+m.Agent+reset)
	}
	if m.Model != "" {
		parts = append(parts, th.Text+m.Model+reset)
	}
	if m.Version != "" {
		parts = append(parts, th.Subtle+"v"+m.Version+reset)
	}
	switch {
	case m.Agent == "":
		hint := th.Warn + "No agent configured" + reset + th.Muted + " · " + reset + th.Subtle + "type /agent to connect a model server" + reset
		hw := utf8.RuneCountInString(strip(hint))
		out = append(out, "", strings.Repeat(" ", max(0, (w-hw)/2))+hint, "")
	case len(parts) > 0:
		sub := strings.Join(parts, th.Muted+" · "+reset)
		sw := utf8.RuneCountInString(strip(sub))
		pad := max(0, (w-sw)/2)
		out = append(out, "", strings.Repeat(" ", pad)+sub, "")
	default:
		out = append(out, "")
	}
	return out
}

// headerBar is the compact 2-row top bar shown during an active session.
func headerBar(m Model, w int, th Theme) []string {
	title := m.Title
	if title == "" {
		title = "New session"
	}
	left := "  " + th.Edge + "◆ " + reset + bold + th.Text + clip(title, max(12, w/2)) + reset
	if m.SessionCount > 1 {
		left += th.Subtle + fmt.Sprintf("  (%d)", m.SessionCount) + reset
	}

	var pills []string
	if !m.Connection {
		pills = append(pills, th.Red+bold+"OFFLINE"+reset)
	}
	if m.Branch != "" {
		br := th.Teal + m.Branch + reset
		if m.Dirty {
			br += th.Warn + "*" + reset
		}
		pills = append(pills, br)
	}
	if m.MCPCount > 0 {
		dot := th.Subtle + "○"
		if m.MCPRunning > 0 {
			dot = th.Ok + "●"
		}
		pills = append(pills, dot+reset+" "+th.Subtle+fmt.Sprintf("%d MCP", m.MCPCount)+reset)
	}
	pills = append(pills, verbosityPill(m.Verbosity, th))
	if m.Permissions != "" {
		pCol := th.Subtle
		pLbl := m.Permissions
		switch m.Permissions {
		case "full":
			pCol = th.Red + bold
			pLbl = "IDGAF"
		case "allowlist":
			pCol = th.Teal
			pLbl = "allowlist"
		}
		pills = append(pills, pCol+pLbl+reset)
	}

	right := strings.Join(pills, th.Muted+" · "+reset) + "  "
	lw := utf8.RuneCountInString(strip(left))
	rw := utf8.RuneCountInString(strip(right))
	gap := max(1, w-lw-rw)
	top := left + strings.Repeat(" ", gap) + right
	rule := "  " + th.Muted + strings.Repeat("─", max(1, w-4)) + reset
	return []string{top, rule}
}

// verbosityPill renders the header verbosity indicator across its three tiers:
// low (light muted gray), medium (lighter crisp gray) and high (bold red).
func verbosityPill(v string, th Theme) string {
	switch v {
	case "low":
		return dim + th.Muted + "verbose" + reset
	case "high":
		return bold + th.Red + "verbose" + reset
	default:
		return th.Text + "verbose" + reset
	}
}

// statusStrip draws a compact 1-row bar above the composer when there are
// active todos or queued steer messages.
func statusStrip(m Model, w, left int, th Theme) string {
	var parts []string
	if len(m.Todos) > 0 {
		done := 0
		active := ""
		for _, td := range m.Todos {
			if td.Status == "done" || td.Status == "completed" {
				done++
			} else if active == "" && td.Status == "in_progress" {
				active = td.label()
			}
		}
		if active == "" {
			for _, td := range m.Todos {
				if td.Status != "done" && td.Status != "completed" {
					active = td.label()
					break
				}
			}
		}
		seg := th.Accent + fmt.Sprintf("▸ [%d/%d]", done, len(m.Todos)) + reset
		if active != "" {
			seg += " " + th.Text + clip(sanitizeText(active), max(12, w/2)) + reset
		}
		parts = append(parts, seg)
	}
	if activeKids := len(filterSubagents(m.children, false)); activeKids > 0 {
		parts = append(parts, th.Ok+fmt.Sprintf("● %d subagent", activeKids)+reset)
	}
	if len(parts) == 0 {
		return ""
	}
	return strings.Repeat(" ", left) + strings.Join(parts, th.Muted+"  │  "+reset) + th.Muted + "  (↓ details)" + reset
}

// queuedPromptCard draws one explicit queued prompt card showing its priority
// position in the queue and a click hint to open the queue actions modal.
func queuedPromptCard(st Steer, idx, total, w, margin int, th Theme) []string {
	boxW := max(24, w-2*margin)
	inner := max(10, boxW-4)
	bg := th.BgCard
	border := th.Warn
	padSide := th.Page + strings.Repeat(" ", margin)
	padRight := reset + th.Page + strings.Repeat(" ", margin) + reset

	posTag := fmt.Sprintf(" QUEUED #%d ", idx+1)
	if total > 1 {
		posTag = fmt.Sprintf(" QUEUED #%d/%d ", idx+1, total)
	}
	hintTag := " click to manage "
	fillDashes := max(1, boxW-2-utf8.RuneCountInString(posTag)-utf8.RuneCountInString(hintTag)-2)
	top := padSide + bg + border + "╭─" + bold + posTag + boldOff + th.Muted + strings.Repeat("─", fillDashes) + th.Subtle + hintTag + border + "─╮" + padRight
	bot := padSide + bg + border + "╰" + strings.Repeat("─", boxW-2) + "╯" + padRight

	txt := strings.TrimSpace(st.Text)
	if txt == "" && len(st.Attachments) > 0 {
		txt = fmt.Sprintf("(%d attachment(s))", len(st.Attachments))
	}
	bodyLines := wrap(txt, inner)
	if len(bodyLines) == 0 {
		bodyLines = []string{""}
	}
	if len(bodyLines) > 2 {
		bodyLines = []string{bodyLines[0], clip(bodyLines[1], max(4, inner-2)) + "…"}
	}

	out := make([]string, 0, len(bodyLines)+2)
	out = append(out, top)
	for _, l := range bodyLines {
		styled := th.Text + sanitizeText(l) + reset
		if utf8.RuneCountInString(strip(styled)) > inner {
			styled = clip(styled, inner)
		}
		styled = strings.ReplaceAll(styled, reset, reset+bg)
		pad := max(0, inner-utf8.RuneCountInString(strip(styled)))
		out = append(out, padSide+bg+border+"│"+reset+bg+" "+styled+strings.Repeat(" ", pad)+" "+border+"│"+padRight)
	}
	out = append(out, bot)
	return out
}

// contextPill formats the context window meter. When n_ctx is known it reports
// the percentage toward the compaction trigger (100% = compact_at * n_ctx)
// beside the token count; when unknown it reports measured tokens alone.
func contextPill(m Model, th Theme, withBar bool) string {
	if m.NCtx > 0 {
		limit := float64(m.NCtx)
		if m.CompactAt > 0 && m.CompactAt < 1 {
			limit = float64(m.NCtx) * m.CompactAt
		}
		pct := 0
		if limit > 0 {
			pct = clamp(int((float64(m.Fill)*100.0/limit)+0.5), 0, 100)
		}
		col := th.Teal
		if pct >= 90 {
			col = th.Red
		} else if pct >= 65 {
			col = th.Warn
		}
		tokStr := fmtTokens(m.Fill) + " tok"
		pctStr := fmt.Sprintf("%d%%", pct)
		if !withBar {
			return bold + col + pctStr + boldOff + reset + "  " + th.Subtle + tokStr + reset
		}
		const cells = 8
		filled := clamp((pct*cells+50)/100, 0, cells)
		if m.Fill > 0 && filled == 0 {
			filled = 1
		}
		bar := col + strings.Repeat("█", filled) + th.Muted + strings.Repeat("░", cells-filled) + reset
		return bar + " " + col + fmt.Sprintf("%s (%d%%)", fmtTokens(m.Fill), pct) + reset
	}
	if m.Fill > 0 {
		return th.Subtle + fmtTokens(m.Fill) + " tok" + reset
	}
	return ""
}

// footer is the project path and shortcuts on the bottom row.
func footer(m Model, w int, th Theme) string {
	tail := shortProject(m.Project, max(12, w/3))
	if m.Branch != "" {
		tail += ":" + m.Branch
		if m.Dirty {
			tail += "*"
		}
	}
	left := strings.Repeat(" ", boxLeft) + th.Subtle + tail + reset
	if empty(m) && m.MCPCount > 0 {
		dot := th.Subtle + "○"
		if m.MCPRunning > 0 {
			dot = th.Ok + "●"
		}
		left += "  " + dot + reset + " " + th.Subtle + fmt.Sprintf("%d MCP", m.MCPCount) + reset
	}

	var rightParts []string
	if w >= 72 {
		rightParts = append(rightParts,
			th.Text+"shift+tab"+reset+th.Subtle+" mode"+reset,
			th.Text+"ctrl+s"+reset+th.Subtle+" sessions"+reset,
			th.Text+"ctrl+x"+reset+th.Subtle+" commands"+reset,
		)
	} else {
		rightParts = append(rightParts,
			th.Text+"ctrl+s"+reset+th.Subtle+" sessions"+reset,
			th.Text+"ctrl+x"+reset+th.Subtle+" commands"+reset,
		)
	}
	right := strings.Join(rightParts, "  ") + strings.Repeat(" ", boxLeft)
	lw := utf8.RuneCountInString(strip(left))
	rw := utf8.RuneCountInString(strip(right))
	gap := max(1, w-lw-rw)
	return left + strings.Repeat(" ", gap) + right
}

// empty reports a conversation with nothing to show.
func empty(m Model) bool {
	return len(m.Items) == 0 && m.Perm == nil && m.Question == nil
}

// indentCard adds a solid left accent bar and vertical padding inside a card
// using the card's own background so no page-coloured stripes break through.
func indentCard(lines []string, bg, barColor string) []string {
	out := make([]string, 0, len(lines)+2)
	out = append(out, barColor+"┃"+fgReset)
	for _, l := range lines {
		out = append(out, barColor+"┃"+fgReset+"  "+l)
	}
	out = append(out, barColor+"┃"+fgReset)
	return out
}

// span paints a block on a background, over the whole frame width.
func span(lines []string, bg string, w, left, right int, page string) []string {
	if bg == "" || len(lines) == 0 {
		return lines
	}
	inner := max(1, w-left-right)
	out := make([]string, len(lines))
	for i, l := range lines {
		if utf8.RuneCountInString(strip(l)) > inner {
			l = clip(l, inner)
		}
		l = strings.ReplaceAll(l, reset, reset+bg)
		pad := max(0, inner-utf8.RuneCountInString(strip(l)))
		out[i] = page + strings.Repeat(" ", left) + bg + l + strings.Repeat(" ", pad) + reset + page + strings.Repeat(" ", right) + reset
	}
	return out
}

func scrollThumb(start, view, total int) (int, int) {
	if total <= view || view <= 0 {
		return 0, 0
	}
	size := max(1, (view*view)/total)
	maxStart := total - view
	top := 0
	if maxStart > 0 {
		top = (start * (view - size)) / maxStart
	}
	return top, top + size
}

func patchScrollBadge(box []string, below, w, left int, th Theme) []string {
	if len(box) == 0 {
		return box
	}
	badge := fmt.Sprintf(" ↓ %d lines · End ", below)
	out := append([]string(nil), box...)
	margin := strings.Repeat(" ", left)
	gap := reset + th.Page + strings.Repeat(" ", left)
	dashes := max(1, w-2*left-utf8.RuneCountInString(badge))
	out[0] = th.Page + margin + th.Warn + strings.Repeat("─", dashes) + bold + badge + boldOff + reset + gap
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

// indent pushes every line of a block right by n coloured columns.
func indent(lines []string, n int, bg string) []string {
	if n <= 0 {
		return lines
	}
	pad := bg + strings.Repeat(" ", n) + reset + bg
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
	io.WriteString(out, page)
	if strings.Contains(s, reset) {
		s = strings.ReplaceAll(s, reset, reset+page)
	}
	io.WriteString(out, s)
	if pad := w - utf8.RuneCountInString(strip(s)); pad > 0 {
		io.WriteString(out, page+strings.Repeat(" ", pad)+reset)
	}
}

// transcript builds the scrollable rows without caching (used by callers with
// a value Model).
func transcript(m Model, w int, phase int, th Theme) ([]string, []int) {
	return transcriptCached(&m, w, phase, th)
}

// transcriptCached builds the scrollable rows using per-item caching so long
// conversations scroll at sub-millisecond frame times.
func transcriptCached(m *Model, w int, phase int, th Theme) ([]string, []int) {
	inner := max(1, w-7)
	now := time.Now()
	if cap(m.itemCache) < len(m.Items) {
		grown := make([]itemCacheEntry, len(m.Items))
		copy(grown, m.itemCache)
		m.itemCache = grown
	} else {
		m.itemCache = m.itemCache[:len(m.Items)]
	}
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
	verb := nonEmpty(m.Verbosity, "medium")
	for i, it := range m.Items {
		footAge := ""
		if it.Footer != nil && !it.Footer.At.IsZero() {
			footAge = fmtRelativeAge(it.Footer.At, now)
		}
		spinPhase := 0
		if it.Running {
			spinPhase = phase % len(spinnerFrames)
		}
		c := &m.itemCache[i]
		hit := len(c.rows) > 0 &&
			c.kind == it.Kind &&
			c.w == w &&
			c.theme == th.Name &&
			c.verbosity == verb &&
			c.textLen == len(it.Text) &&
			c.argsLen == len(it.Args) &&
			c.outLen == len(it.Output) &&
			c.attLen == len(it.Attachments) &&
			c.expanded == it.Expanded &&
			c.running == it.Running &&
			c.repeat == it.Repeat &&
			c.outcome == it.Outcome &&
			c.hasFoot == (it.Footer != nil) &&
			c.footAge == footAge &&
			c.phase == spinPhase
		if hit {
			add(c.rows, i)
			gap()
			continue
		}

		bg := ""
		framedUser := false
		switch it.Kind {
		case itemUser:
			if it.Agent == "" {
				bg = th.BgUser
				framedUser = true
			} else {
				bg = th.BgThink
			}
		case itemReport:
			bg = th.BgUser
		case itemReasoning:
			bg = th.BgThink
		case itemTool, itemProc:
			bg = th.BgCode
		}
		wItem := inner
		if framedUser {
			wItem = max(1, w-2*boxLeft-6)
		} else if bg == "" {
			wItem = max(1, w-5)
		}
		body := itemLinesVerb(it, wItem, phase, verb, th)
		if len(body) == 0 {
			c.rows = nil
			continue
		}
		var rendered []string
		switch {
		case framedUser:
			rendered = frameUserCard(body, w, boxLeft, th)
		case bg != "":
			body = indent(append([]string{""}, append(body, "")...), 1, bg)
			rendered = span(body, bg, w, boxLeft, boxLeft, th.Page)
		default:
			rendered = indent(body, 2, th.Page)
		}
		*c = itemCacheEntry{
			kind:      it.Kind,
			w:         w,
			theme:     th.Name,
			verbosity: verb,
			textLen:   len(it.Text),
			argsLen:   len(it.Args),
			outLen:    len(it.Output),
			attLen:    len(it.Attachments),
			expanded:  it.Expanded,
			running:   it.Running,
			repeat:    it.Repeat,
			outcome:   it.Outcome,
			hasFoot:   it.Footer != nil,
			footAge:   footAge,
			phase:     spinPhase,
			rows:      rendered,
		}
		add(rendered, i)
		gap()
	}
	if len(lines) == 0 {
		gap()
	}
	return lines, owner
}

// frameUserCard wraps a human user's message in a full 360-degree border using
// the same border tone and surface colour as the composer box, visually
// separating user prompts from automated background/agent notifications.
func frameUserCard(body []string, w, margin int, th Theme) []string {
	boxW := max(8, w-2*margin)
	inner := max(1, boxW-4) // │ + space + content + space + │
	bg := th.BgUser
	border := th.Teal
	padSide := th.Page + strings.Repeat(" ", margin)
	padRight := reset + th.Page + strings.Repeat(" ", margin) + reset

	top := padSide + bg + border + "╭" + strings.Repeat("─", boxW-2) + "╮" + padRight
	bot := padSide + bg + border + "╰" + strings.Repeat("─", boxW-2) + "╯" + padRight
	out := make([]string, 0, len(body)+2)
	out = append(out, top)
	for _, l := range body {
		if utf8.RuneCountInString(strip(l)) > inner {
			l = clip(l, inner)
		}
		l = strings.ReplaceAll(l, reset, reset+bg)
		pad := max(0, inner-utf8.RuneCountInString(strip(l)))
		out = append(out, padSide+bg+border+"│"+reset+bg+" "+l+strings.Repeat(" ", pad)+" "+border+"│"+padRight)
	}
	out = append(out, bot)
	return out
}

func itemLines(it Item, w int, phase int, th Theme) []string {
	return itemLinesVerb(it, w, phase, "medium", th)
}

func itemLinesVerb(it Item, w int, phase int, verb string, th Theme) []string {
	var out []string
	switch it.Kind {
	case itemUser:
		// Automated system/subagent/background-process notices stay subtle so
		// they never look like a prompt typed by the person.
		if it.Agent != "" {
			body := wrap(it.Text, max(4, w-4))
			if len(body) == 0 {
				body = []string{""}
			}
			tag := th.Muted + "[" + it.Agent + "] " + reset
			for k, l := range body {
				if k == 0 {
					out = append(out, th.Muted+"│"+reset+" "+tag+th.Subtle+l+reset)
					continue
				}
				out = append(out, th.Muted+"│"+reset+" "+th.Subtle+l+reset)
			}
			break
		}
		who := ""
		if it.Steer {
			who = th.Warn + " (steered)" + reset
		}
		body := wrap(it.Text, max(4, w))
		if len(body) == 0 {
			body = []string{""}
		}
		for k, l := range body {
			if k == 0 {
				out = append(out, bold+styleComposerText(l, th)+boldOff+who)
				continue
			}
			out = append(out, styleComposerText(l, th))
		}
		if len(it.Attachments) > 0 {
			var chips []string
			for _, att := range it.Attachments {
				base := filepath.Base(att.Path)
				if base == "" || base == "." {
					base = att.Path
				}
				if att.Refused != "" {
					chips = append(chips, th.Red+"✗ "+clip(base, 24)+" ("+clip(att.Refused, 24)+")"+reset)
					continue
				}
				badge := "file"
				badgeCol := th.Accent
				if att.Kind == "image" || isImagePath(att.Path) {
					badge = "img"
					badgeCol = th.Warn
				}
				chips = append(chips, th.BgSelect+bold+badgeCol+" "+badge+" "+boldOff+reset+" "+th.Subtle+clip(base, 28)+reset)
			}
			out = append(out, "", strings.Join(chips, "   "))
		}
	case itemAssistant:
		out = append(out, renderMarkdown(it.Text, w, th)...)
		if it.Footer != nil {
			if line := renderTurnFooter(*it.Footer, time.Now(), th); line != "" {
				out = append(out, "", "  "+line)
			}
		}
	case itemReasoning:
		if verb == "low" && !it.Expanded {
			return nil
		}
		full := wrap(it.Text, max(8, w-5))
		if it.Expanded || verb == "high" {
			out = append(out, th.Subtle+"▾ Thought"+reset+th.Muted+fmt.Sprintf(" · %d lines", len(full))+reset)
			for _, l := range full {
				out = append(out, th.Muted+"  │ "+reset+th.Subtle+l+reset)
			}
			break
		}
		preview := clip(oneLine(it.Text), max(10, w-22))
		meta := ""
		if len(full) > 1 {
			meta = th.Muted + fmt.Sprintf(" (%d lines)", len(full)) + reset
		}
		out = append(out, th.Subtle+"▸ Thought"+reset+meta+th.Muted+" · "+preview+reset)
	case itemTool:
		icon := th.Ok + "✓" + reset
		state := ""
		if it.Running {
			spin := spinnerFrames[phase%len(spinnerFrames)]
			icon = th.Warn + spin + reset
			state = th.Warn + " running" + reset
		} else if it.Exit != nil && *it.Exit != 0 {
			icon = th.Red + "✗" + reset
		} else if strings.HasPrefix(it.Output, "not run:") {
			icon = th.Warn + "⊘" + reset
		}
		label, summary, detail := formatToolCall(it.Name, it.Args)
		head := icon + " " + bold + th.Accent + clip(sanitizeText(label), max(6, w/3)) + reset
		if summary != "" {
			head += " " + th.Text + clip(sanitizeText(summary), max(8, w-utf8.RuneCountInString(label)-16)) + reset
		}
		if detail != "" {
			head += " " + th.Subtle + clip(sanitizeText(detail), max(6, w/4)) + reset
		}
		head += state
		out = append(out, head)
		failed := (it.Exit != nil && *it.Exit != 0) || strings.HasPrefix(it.Output, "not run:")
		if it.Output != "" && (verb != "low" || it.Expanded || failed) {
			body := lines(it.Output)
			limit := 8
			if verb == "high" {
				limit = 40
			}
			show := len(body)
			if !it.Expanded && show > limit {
				show = limit
			}
			diffMode := isDiffTool(it.Name)
			for _, l := range body[:show] {
				if diffMode {
					out = append(out, th.Muted+"  │ "+reset+styleDiffLine(l, max(4, w-5), th))
				} else {
					out = append(out, th.Muted+"  │ "+reset+th.Text+clip(sanitizeText(l), max(4, w-5))+reset)
				}
			}
			if show < len(body) {
				out = append(out, th.Muted+"  │ "+reset+th.Subtle+fmt.Sprintf("… %d more lines (click to expand)", len(body)-show)+reset)
			}
		}
		if it.Exit != nil && *it.Exit != 0 {
			out = append(out, th.Red+"  │ exit "+fmt.Sprint(*it.Exit)+reset)
		}
		if it.Truncated {
			out = append(out, th.Subtle+"  │ output truncated"+reset)
		}
	case itemPermission:
		col := th.Ok
		if it.Outcome == "deny" || it.Outcome == "denied" {
			col = th.Red
		}
		out = append(out, th.Warn+"⚿ "+clip(sanitizeText(it.Name+" "+it.Text), max(8, w-12))+reset+" "+col+it.Outcome+reset)
	case itemCompaction:
		out = append(out, th.Muted+"─── "+th.Subtle+clip(sanitizeText(it.Text), max(8, w-8))+th.Muted+" ───"+reset)
	case itemStatus:
		txt := strings.TrimSpace(sanitizeText(it.Text))
		if txt == "" {
			return nil
		}
		if it.Repeat > 1 {
			txt += fmt.Sprintf(" (x%d)", it.Repeat)
		}
		col := th.Subtle
		lead := ""
		lower := strings.ToLower(txt)
		if it.Outcome == "error" {
			col = th.Red
			lead = "✗ "
		} else if strings.Contains(lower, "limit") || strings.Contains(lower, "interrupted") || strings.Contains(lower, "stopped") || strings.Contains(lower, "failed") || strings.Contains(lower, "error") {
			col = th.Warn
			lead = "◆ "
		}
		for i, wl := range wrap(txt, max(8, w-4)) {
			if i == 0 {
				out = append(out, col+lead+wl+reset)
			} else {
				out = append(out, col+"  "+wl+reset)
			}
		}
	case itemProc:
		if verb == "low" && !it.Expanded {
			return nil
		}
		icon := th.Ok + "▸" + reset
		if it.Running {
			icon = th.Warn + spinnerFrames[phase%len(spinnerFrames)] + reset
		}
		out = append(out, icon+" "+th.Accent+"shell "+clip(it.ID, 10)+reset+th.Subtle+" "+sanitizeText(it.Text)+reset)
		body := lines(it.Output)
		limit := 6
		if verb == "high" {
			limit = 24
		}
		show := len(body)
		if !it.Expanded && show > limit {
			show = limit
		}
		for _, l := range body[:show] {
			out = append(out, th.Muted+"  │ "+reset+th.Subtle+clip(sanitizeText(l), max(4, w-5))+reset)
		}
		if show < len(body) {
			out = append(out, th.Muted+"  │ "+reset+th.Subtle+fmt.Sprintf("… %d more lines", len(body)-show)+reset)
		}
	}
	return out
}

// dockBlocks builds the pinned permission and question cards displayed above
// the composer.
func dockBlocks(m Model, w int, th Theme) [][]string {
	var blocks [][]string
	if m.Question != nil {
		q := m.Question
		var b []string
		head := "⚿ Question"
		if q.Plan {
			head = "⚿ Plan approval"
		} else if q.Total > 1 {
			head = fmt.Sprintf("⚿ Question %d of %d", q.Index+1, q.Total)
		}
		if q.Multi {
			head += " (multi-select)"
		}
		b = append(b, bold+th.Warn+head+reset)
		if q.Ask != "" {
			for _, l := range wrap(q.Ask, max(8, w-2)) {
				b = append(b, bold+th.Text+l+reset)
			}
		}
		customIdx := len(q.Options)
		sel := clamp(m.QIdx, 0, customIdx)
		for i, o := range q.Options {
			check := ""
			if q.Multi {
				if m.QChosen[i] {
					check = "[x] "
				} else {
					check = "[ ] "
				}
			}
			line := fmt.Sprintf("%s%d) %s", check, i+1, o.Label)
			if i == sel && !m.QCustom {
				b = append(b, th.BgSelect+th.Warn+"▌ "+bold+th.Text+line+" "+reset)
			} else {
				b = append(b, "  "+th.Text+line+reset)
			}
			if o.Description != "" {
				b = append(b, "     "+th.Subtle+clip(o.Description, max(8, w-6))+reset)
			}
		}
		customLine := fmt.Sprintf("%d) Type your own answer", customIdx+1)
		switch {
		case m.QCustom:
			b = append(b, th.BgSelect+th.Accent+"▌ "+bold+th.Accent+customLine+" (typing below)"+reset)
		case sel == customIdx:
			b = append(b, th.BgSelect+th.Warn+"▌ "+bold+th.Text+customLine+" "+reset)
		default:
			b = append(b, "  "+th.Subtle+customLine+reset)
		}
		switch {
		case m.QCustom:
			b = append(b, th.Subtle+"Type your answer below · Enter sends · Esc returns to options"+reset)
		case q.Multi:
			b = append(b, th.Subtle+"↑↓ move · Space toggle · Enter confirms · Esc x2 stops"+reset)
		default:
			b = append(b, th.Subtle+"↑↓ pick · Enter confirms · Esc x2 stops"+reset)
		}
		blocks = append(blocks, b)
	}
	if m.Perm != nil {
		var b []string
		who := "Wants"
		if m.Perm.Agent != "" {
			who = m.Perm.Agent + " wants"
		}
		b = append(b, bold+th.Warn+"⚿ "+clip(who+" to run", w)+reset+th.Subtle+"  ("+m.Perm.Tool+")"+reset)
		if m.Perm.Description != "" {
			b = append(b, th.Subtle+clip(m.Perm.Description, w)+reset)
		}
		for _, l := range wrap(m.Perm.Command, max(8, w-2)) {
			b = append(b, bold+th.Text+l+reset)
		}
		acts := []struct {
			name string
			key  string
		}{{"once", "y"}}
		if m.Perm.Tool == "bash" || strings.HasPrefix(m.Perm.Tool, "mcp__") {
			acts = append(acts, struct{ name, key string }{"always", "a"})
		}
		acts = append(acts, struct{ name, key string }{"deny", "d"})
		sel := clamp(m.PermIdx, 0, len(acts)-1)
		var choices []string
		for i, a := range acts {
			if i == sel {
				choices = append(choices, th.BgSelect+th.Warn+"▌ "+bold+th.Text+a.name+reset+th.BgSelect+th.Subtle+" ["+a.key+"] "+reset)
			} else {
				choices = append(choices, "  "+th.Subtle+a.name+" ["+a.key+"]"+reset)
			}
		}
		b = append(b, strings.Join(choices, "  "))
		b = append(b, th.Subtle+"←→ pick · Enter answers · ↑↓/wheel scroll transcript freely"+reset)
		blocks = append(blocks, b)
	}
	return blocks
}

// inputBox keeps compatibility with callers that place the cursor at the end.
func inputBox(m Model, w int, editing bool, input string, phase int, th Theme, card bool, left int) ([]string, int, int) {
	m.InputFollow = true
	box, row, col, _ := inputBoxAt(&m, w, 48, editing, input, utf8.RuneCountInString(input), phase, th, card, left)
	return box, row, col
}

// inputBoxAt draws the composer with an independent scrollable viewport, mini
// scrollbar when text overflows, and exact wrapped cursor coordinates.
func inputBoxAt(m *Model, w, h int, editing bool, input string, cursor int, phase int, th Theme, card bool, left int) ([]string, int, int, bool) {
	bg := th.BgCard
	if !card {
		bg = th.BgUser
	}
	margin := strings.Repeat(" ", left)
	gap := reset + th.Page + strings.Repeat(" ", left)
	inner := composerInnerWidth(w, left)
	maxVis := composerMaxVis(h)

	isEmpty := input == ""
	var rows []string
	var lineStarts []int
	var curRow0, col int
	if isEmpty {
		ph := placeholder
		if m.Question != nil {
			if m.QCustom {
				ph = "Type your custom answer and press Enter (Esc to go back)"
			} else {
				ph = `Select an option above, or pick "Type your own answer"`
			}
		}
		// Keep two leading spaces before the placeholder so a block cursor at
		// column 0 sits beside the text instead of covering the first letter.
		rows = wrap(ph, max(1, inner-2))
		if len(rows) == 0 {
			rows = []string{""}
		}
		rows[0] = "  " + rows[0]
		curRow0 = 0
		col = 0
		m.InputTotal = len(rows)
		m.InputVis = len(rows)
		m.InputScroll = 0
	} else {
		vlines := layoutComposer(input, inner)
		curRow0, col = cursorInLayout(vlines, cursor)
		rows = make([]string, len(vlines))
		lineStarts = make([]int, len(vlines))
		for i, vl := range vlines {
			rows[i] = vl.Text
			lineStarts[i] = vl.Start
		}
		m.InputTotal = len(rows)
		vis := min(len(rows), maxVis)
		m.InputVis = vis
		maxScroll := max(0, len(rows)-vis)
		sc := clamp(m.InputScroll, 0, maxScroll)
		if m.InputFollow {
			if curRow0 < sc {
				sc = curRow0
			} else if curRow0 >= sc+vis {
				sc = curRow0 - vis + 1
			}
			sc = clamp(sc, 0, maxScroll)
		}
		m.InputScroll = sc
		rows = rows[sc : sc+vis]
		lineStarts = lineStarts[sc : sc+vis]
	}

	hasSel := !isEmpty && m.InputSelStart >= 0 && m.InputSelEnd > m.InputSelStart
	showBar := !isEmpty && m.InputTotal > m.InputVis
	thumbTop, thumbBot := scrollThumb(m.InputScroll, m.InputVis, m.InputTotal)
	// Hide the terminal cursor while a selection highlight is active so the
	// cursor block never overlaps or blends into selected text.
	cvis := !hasSel && (isEmpty || (curRow0 >= m.InputScroll && curRow0 < m.InputScroll+len(rows)))
	row := 1
	if !isEmpty {
		row = clamp(curRow0-m.InputScroll+1, 1, max(1, len(rows)))
	}

	line := func(s string, i int, sb string) string {
		if utf8.RuneCountInString(strip(s)) > inner {
			s = clip(s, inner)
		}
		s = strings.ReplaceAll(s, reset, reset+bg)
		pad := max(0, inner-utf8.RuneCountInString(strip(s)))
		endCh := " "
		if sb != "" {
			endCh = sb
		}
		return th.Page + margin + bg + toneFor(*m, phase, i, th) + "┃" + fgReset + " " + s + strings.Repeat(" ", pad) + endCh + reset + gap
	}

	title := composerTitle(*m)
	dashes := max(0, w-2*left-utf8.RuneCountInString(title)-2)
	top := th.Page + margin + bg + toneFor(*m, phase, 0, th) + strings.Repeat("─", dashes) + " " + bold + title + boldOff + " " + reset + gap
	out := make([]string, 0, len(rows)+5)
	out = append(out, top)
	for i, r := range rows {
		var content string
		if isEmpty {
			content = th.Subtle + r + reset
		} else if hasSel {
			content = styleComposerSelected(r, lineStarts[i], m.InputSelStart, m.InputSelEnd, th)
		} else {
			content = styleComposerText(r, th)
		}
		sb := ""
		if showBar {
			if i >= thumbTop && i < thumbBot {
				sb = th.Edge + "┃" + fgReset
			} else {
				sb = th.Muted + "│" + fgReset
			}
		}
		out = append(out, line(content, i+1, sb))
	}

	if len(m.PendingAttach) > 0 {
		var chips []string
		for _, pa := range m.PendingAttach {
			badge := "file"
			bCol := th.Accent
			if pa.IsImage {
				badge = "img"
				bCol = th.Warn
			}
			chips = append(chips, th.BgSelect+bold+bCol+" "+badge+" "+boldOff+reset+" "+th.Subtle+clip(pa.Name, 22)+reset)
		}
		out = append(out, line(strings.Join(chips, "  "), len(rows)+1, ""))
	} else {
		out = append(out, line("", len(rows)+1, ""))
	}

	mode := "EXECUTE"
	modeCol := th.Accent
	if m.Mode == "plan" {
		mode = "PLAN"
		modeCol = th.Warn
	}
	modelCol := th.Text
	model := m.Model
	switch {
	case m.Agent == "" && model == "":
		model = "no agent (/agent)"
		modelCol = th.Warn
	case model == "":
		model = "no model (/model)"
		modelCol = th.Warn
	}
	preset := m.Effort
	if preset == "" {
		preset = "auto"
	}
	meta := bold + modeCol + mode + reset + th.Muted + " │ " + reset + modelCol + model + reset + th.Muted + " │ " + reset + th.Warn + preset + reset
	if m.AnswerNow {
		meta += th.Muted + " │ " + reset + th.Ok + "ctrl+o answer now" + reset
	}
	if showBar {
		meta += th.Muted + " │ " + reset + th.Subtle + fmt.Sprintf("L%d/%d", curRow0+1, m.InputTotal) + reset
	}
	if ctxRight := contextPill(*m, th, false); ctxRight != "" {
		mw := utf8.RuneCountInString(strip(meta))
		cw := utf8.RuneCountInString(strip(ctxRight))
		if gapN := inner - mw - cw; gapN >= 2 {
			meta += strings.Repeat(" ", gapN) + ctxRight
		} else if gapN := inner - mw - cw; gapN >= 1 {
			meta += " " + ctxRight
		}
	}
	out = append(out, line(meta, len(rows)+2, ""))
	out = append(out, th.Page+margin+bg+toneFor(*m, phase, len(rows)+3, th)+strings.Repeat("▔", max(1, w-2*left))+reset+gap)
	return out, row, col, cvis
}

// composerTitle is the top-right status label on the composer border. When the
// session is idle but background shells are still running, it advertises them
// with the Down-arrow drawer cue.
func composerTitle(m Model) string {
	if (m.Status == "" || m.Status == "idle") && m.RunningProcs > 0 {
		if m.RunningProcs == 1 {
			return "↓ 1 Background shell"
		}
		return fmt.Sprintf("↓ %d Background shells", m.RunningProcs)
	}
	return statusLabel(m.Status)
}

// wrapWithCursor wraps multiline input and reports the 1-based row and 0-based
// column of the rune offset cursor.
func wrapWithCursor(input string, cursor, w int) ([]string, int, int) {
	vlines := layoutComposer(input, w)
	r0, col := cursorInLayout(vlines, cursor)
	rows := make([]string, len(vlines))
	for i, vl := range vlines {
		rows[i] = vl.Text
	}
	return rows, r0 + 1, col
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

// toneFor is the box border colour for one row. Active turns run a gentle
// colour wave; waiting stays calm and steady in the warn tone without blinking.
func toneFor(m Model, phase, row int, th Theme) string {
	switch m.Status {
	case "thinking", "running":
		return wave(phase/2+row, th)
	case "streaming":
		return wave(phase/4+row, th)
	case "loading", "compacting":
		return wave(phase/3+row, th)
	case "waiting":
		return th.Warn
	}
	if m.RunningProcs > 0 {
		return softWave(phase/10+row, th)
	}
	return th.Teal
}

func wave(p int, th Theme) string {
	const period = 16
	x := p % period
	if x > period/2 {
		x = period - x
	}
	switch {
	case x >= 6:
		return th.Vivid
	case x >= 3:
		return th.Mid
	}
	return th.Muted
}

// softWave is a gentler, lower-contrast wave for idle background shells:
// slower than WRITING and capped at Mid/Teal instead of Vivid.
func softWave(p int, th Theme) string {
	const period = 16
	x := p % period
	if x > period/2 {
		x = period - x
	}
	switch {
	case x >= 6:
		return th.Mid
	case x >= 3:
		return th.Teal
	}
	return th.Muted
}

// renderTurnFooter formats the completion telemetry line under the final reply
// of a turn: mode, model, duration, tok/s and relative age (or formatted date
// once older than 24 hours).
func renderTurnFooter(f TurnFooter, now time.Time, th Theme) string {
	var parts []string
	mode := "Execute"
	modeCol := th.Accent
	if f.Mode == "plan" {
		mode = "Plan"
		modeCol = th.Warn
	}
	parts = append(parts, modeCol+mode+reset)
	if f.Model != "" {
		parts = append(parts, th.Text+f.Model+reset)
	}
	if f.Ms > 0 {
		parts = append(parts, th.Subtle+fmtDurationMs(f.Ms)+reset)
	}
	if f.TokPerS > 0 {
		parts = append(parts, th.Subtle+fmt.Sprintf("%.1f tok/s", f.TokPerS)+reset)
	}
	if !f.At.IsZero() {
		parts = append(parts, th.Subtle+fmtRelativeAge(f.At, now)+reset)
	}
	if len(parts) <= 1 {
		return ""
	}
	return strings.Join(parts, th.Muted+" · "+reset)
}

func fmtDurationMs(ms int64) string {
	if ms < 1000 {
		return fmt.Sprintf("%dms", ms)
	}
	secs := ms / 1000
	if secs < 60 {
		return fmt.Sprintf("%.1fs", float64(ms)/1000.0)
	}
	mins := secs / 60
	remS := secs % 60
	if mins < 60 {
		return fmt.Sprintf("%dm %ds", mins, remS)
	}
	hrs := mins / 60
	remM := mins % 60
	return fmt.Sprintf("%dh %dm", hrs, remM)
}

// fmtRelativeAge renders how long ago a completion landed: "now" under 1 min,
// "Nm" under 1 hour, "Nh" under 24 hours, and "Jan 4 5:55AM" from 1 day onward.
func fmtRelativeAge(at, now time.Time) string {
	d := now.Sub(at)
	if d < time.Minute {
		return "now"
	}
	if d < time.Hour {
		return fmt.Sprintf("%dm", int(d/time.Minute))
	}
	if d < 24*time.Hour {
		return fmt.Sprintf("%dh", int(d/time.Hour))
	}
	return at.Local().Format("Jan 2 3:04PM")
}

func fmtTokens(n int) string {
	if n >= 1000 {
		return fmt.Sprintf("%.1fK", float64(n)/1000.0)
	}
	return fmt.Sprint(n)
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

// sanitizeText strips terminal escape sequences and control characters (such as
// raw carriage returns from HTTP headers) and expands tabs, so untrusted tool
// output can never move the cursor or break card backgrounds.
func sanitizeText(s string) string {
	s = strip(s)
	s = expand(s)
	var b strings.Builder
	b.Grow(len(s))
	for _, r := range s {
		if r < 0x20 || r == 0x7f {
			continue
		}
		b.WriteRune(r)
	}
	return b.String()
}

// expand turns tabs into spaces on a stop of eight.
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
	s = strings.ReplaceAll(s, "\r\n", "\n")
	s = strings.ReplaceAll(s, "\r", "")
	var out []string
	for _, para := range strings.Split(s, "\n") {
		para = sanitizeText(para)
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
			if (r >= 'A' && r <= 'Z') || (r >= 'a' && r <= 'z') {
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

func lines(s string) []string {
	s = strings.ReplaceAll(s, "\r\n", "\n")
	s = strings.ReplaceAll(s, "\r", "")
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
