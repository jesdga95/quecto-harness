package tui

import (
	"encoding/json"
	"fmt"
	"strings"
	"unicode/utf8"
)

const (
	italic    = "\x1b[3m"
	italicOff = "\x1b[23m"
)

// renderMarkdown formats assistant prose into wrapped terminal rows with
// headings, lists, blockquotes, fenced code blocks and inline emphasis.
func renderMarkdown(text string, w int, th Theme) []string {
	if w < 8 {
		w = 8
	}
	raw := strings.Split(strings.ReplaceAll(text, "\r\n", "\n"), "\n")
	var out []string
	inCode := false
	codeLang := ""
	for i := 0; i < len(raw); i++ {
		line := raw[i]
		trim := strings.TrimSpace(line)
		if strings.HasPrefix(trim, "```") {
			if !inCode {
				inCode = true
				codeLang = strings.TrimSpace(strings.TrimPrefix(trim, "```"))
				tag := "code"
				if codeLang != "" {
					tag = codeLang
				}
				rule := max(2, w-len(tag)-6)
				out = append(out, "  "+th.Muted+"╭─ "+reset+th.Accent+tag+reset+" "+th.Muted+strings.Repeat("─", rule)+reset)
			} else {
				inCode = false
				codeLang = ""
				out = append(out, "  "+th.Muted+"╰"+strings.Repeat("─", max(2, w-3))+reset)
			}
			continue
		}
		if inCode {
			expanded := sanitizeText(line)
			if utf8.RuneCountInString(expanded) > w-5 {
				for _, seg := range hardWrap(expanded, w-5) {
					out = append(out, "  "+th.Muted+"│ "+reset+th.Text+seg+reset)
				}
			} else {
				out = append(out, "  "+th.Muted+"│ "+reset+th.Text+expanded+reset)
			}
			continue
		}
		if trim == "" {
			out = append(out, "")
			continue
		}
		// GFM Markdown table: header row followed by |---| separator row.
		if i+1 < len(raw) && isTableRow(trim) && isTableSep(strings.TrimSpace(raw[i+1])) {
			end := i + 2
			for end < len(raw) && isTableRow(strings.TrimSpace(raw[end])) {
				end++
			}
			out = append(out, renderTable(raw[i:end], w-4, th)...)
			i = end - 1
			continue
		}
		// Preserve pre-aligned ASCII/box-drawing diagrams without prose reflow.
		if isDiagramLine(line) {
			expanded := sanitizeText(line)
			if utf8.RuneCountInString(expanded) > w-4 {
				expanded = clip(expanded, w-4)
			}
			out = append(out, "  "+th.Text+expanded+reset)
			continue
		}
		// Horizontal rule.
		if isRule(trim) {
			out = append(out, "  "+th.Muted+strings.Repeat("─", max(4, min(w-4, 48)))+reset)
			continue
		}
		// Headings.
		if lvl, title, ok := parseHeading(trim); ok {
			col := th.Edge
			if lvl >= 3 {
				col = th.Teal
			}
			for _, wl := range wrap(title, w-4) {
				out = append(out, "  "+bold+col+wl+reset)
			}
			continue
		}
		// Blockquote.
		if strings.HasPrefix(trim, "> ") || trim == ">" {
			body := strings.TrimPrefix(strings.TrimPrefix(trim, "> "), ">")
			for _, wl := range wrap(body, w-6) {
				out = append(out, "  "+th.Teal+"│ "+reset+th.Subtle+styleInline(wl, th)+reset)
			}
			continue
		}
		// Unordered list item.
		if indentN, bulletBody, ok := parseBullet(line); ok {
			pad := strings.Repeat(" ", min(indentN, 6))
			avail := max(8, w-4-len(pad)-2)
			wrapped := wrap(bulletBody, avail)
			if len(wrapped) == 0 {
				wrapped = []string{""}
			}
			for i, wl := range wrapped {
				if i == 0 {
					out = append(out, "  "+pad+th.Accent+"• "+reset+styleInline(wl, th))
				} else {
					out = append(out, "  "+pad+"  "+styleInline(wl, th))
				}
			}
			continue
		}
		// Ordered list item.
		if indentN, num, itemBody, ok := parseNumbered(line); ok {
			pad := strings.Repeat(" ", min(indentN, 6))
			prefix := num + ". "
			avail := max(8, w-4-len(pad)-len(prefix))
			wrapped := wrap(itemBody, avail)
			if len(wrapped) == 0 {
				wrapped = []string{""}
			}
			hang := strings.Repeat(" ", len(prefix))
			for i, wl := range wrapped {
				if i == 0 {
					out = append(out, "  "+pad+th.Accent+prefix+reset+styleInline(wl, th))
				} else {
					out = append(out, "  "+pad+hang+styleInline(wl, th))
				}
			}
			continue
		}
		// Plain paragraph line.
		for _, wl := range wrap(line, w-4) {
			out = append(out, "  "+styleInline(wl, th))
		}
	}
	if inCode {
		out = append(out, "  "+th.Muted+"╰"+strings.Repeat("─", max(2, w-3))+reset)
	}
	return out
}

func isRule(s string) bool {
	if len(s) < 3 {
		return false
	}
	ch := s[0]
	if ch != '-' && ch != '*' && ch != '_' {
		return false
	}
	for i := 0; i < len(s); i++ {
		if s[i] != ch && s[i] != ' ' {
			return false
		}
	}
	return true
}

func isTableRow(s string) bool {
	return strings.Contains(s, "|") && (strings.HasPrefix(s, "|") || strings.Count(s, "|") >= 2)
}

func isTableSep(s string) bool {
	if !strings.Contains(s, "-") || !strings.Contains(s, "|") {
		return false
	}
	cells := splitTableCells(s)
	if len(cells) == 0 {
		return false
	}
	for _, c := range cells {
		t := strings.TrimSpace(c)
		if t == "" {
			return false
		}
		dashes := 0
		for _, r := range t {
			switch r {
			case '-':
				dashes++
			case ':':
			default:
				return false
			}
		}
		if dashes == 0 {
			return false
		}
	}
	return true
}

func splitTableCells(line string) []string {
	s := strings.TrimSpace(line)
	s = strings.TrimPrefix(s, "|")
	s = strings.TrimSuffix(s, "|")
	parts := strings.Split(s, "|")
	for i := range parts {
		parts[i] = strings.TrimSpace(parts[i])
	}
	return parts
}

func isDiagramLine(s string) bool {
	for _, r := range s {
		if r >= 0x2500 && r <= 0x257F { // Unicode box-drawing block
			return true
		}
	}
	t := strings.TrimSpace(s)
	return strings.HasPrefix(t, "+---") || strings.HasPrefix(t, "+===")
}

// renderTable formats a GFM markdown table into aligned Unicode box-drawing
// rows with per-cell wrapping and inline emphasis support.
func renderTable(rows []string, maxW int, th Theme) []string {
	if len(rows) < 2 {
		return nil
	}
	if maxW < 16 {
		maxW = 16
	}
	header := splitTableCells(rows[0])
	seps := splitTableCells(rows[1])
	cols := max(len(header), len(seps))
	body := make([][]string, 0, len(rows)-2)
	for _, r := range rows[2:] {
		cells := splitTableCells(r)
		if len(cells) > cols {
			cols = len(cells)
		}
		body = append(body, cells)
	}
	if cols == 0 {
		return nil
	}

	// Column alignment from separator row (:---, :---:, ---:).
	aligns := make([]byte, cols)
	for c := 0; c < cols; c++ {
		aligns[c] = 'l'
		if c < len(seps) {
			t := strings.TrimSpace(seps[c])
			left := strings.HasPrefix(t, ":")
			right := strings.HasSuffix(t, ":")
			if left && right {
				aligns[c] = 'c'
			} else if right {
				aligns[c] = 'r'
			}
		}
	}

	// Measure natural visible width per column (after stripping markdown markers).
	colW := make([]int, cols)
	measureRow := func(cells []string) {
		for c := 0; c < cols && c < len(cells); c++ {
			vis := utf8.RuneCountInString(strip(styleInline(cells[c], th)))
			if vis > colW[c] {
				colW[c] = vis
			}
		}
	}
	measureRow(header)
	for _, r := range body {
		measureRow(r)
	}
	for c := range colW {
		if colW[c] < 3 {
			colW[c] = 3
		}
	}

	// Fit total table width (cols*3 + 1 chrome + sum(colW)) inside maxW by
	// trimming the widest columns first.
	chrome := cols*3 + 1
	avail := max(cols*3, maxW-chrome)
	sumW := func() int {
		s := 0
		for _, cw := range colW {
			s += cw
		}
		return s
	}
	for sumW() > avail {
		widest := 0
		for c := 1; c < cols; c++ {
			if colW[c] > colW[widest] {
				widest = c
			}
		}
		if colW[widest] <= 4 {
			break
		}
		colW[widest]--
	}

	borderLine := func(l, mid, r string) string {
		var b strings.Builder
		b.WriteString("  " + th.Muted + l)
		for c, cw := range colW {
			b.WriteString(strings.Repeat("─", cw+2))
			if c < cols-1 {
				b.WriteString(mid)
			}
		}
		b.WriteString(r + reset)
		return b.String()
	}

	formatCell := func(plain string, cw int, align byte, isHead bool) string {
		var styled string
		if isHead {
			styled = bold + th.Edge + sanitizeText(plain) + reset
		} else {
			styled = styleInline(plain, th)
		}
		vis := utf8.RuneCountInString(strip(styled))
		if vis > cw {
			styled = clip(styled, cw)
			vis = cw
		}
		pad := max(0, cw-vis)
		switch align {
		case 'r':
			return strings.Repeat(" ", pad) + styled
		case 'c':
			lp := pad / 2
			return strings.Repeat(" ", lp) + styled + strings.Repeat(" ", pad-lp)
		default:
			return styled + strings.Repeat(" ", pad)
		}
	}

	emitRow := func(cells []string, isHead bool) []string {
		wrapped := make([][]string, cols)
		maxLines := 1
		for c := 0; c < cols; c++ {
			txt := ""
			if c < len(cells) {
				txt = cells[c]
			}
			// Keep intact on one line whenever the rendered visible width fits,
			// so inline `code` or **bold** markers never force a spurious wrap.
			visW := utf8.RuneCountInString(strip(styleInline(txt, th)))
			var cellLines []string
			if visW <= colW[c] {
				cellLines = []string{txt}
			} else {
				cellLines = wrap(strip(styleInline(txt, th)), colW[c])
			}
			if len(cellLines) == 0 {
				cellLines = []string{""}
			}
			wrapped[c] = cellLines
			if len(cellLines) > maxLines {
				maxLines = len(cellLines)
			}
		}
		res := make([]string, 0, maxLines)
		for li := 0; li < maxLines; li++ {
			var b strings.Builder
			b.WriteString("  " + th.Muted + "│" + reset)
			for c := 0; c < cols; c++ {
				seg := ""
				if li < len(wrapped[c]) {
					seg = wrapped[c][li]
				}
				b.WriteString(" " + formatCell(seg, colW[c], aligns[c], isHead) + " " + th.Muted + "│" + reset)
			}
			res = append(res, b.String())
		}
		return res
	}

	var out []string
	out = append(out, borderLine("╭", "┬", "╮"))
	out = append(out, emitRow(header, true)...)
	out = append(out, borderLine("├", "┼", "┤"))
	for _, r := range body {
		out = append(out, emitRow(r, false)...)
	}
	out = append(out, borderLine("╰", "┴", "╯"))
	return out
}

func parseHeading(s string) (int, string, bool) {
	n := 0
	for n < len(s) && s[n] == '#' && n < 6 {
		n++
	}
	if n == 0 || n >= len(s) || s[n] != ' ' {
		return 0, "", false
	}
	return n, strings.TrimSpace(s[n+1:]), true
}

func parseBullet(s string) (int, string, bool) {
	spaces := 0
	for spaces < len(s) && s[spaces] == ' ' {
		spaces++
	}
	rest := s[spaces:]
	if strings.HasPrefix(rest, "- ") || strings.HasPrefix(rest, "* ") || strings.HasPrefix(rest, "• ") {
		return spaces, strings.TrimSpace(rest[2:]), true
	}
	return 0, "", false
}

func parseNumbered(s string) (int, string, string, bool) {
	spaces := 0
	for spaces < len(s) && s[spaces] == ' ' {
		spaces++
	}
	rest := s[spaces:]
	i := 0
	for i < len(rest) && rest[i] >= '0' && rest[i] <= '9' && i < 3 {
		i++
	}
	if i == 0 || i+1 >= len(rest) || rest[i] != '.' || rest[i+1] != ' ' {
		return 0, "", "", false
	}
	return spaces, rest[:i], strings.TrimSpace(rest[i+2:]), true
}

func hardWrap(s string, w int) []string {
	if w < 1 {
		w = 1
	}
	var out []string
	for utf8.RuneCountInString(s) > w {
		cut := runeCut(s, w)
		out = append(out, s[:cut])
		s = s[cut:]
	}
	out = append(out, s)
	return out
}

// styleInline renders `code`, **bold** and *italic* spans inside one line.
func styleInline(s string, th Theme) string {
	var b strings.Builder
	b.WriteString(th.Text)
	r := []rune(s)
	n := len(r)
	for i := 0; i < n; {
		// Inline code.
		if r[i] == '`' {
			end := -1
			for j := i + 1; j < n; j++ {
				if r[j] == '`' {
					end = j
					break
				}
			}
			if end > i+1 {
				b.WriteString(th.BgCode + th.Vivid)
				b.WriteString(string(r[i+1 : end]))
				b.WriteString(reset + th.Text)
				i = end + 1
				continue
			}
		}
		// Bold (**...**).
		if i+1 < n && r[i] == '*' && r[i+1] == '*' {
			end := -1
			for j := i + 2; j+1 < n; j++ {
				if r[j] == '*' && r[j+1] == '*' {
					end = j
					break
				}
			}
			if end > i+2 {
				b.WriteString(bold + th.Edge)
				b.WriteString(string(r[i+2 : end]))
				b.WriteString(boldOff + th.Text)
				i = end + 2
				continue
			}
		}
		// Italic (*...*).
		if r[i] == '*' && (i == 0 || r[i-1] == ' ' || r[i-1] == '(') {
			end := -1
			for j := i + 1; j < n; j++ {
				if r[j] == '*' && j > i+1 {
					end = j
					break
				}
			}
			if end > i+1 {
				b.WriteString(italic + th.Subtle)
				b.WriteString(string(r[i+1 : end]))
				b.WriteString(italicOff + th.Text)
				i = end + 1
				continue
			}
		}
		b.WriteRune(r[i])
		i++
	}
	b.WriteString(reset)
	return b.String()
}

// formatToolCall extracts a human-readable label and summary from a tool call
// so the transcript shows "$ ls -la" instead of raw JSON.
func formatToolCall(name, rawArgs string) (label, summary, detail string) {
	label = name
	var args map[string]any
	parsed := json.Unmarshal([]byte(rawArgs), &args) == nil && args != nil

	str := func(keys ...string) string {
		for _, k := range keys {
			if v, ok := args[k].(string); ok && strings.TrimSpace(v) != "" {
				return oneLine(v)
			}
		}
		return ""
	}
	num := func(k string) int {
		if v, ok := args[k].(float64); ok {
			return int(v)
		}
		return 0
	}

	switch {
	case name == "bash":
		label = "$"
		if parsed {
			summary = str("command", "cmd")
			detail = str("description")
		}
	case name == "read":
		label = "read"
		if parsed {
			summary = str("path", "file_path")
			if off := num("offset"); off > 0 {
				if lim := num("limit"); lim > 0 {
					detail = fmt.Sprintf("L%d-%d", off, off+lim-1)
				} else {
					detail = fmt.Sprintf("L%d+", off)
				}
			}
		}
	case name == "edit":
		label = "edit"
		if parsed {
			summary = str("path", "file_path")
		}
	case name == "write":
		label = "write"
		if parsed {
			summary = str("path", "file_path")
		}
	case name == "grep":
		label = "grep"
		if parsed {
			if pat := str("pattern", "query"); pat != "" {
				summary = `"` + pat + `"`
			}
			detail = str("path", "include", "glob")
		}
	case name == "web_search":
		label = "search"
		if parsed {
			if q := str("query"); q != "" {
				summary = `"` + q + `"`
			}
		}
	case name == "subagent":
		label = "agent"
		if parsed {
			ag := str("agent")
			task := str("task", "prompt", "description")
			if ag != "" && task != "" {
				summary = ag + " · " + task
			} else if ag != "" {
				summary = ag
			} else {
				summary = task
			}
		}
	case name == "todo_write":
		label = "todos"
		if parsed {
			if rawList, ok := args["todos"].([]any); ok {
				done := 0
				for _, x := range rawList {
					if m, ok := x.(map[string]any); ok && m["status"] == "done" {
						done++
					}
				}
				summary = fmt.Sprintf("%d/%d completed", done, len(rawList))
			}
		}
	case name == "ask_user_question":
		label = "question"
		if parsed {
			if rawQs, ok := args["questions"].([]any); ok && len(rawQs) > 0 {
				if first, ok := rawQs[0].(map[string]any); ok {
					if q, ok := first["question"].(string); ok {
						summary = oneLine(q)
					}
				}
				if len(rawQs) > 1 {
					detail = fmt.Sprintf("%d questions", len(rawQs))
				}
			}
		}
	case name == "exit_plan_mode":
		label = "plan approval"
	case name == "write_plan":
		label = "plan"
		if parsed {
			summary = str("title", "summary")
		}
	case name == "remember":
		label = "remember"
		if parsed {
			summary = str("note", "text", "content")
		}
	case name == "read_image":
		label = "image"
		if parsed {
			summary = str("path")
		}
	case strings.HasPrefix(name, "mcp__"):
		parts := strings.SplitN(strings.TrimPrefix(name, "mcp__"), "__", 2)
		if len(parts) == 2 {
			label = "mcp:" + parts[0] + "/" + parts[1]
		}
		if parsed {
			for k, v := range args {
				if s, ok := v.(string); ok && strings.TrimSpace(s) != "" {
					summary = k + "=" + oneLine(s)
					break
				}
			}
		}
	}

	if summary == "" && strings.TrimSpace(rawArgs) != "" && strings.TrimSpace(rawArgs) != "{}" {
		if !parsed {
			summary = oneLine(rawArgs)
		} else {
			summary = str("path", "command", "query", "text", "id", "name")
		}
	}
	return label, summary, detail
}

// styleDiffLine colours one unified diff line.
func styleDiffLine(l string, w int, th Theme) string {
	clean := sanitizeText(l)
	s := clip(clean, w)
	switch {
	case strings.HasPrefix(clean, "+++") || strings.HasPrefix(clean, "---") || strings.HasPrefix(clean, "diff --git"):
		return bold + th.Edge + s + reset
	case strings.HasPrefix(clean, "@@"):
		return th.Accent + s + reset
	case strings.HasPrefix(clean, "+"):
		return th.Ok + s + reset
	case strings.HasPrefix(clean, "-"):
		return th.Red + s + reset
	default:
		return th.Subtle + s + reset
	}
}

// isDiffTool reports whether a tool output commonly contains unified diff lines.
func isDiffTool(name string) bool {
	return name == "edit" || name == "write"
}
