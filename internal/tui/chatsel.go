package tui

import (
	"strings"
	"unicode/utf8"
)

// chatSelRange is a normalized inclusive-row, half-open-column selection over
// the rendered transcript lines.
type chatSelRange struct {
	StartRow int
	StartCol int
	EndRow   int
	EndCol   int
}

func normalizeChatSel(r1, c1, r2, c2 int) *chatSelRange {
	if r1 < 0 || r2 < 0 {
		return nil
	}
	if r1 > r2 || (r1 == r2 && c1 > c2) {
		r1, c1, r2, c2 = r2, c2, r1, c1
	}
	if r1 == r2 && c1 == c2 {
		return nil
	}
	return &chatSelRange{StartRow: r1, StartCol: c1, EndRow: r2, EndCol: c2}
}

// rowCols returns the half-open visible column slice [lo, hi) selected on
// transcript row r, or (0, 0, false) when row r is outside the selection.
func (s *chatSelRange) rowCols(r, lineW int) (int, int, bool) {
	if s == nil || r < s.StartRow || r > s.EndRow || lineW <= 0 {
		return 0, 0, false
	}
	lo, hi := 0, lineW
	if r == s.StartRow {
		lo = clamp(s.StartCol, 0, lineW)
	}
	if r == s.EndRow {
		hi = clamp(s.EndCol, 0, lineW)
	}
	if lo >= hi {
		return 0, 0, false
	}
	return lo, hi, true
}

// highlightANSIRange wraps visible columns [lo, hi) of an ANSI-styled line in
// reverse video while preserving existing escapes outside the range.
func highlightANSIRange(s string, lo, hi int, th Theme) string {
	if lo >= hi {
		return s
	}
	var b strings.Builder
	b.Grow(len(s) + 24)
	vis := 0
	inEsc := false
	inSel := false
	var lastEsc strings.Builder
	var curEsc strings.Builder

	for _, r := range s {
		if inEsc {
			curEsc.WriteRune(r)
			if (r >= 'A' && r <= 'Z') || (r >= 'a' && r <= 'z') {
				inEsc = false
				seq := curEsc.String()
				curEsc.Reset()
				if seq == reset {
					lastEsc.Reset()
				} else {
					lastEsc.WriteString(seq)
				}
				if !inSel {
					b.WriteString(seq)
				}
			}
			continue
		}
		if r == '\x1b' {
			inEsc = true
			curEsc.Reset()
			curEsc.WriteRune(r)
			continue
		}
		if !inSel && vis == lo {
			b.WriteString("\x1b[7m" + th.Edge)
			inSel = true
		}
		if inSel && vis == hi {
			b.WriteString("\x1b[27m" + reset + lastEsc.String())
			inSel = false
		}
		b.WriteRune(r)
		vis++
	}
	if inSel {
		b.WriteString("\x1b[27m" + reset + lastEsc.String())
	}
	return b.String()
}

// extractChatSelection builds clean copyable text from stripped transcript
// lines over sel, stripping UI padding and box-chrome margins.
func extractChatSelection(plainLines []string, sel *chatSelRange) string {
	if sel == nil || len(plainLines) == 0 {
		return ""
	}
	start := clamp(sel.StartRow, 0, len(plainLines)-1)
	end := clamp(sel.EndRow, 0, len(plainLines)-1)
	if start > end {
		return ""
	}
	out := make([]string, 0, end-start+1)
	for r := start; r <= end; r++ {
		runes := []rune(plainLines[r])
		lo, hi, ok := sel.rowCols(r, len(runes))
		if !ok {
			if r > start && r < end {
				out = append(out, "")
			}
			continue
		}
		seg := string(runes[lo:hi])
		seg = strings.TrimRight(seg, " ")
		// When copying full lines (lo <= 5), strip decorative left card gutters
		// such as "   ┃ " or "    │ " so pasted code/prose stays clean.
		if start != end && lo <= 5 {
			seg = stripLeftGutter(seg)
		}
		out = append(out, seg)
	}
	// Trim leading/trailing all-empty padding lines captured at card edges.
	for len(out) > 1 && strings.TrimSpace(out[0]) == "" {
		out = out[1:]
	}
	for len(out) > 1 && strings.TrimSpace(out[len(out)-1]) == "" {
		out = out[:len(out)-1]
	}
	return strings.Join(out, "\n")
}

func stripLeftGutter(s string) string {
	trimmed := strings.TrimLeft(s, " ")
	for _, prefix := range []string{"┃ ", "│ ", "╭─ ", "╰"} {
		if strings.HasPrefix(trimmed, prefix) {
			if prefix == "╰" {
				return ""
			}
			return strings.TrimPrefix(trimmed, prefix)
		}
	}
	// Plain indented assistant prose has a 4-space left margin.
	if strings.HasPrefix(s, "    ") {
		return s[4:]
	}
	if strings.HasPrefix(s, "  ") {
		return s[2:]
	}
	return s
}

// trimContentBounds returns the first and last non-space rune columns on a
// plain transcript line (excluding decorative ┃/│ gutters) for triple-click.
func trimContentBounds(line string) (int, int) {
	runes := []rune(line)
	lo := 0
	for lo < len(runes) && (runes[lo] == ' ' || runes[lo] == '┃' || runes[lo] == '│') {
		lo++
	}
	hi := len(runes)
	for hi > lo && runes[hi-1] == ' ' {
		hi--
	}
	return lo, hi
}

func visibleLen(s string) int {
	return utf8.RuneCountInString(strip(s))
}
