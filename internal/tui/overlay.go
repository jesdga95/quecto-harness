package tui

import (
	"fmt"
	"strings"
	"unicode/utf8"
)

// command is one list entry in a palette or picker modal.
type command struct {
	Category string
	Name     string
	Badge    string
	Hint     string
	Active   bool
	run      func() bool
}

// palette is a centered list modal (command palette, pickers, settings, etc.).
type palette struct {
	Title      string
	Subtitle   string
	Query      string
	Searchable bool
	Cursor     int
	Items      []command
	Footer     string
}

// viewer is a centered scrollable document modal (git diff, memory, help, logs).
type viewer struct {
	Title    string
	Subtitle string
	Lines    []string
	Scroll   int
	Footer   string
}

// promptBox is a compact centered text input or confirmation dialog.
type promptBox struct {
	Title   string
	Message string
	Value   string
	Hint    string
	Confirm bool
}

// overlay holds at most one active modal drawn centered over the frame.
type overlay struct {
	Palette     *palette
	Viewer      *viewer
	Prompt      *promptBox
	LivePreview bool
}

// slashCmd is one entry in the inline / autocomplete popup above the composer.
type slashCmd struct {
	Name    string
	HasArgs bool
	Desc    string
}

// slashMenuState is passed into draw when the inline / popup is active.
type slashMenuState struct {
	Items  []slashCmd
	Cursor int
}

// slashCommands lists every slash command in alphabetical order for the inline
// autocomplete popup above the composer.
var slashCommands = []slashCmd{
	{Name: "/agent", Desc: "Switch active agent"},
	{Name: "/allowlist", Desc: "Manage permanently allowed prefixes"},
	{Name: "/attach", HasArgs: true, Desc: "Attach a local file or image path"},
	{Name: "/compact", Desc: "Summarize older turns to free context"},
	{Name: "/context", Desc: "Inspect context window and token breakdown"},
	{Name: "/diff", Desc: "Open Git diff and status viewer"},
	{Name: "/effort", HasArgs: true, Desc: "Set reasoning effort (auto, off, low, medium, high, xhigh)"},
	{Name: "/execute", Desc: "Switch session to Execute mode"},
	{Name: "/help", Desc: "Show keybindings and customization paths"},
	{Name: "/mcp", Desc: "Inspect and toggle MCP servers"},
	{Name: "/memory", Desc: "View saved harness memory notes"},
	{Name: "/model", Desc: "Switch model on the active agent"},
	{Name: "/new", Desc: "Start a new session"},
	{Name: "/paste", Desc: "Paste clipboard image or file locally (Ctrl+V)"},
	{Name: "/perm", Desc: "Change permission policy (ask, allowlist, full)"},
	{Name: "/plan", Desc: "Switch session to Plan mode"},
	{Name: "/project", Desc: "Switch active project folder"},
	{Name: "/ps", Desc: "View or stop background shell processes"},
	{Name: "/queue", Desc: "Manage queued prompts (reorder, edit, force send, delete)"},
	{Name: "/quit", Desc: "Exit the terminal UI"},
	{Name: "/rename", HasArgs: true, Desc: "Rename the current session"},
	{Name: "/resend", Desc: "Resend the last user message"},
	{Name: "/sessions", Desc: "Switch, rename or delete sessions"},
	{Name: "/settings", Desc: "Edit harness settings and limits"},
	{Name: "/status", Desc: "Show active mode, model, policy and context"},
	{Name: "/stop", Desc: "Stop the running turn"},
	{Name: "/theme", HasArgs: true, Desc: "Live preview and pick a theme"},
	{Name: "/theme-export", Desc: "Export a customizable theme JSON template"},
	{Name: "/todos", Desc: "Open activity drawer (todos, subagents, shells)"},
	{Name: "/tools", Desc: "Pick toolset preset or toggle individual tools"},
	{Name: "/verbosity", HasArgs: true, Desc: "Set transcript verbosity (low, medium, high)"},
}

// filterSlash returns slash commands matching the typed prefix (e.g. "/mo").
func filterSlash(typed string) []slashCmd {
	q := strings.ToLower(strings.TrimSpace(typed))
	if q == "" || q == "/" {
		return slashCommands
	}
	var prefix, sub []slashCmd
	needle := strings.TrimPrefix(q, "/")
	for _, c := range slashCommands {
		bare := strings.TrimPrefix(c.Name, "/")
		if strings.HasPrefix(bare, needle) {
			prefix = append(prefix, c)
		} else if strings.Contains(bare, needle) || strings.Contains(strings.ToLower(c.Desc), needle) {
			sub = append(sub, c)
		}
	}
	return append(prefix, sub...)
}

// renderSlashPopup draws the inline / autocomplete menu directly above the
// composer box, aligned to the composer's exact width and left margin.
func renderSlashPopup(menu slashMenuState, w, left, maxRows int, th Theme) []string {
	if len(menu.Items) == 0 || maxRows < 1 {
		return nil
	}
	vis := min(len(menu.Items), min(maxRows, 10))
	cur := clamp(menu.Cursor, 0, len(menu.Items)-1)
	start := 0
	if len(menu.Items) > vis {
		start = clamp(cur-vis/2, 0, len(menu.Items)-vis)
	}
	end := min(len(menu.Items), start+vis)

	boxW := max(20, w-2*left)
	inner := max(10, boxW-4) // left bar + space + content + scrollbar + pad
	cmdCol := clamp(inner/3, 14, 22)
	descCol := max(6, inner-cmdCol-1)

	showBar := len(menu.Items) > vis
	thumbTop, thumbBot := scrollThumb(start, vis, len(menu.Items))

	margin := strings.Repeat(" ", left)
	gap := reset + th.Page + strings.Repeat(" ", left)
	bg := th.BgModal

	out := make([]string, 0, vis)
	for i := start; i < end; i++ {
		rowIdx := i - start
		it := menu.Items[i]
		sel := i == cur
		rowBG := bg
		bar := th.Muted + "┃" + fgReset
		nameStr := th.Text + clip(it.Name, cmdCol)
		descStr := th.Subtle + clip(it.Desc, descCol)
		if sel {
			rowBG = th.BgSelect
			bar = th.Edge + "▌" + fgReset
			nameStr = bold + th.Edge + clip(it.Name, cmdCol) + boldOff
			descStr = th.Text + clip(it.Desc, descCol)
		}
		nameW := utf8.RuneCountInString(strip(nameStr))
		descW := utf8.RuneCountInString(strip(descStr))
		midGap := max(1, cmdCol-nameW+1)
		tailPad := max(0, descCol-descW)

		sb := " "
		if showBar {
			if rowIdx >= thumbTop && rowIdx < thumbBot {
				sb = th.Edge + "┃" + fgReset
			} else {
				sb = th.Muted + "│" + fgReset
			}
		}
		row := th.Page + margin + rowBG + bar + " " + nameStr + strings.Repeat(" ", midGap) + descStr + strings.Repeat(" ", tailPad) + " " + sb + reset + gap
		out = append(out, row)
	}
	return out
}

// backdropScrim dims a background frame row so a centered modal visibly pops
// forward like a translucent dark overlay. During live theme preview the theme
// colours stay visible in muted form.
func backdropScrim(s string, w int, th Theme, livePreview bool) string {
	if livePreview {
		return dim + s + reset
	}
	plain := strip(s)
	if utf8.RuneCountInString(plain) > w {
		plain = clip(plain, w)
	}
	pad := max(0, w-utf8.RuneCountInString(plain))
	return "\x1b[48;2;4;5;8m" + dim + th.Muted + plain + strings.Repeat(" ", pad) + reset
}

// paletteFrame builds the inner rows of a list modal for tests and rendering.
func paletteFrame(p palette, w, h int, th Theme) []string {
	bw := clamp(w-8, 36, 72)
	inner := bw - 4
	maxItems := clamp(h-13, 6, 18)

	var out []string
	// Header / search bar.
	title := p.Title
	if title == "" {
		title = "Commands"
	}
	if p.Searchable {
		prompt := th.Accent + "❯ " + reset
		if p.Query != "" {
			prompt += bold + th.Text + clip(p.Query, inner-12) + reset + th.Edge + "▏" + reset
		} else {
			prompt += th.Subtle + "Search " + strings.ToLower(title) + "…" + reset
		}
		out = append(out, prompt)
		out = append(out, th.Muted+strings.Repeat("─", inner)+reset)
	} else if p.Subtitle != "" {
		out = append(out, th.Subtle+clip(p.Subtitle, inner)+reset)
		out = append(out, th.Muted+strings.Repeat("─", inner)+reset)
	}

	if len(p.Items) == 0 {
		out = append(out, "", "  "+th.Subtle+"No matching entries"+reset, "")
		return out
	}

	// Build flat display rows with category headers so scrolling tracks cursor.
	type dispRow struct {
		itemIdx int
		text    string
	}
	var rows []dispRow
	lastCat := ""
	cursorRow := 0
	for i, it := range p.Items {
		if it.Category != "" && it.Category != lastCat {
			if len(rows) > 0 {
				rows = append(rows, dispRow{itemIdx: -1, text: ""})
			}
			lastCat = it.Category
			rows = append(rows, dispRow{itemIdx: -1, text: th.Subtle + bold + it.Category + reset})
		}
		if i == p.Cursor {
			cursorRow = len(rows)
		}
		badge := it.Badge
		badgeW := utf8.RuneCountInString(strip(badge))
		nameMax := max(8, inner-badgeW-5)
		label := clip(it.Name, nameMax)
		nameW := utf8.RuneCountInString(strip(label))
		gap := max(1, inner-nameW-badgeW-3)

		var line string
		if i == p.Cursor {
			lead := th.Edge + "▌ " + reset
			bStyle := th.Edge + badge + reset
			if badge == "" {
				bStyle = ""
			}
			line = th.BgSelect + lead + bold + th.Text + label + reset + th.BgSelect + strings.Repeat(" ", gap) + bStyle + " " + reset
		} else {
			dot := "  "
			if it.Active {
				dot = th.Ok + "● " + reset
			}
			bStyle := th.Subtle + badge + reset
			if badge == "" {
				bStyle = ""
			}
			line = dot + th.Text + label + reset + strings.Repeat(" ", gap) + bStyle + " "
		}
		rows = append(rows, dispRow{itemIdx: i, text: line})
	}

	// Scroll window keeping cursor visible.
	start := 0
	if len(rows) > maxItems {
		start = clamp(cursorRow-maxItems/2, 0, len(rows)-maxItems)
	}
	end := min(len(rows), start+maxItems)
	for _, r := range rows[start:end] {
		out = append(out, r.text)
	}

	// Hint line for the active item when present.
	if p.Cursor >= 0 && p.Cursor < len(p.Items) && p.Items[p.Cursor].Hint != "" {
		out = append(out, th.Muted+strings.Repeat("─", inner)+reset)
		out = append(out, th.Subtle+clip(p.Items[p.Cursor].Hint, inner)+reset)
	}

	// Overflow indicator.
	if len(rows) > maxItems {
		pos := fmt.Sprintf("%d/%d", p.Cursor+1, len(p.Items))
		out = append(out, th.Muted+pos+reset)
	}
	return out
}

// renderModalBox frames inner rows inside a crisp rounded border box on BgModal,
// returning the box rows and the box width.
func renderModalBox(title, footer string, body []string, bw int, th Theme) []string {
	inner := max(10, bw-4)
	bg := th.BgModal
	escTag := " esc "
	titleText := " " + clip(title, max(6, bw-len(escTag)-6)) + " "
	titleW := utf8.RuneCountInString(titleText)
	barLen := max(1, bw-2-titleW-len(escTag)-1)

	top := bg + th.Edge + "╭─" + bold + th.Text + titleText + boldOff + th.Muted + strings.Repeat("─", barLen) + th.Subtle + escTag + th.Edge + "╮" + reset

	out := make([]string, 0, len(body)+4)
	out = append(out, top)
	out = append(out, modalRow("", inner, bg, th))
	for _, l := range body {
		out = append(out, modalRow(l, inner, bg, th))
	}
	out = append(out, modalRow("", inner, bg, th))

	if footer != "" {
		ft := " " + clip(footer, max(6, bw-6)) + " "
		ftW := utf8.RuneCountInString(ft)
		rem := max(1, bw-2-ftW-1)
		bot := bg + th.Edge + "╰─" + th.Subtle + ft + th.Muted + strings.Repeat("─", rem) + th.Edge + "╯" + reset
		out = append(out, bot)
	} else {
		bot := bg + th.Edge + "╰" + strings.Repeat("─", bw-2) + "╯" + reset
		out = append(out, bot)
	}
	return out
}

func modalRow(content string, inner int, bg string, th Theme) string {
	// Respect lines that carry their own selection background.
	rowBG := bg
	if strings.HasPrefix(content, th.BgSelect) {
		rowBG = th.BgSelect
	}
	if utf8.RuneCountInString(strip(content)) > inner {
		content = clip(content, inner)
	}
	content = strings.ReplaceAll(content, reset, reset+rowBG)
	pad := max(0, inner-utf8.RuneCountInString(strip(content)))
	return bg + th.Edge + "│" + reset + rowBG + " " + content + strings.Repeat(" ", pad) + " " + reset + bg + th.Edge + "│" + reset
}

// buildOverlay creates the centered box lines, top row (0-based) and left column.
func buildOverlay(ov overlay, w, h int, th Theme) (box []string, top, left int) {
	switch {
	case ov.Palette != nil:
		p := *ov.Palette
		bw := clamp(w-8, 36, 72)
		title := p.Title
		if title == "" {
			title = "Commands"
		}
		footer := p.Footer
		if footer == "" {
			footer = "↑↓ move · Enter select · Esc close"
		}
		body := paletteFrame(p, w, h, th)
		box = renderModalBox(title, footer, body, bw, th)
		top = max(1, (h-len(box))/2)
		left = max(1, (w-bw)/2)
	case ov.Viewer != nil:
		v := *ov.Viewer
		bw := clamp(w-6, 44, 108)
		inner := bw - 4
		vis := clamp(h-8, 6, 36)
		var body []string
		if v.Subtitle != "" {
			body = append(body, th.Subtle+clip(v.Subtitle, inner)+reset)
			body = append(body, th.Muted+strings.Repeat("─", inner)+reset)
			vis = max(4, vis-2)
		}
		total := len(v.Lines)
		start := clamp(v.Scroll, 0, max(0, total-vis))
		end := min(total, start+vis)
		if total == 0 {
			body = append(body, th.Subtle+"(empty)"+reset)
		} else {
			for _, l := range v.Lines[start:end] {
				body = append(body, l)
			}
		}
		footer := v.Footer
		if footer == "" {
			if total > vis {
				footer = fmt.Sprintf("Lines %d-%d of %d · ↑↓ PgUp/PgDn scroll · Esc close", start+1, end, total)
			} else {
				footer = "Esc close"
			}
		}
		box = renderModalBox(v.Title, footer, body, bw, th)
		top = max(1, (h-len(box))/2)
		left = max(1, (w-bw)/2)
	case ov.Prompt != nil:
		pr := *ov.Prompt
		bw := clamp(w-12, 38, 64)
		inner := bw - 4
		var body []string
		if pr.Message != "" {
			for _, l := range wrap(pr.Message, inner) {
				body = append(body, th.Text+l+reset)
			}
			body = append(body, "")
		}
		if !pr.Confirm {
			field := th.BgSelect + " " + th.Text + clip(pr.Value, max(4, inner-4)) + th.Edge + "▏" + reset
			body = append(body, field)
		}
		if pr.Hint != "" {
			body = append(body, "", th.Subtle+clip(pr.Hint, inner)+reset)
		}
		footer := "Enter confirm · Esc cancel"
		if pr.Confirm {
			footer = "Enter confirm · Esc cancel"
		}
		box = renderModalBox(pr.Title, footer, body, bw, th)
		top = max(1, (h-len(box))/2)
		left = max(1, (w-bw)/2)
	}
	return box, top, left
}
