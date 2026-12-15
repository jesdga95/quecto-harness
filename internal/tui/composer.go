package tui

import (
	"strings"
	"unicode/utf8"
)

// visualLine maps one wrapped visual row of the composer back to its exact
// rune range [Start, End] inside the raw input string.
type visualLine struct {
	Text  string
	Start int // inclusive rune index in input
	End   int // exclusive rune index of visible text (excluding trailing soft-wrap space or newline)
	Next  int // rune index where the next visual line starts
}

// composerMaxVis returns how many text rows the composer may show at terminal
// height h while leaving room for the transcript and chrome.
func composerMaxVis(h int) int {
	return clamp(h/3, 4, 14)
}

// composerInnerWidth returns the text width inside the composer at terminal
// width w and left margin left.
func composerInnerWidth(w, left int) int {
	return max(1, w-2*left-3)
}

// layoutComposer wraps multiline input into visual lines with exact rune
// offsets so rendering, Up/Down cursor navigation, click-to-cursor and
// independent composer scrolling all agree to the single cell.
func layoutComposer(input string, w int) []visualLine {
	if w < 1 {
		w = 1
	}
	var out []visualLine
	pos := 0
	paras := strings.Split(input, "\n")
	for pi, para := range paras {
		pr := []rune(para)
		pLen := len(pr)
		if pLen == 0 {
			next := pos
			if pi < len(paras)-1 {
				next = pos + 1
			}
			out = append(out, visualLine{Text: "", Start: pos, End: pos, Next: next})
			pos = next
			continue
		}
		offset := 0
		for offset < pLen {
			rem := pLen - offset
			take := rem
			nextOffset := pLen
			if rem > w {
				take = w
				nextOffset = offset + w
				for k := offset + w; k > offset; k-- {
					if pr[k-1] == ' ' {
						take = k - offset
						nextOffset = k
						break
					}
				}
			}
			rawSeg := string(pr[offset : offset+take])
			seg := rawSeg
			// Only trim the trailing break space on a soft-wrapped line; keep
			// trailing spaces the user explicitly typed at the end of a line so
			// the cursor advances with every space keystroke.
			if nextOffset < pLen {
				seg = strings.TrimRight(rawSeg, " ")
			}
			visEnd := offset + utf8.RuneCountInString(seg)
			nextRune := pos + nextOffset
			if nextOffset == pLen && pi < len(paras)-1 {
				nextRune = pos + pLen + 1
			}
			out = append(out, visualLine{
				Text:  seg,
				Start: pos + offset,
				End:   pos + visEnd,
				Next:  nextRune,
			})
			offset = nextOffset
		}
		pos += pLen
		if pi < len(paras)-1 {
			pos++
		}
	}
	if len(out) == 0 {
		out = []visualLine{{Text: "", Start: 0, End: 0, Next: 0}}
	}
	return out
}

// cursorInLayout finds the 0-based (row, col) of rune offset cursor inside
// layoutComposer's visual lines.
func cursorInLayout(lines []visualLine, cursor int) (int, int) {
	if len(lines) == 0 {
		return 0, 0
	}
	for i, l := range lines {
		isLast := i == len(lines)-1
		if cursor < l.Start {
			return i, 0
		}
		// Cursor belongs on this line if it falls before Next, or at the very
		// end of the last line (or right before a hard newline).
		if cursor <= l.End {
			return i, cursor - l.Start
		}
		if cursor < l.Next {
			return i, min(utf8.RuneCountInString(l.Text)+1, cursor-l.Start)
		}
		if isLast {
			return i, utf8.RuneCountInString(l.Text)
		}
	}
	last := lines[len(lines)-1]
	return len(lines) - 1, utf8.RuneCountInString(last.Text)
}

// runeAtLayout converts a 0-based (row, col) inside visual lines back to the
// closest valid rune offset in the raw input.
func runeAtLayout(lines []visualLine, row, col int) int {
	if len(lines) == 0 {
		return 0
	}
	row = clamp(row, 0, len(lines)-1)
	l := lines[row]
	lineLen := l.End - l.Start
	return l.Start + clamp(col, 0, lineLen)
}
