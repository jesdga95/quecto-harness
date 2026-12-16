package tui

import (
	"fmt"
	"strings"
	"unicode/utf8"
)

// drawerTab identifies which tab of the bottom activity drawer is open.
type drawerTab int

const (
	tabTodos drawerTab = iota
	tabSubagents
	tabShells
)

type drawerState struct {
	Open         bool
	Tab          drawerTab
	Cursor       int
	ShowInactive bool
}

// renderDrawer builds the OpenCode-style tabbed activity drawer anchored in
// place of the composer at the bottom of the screen.
func renderDrawer(m Model, procs []BackgroundProc, st drawerState, w, left int, th Theme) []string {
	bw := max(36, w-2*left)
	inner := max(20, bw-4) // bar + space + content + space
	bg := th.BgModal
	margin := strings.Repeat(" ", left)
	gap := reset + th.Page + strings.Repeat(" ", left)

	// Count active items for subtle tab badges.
	todoDone := 0
	for _, td := range m.Todos {
		if td.Status == "done" || td.Status == "completed" {
			todoDone++
		}
	}
	subActive := 0
	for _, ch := range m.children {
		if ch.State != "" && ch.State != "idle" && ch.State != "stopped" && ch.State != "failed" {
			subActive++
		}
	}
	shellActive := 0
	for _, p := range procs {
		if p.Status == "running" {
			shellActive++
		}
	}

	tabLabel := func(t drawerTab, name string, badge string) string {
		txt := name
		if badge != "" {
			txt += " " + badge
		}
		if st.Tab == t {
			return bold + th.Text + txt + reset
		}
		return th.Subtle + txt + reset
	}
	tBadge := ""
	if len(m.Todos) > 0 {
		tBadge = fmt.Sprintf("%d/%d", todoDone, len(m.Todos))
	}
	sBadge := ""
	if subActive > 0 {
		sBadge = fmt.Sprint(subActive)
	} else if len(m.children) > 0 && st.ShowInactive {
		sBadge = fmt.Sprint(len(m.children))
	}
	pBadge := ""
	if shellActive > 0 {
		pBadge = fmt.Sprint(shellActive)
	} else if len(procs) > 0 && st.ShowInactive {
		pBadge = fmt.Sprint(len(procs))
	}

	tabs := tabLabel(tabTodos, "Todos", tBadge) + "   " +
		tabLabel(tabSubagents, "Subagents", sBadge) + "   " +
		tabLabel(tabShells, "Shells", pBadge)
	esc := th.Subtle + "esc" + reset
	headGap := max(1, inner-utf8.RuneCountInString(strip(tabs))-utf8.RuneCountInString(strip(esc)))
	header := tabs + strings.Repeat(" ", headGap) + esc

	// Build tab body rows (fixed comfortable height of 5..8 rows).
	var body []string
	switch st.Tab {
	case tabTodos:
		if len(m.Todos) == 0 {
			body = append(body, th.Subtle+"No active todos"+reset)
		} else {
			cur := clamp(st.Cursor, 0, len(m.Todos)-1)
			vis := min(len(m.Todos), 7)
			start := clamp(cur-vis/2, 0, max(0, len(m.Todos)-vis))
			for i := start; i < min(len(m.Todos), start+vis); i++ {
				td := m.Todos[i]
				mark := th.Subtle + "[ ]" + reset
				col := th.Text
				switch td.Status {
				case "completed", "done":
					mark = th.Ok + "[✓]" + reset
					col = th.Subtle
				case "in_progress":
					mark = th.Warn + "[▸]" + reset
					col = bold + th.Text
				}
				lbl := clip(sanitizeText(td.label()), max(10, inner-8))
				if i == cur {
					body = append(body, th.BgSelect+th.Edge+"▌ "+reset+th.BgSelect+mark+" "+col+lbl+reset)
				} else {
					body = append(body, "  "+mark+" "+col+lbl+reset)
				}
			}
		}
	case tabSubagents:
		kids := filterSubagents(m.children, st.ShowInactive)
		if len(kids) == 0 {
			if len(m.children) > 0 && !st.ShowInactive {
				body = append(body, th.Subtle+fmt.Sprintf("No active subagents (%d finished, press ctrl+a to show)", len(m.children))+reset)
			} else {
				body = append(body, th.Subtle+"No active subagents"+reset)
			}
		} else {
			cur := clamp(st.Cursor, 0, len(kids)-1)
			vis := min(len(kids), 7)
			start := clamp(cur-vis/2, 0, max(0, len(kids)-vis))
			for i := start; i < min(len(kids), start+vis); i++ {
				ch := kids[i]
				dot := th.Subtle + "○" + reset
				if ch.State != "" && ch.State != "idle" && ch.State != "stopped" && ch.State != "failed" {
					dot = th.Ok + "●" + reset
				}
				title := nonEmpty(ch.Title, ch.ID)
				right := nonEmpty(ch.Agent, "agent") + " · " + nonEmpty(ch.State, "idle")
				rw := utf8.RuneCountInString(right)
				lbl := clip(sanitizeText(title), max(8, inner-rw-8))
				sp := max(1, inner-utf8.RuneCountInString(lbl)-rw-5)
				if i == cur {
					body = append(body, th.BgSelect+th.Edge+"▌ "+reset+th.BgSelect+dot+" "+bold+th.Text+lbl+strings.Repeat(" ", sp)+th.Edge+right+reset)
				} else {
					body = append(body, "  "+dot+" "+th.Text+lbl+strings.Repeat(" ", sp)+th.Subtle+right+reset)
				}
			}
		}
	case tabShells:
		ps := filterProcs(procs, st.ShowInactive)
		if len(ps) == 0 {
			if len(procs) > 0 && !st.ShowInactive {
				body = append(body, th.Subtle+fmt.Sprintf("No running shells (%d finished, press ctrl+a to show)", len(procs))+reset)
			} else {
				body = append(body, th.Subtle+"No active background shells"+reset)
			}
		} else {
			cur := clamp(st.Cursor, 0, len(ps)-1)
			vis := min(len(ps), 7)
			start := clamp(cur-vis/2, 0, max(0, len(ps)-vis))
			for i := start; i < min(len(ps), start+vis); i++ {
				p := ps[i]
				dot := th.Subtle + "○" + reset
				if p.Status == "running" {
					dot = th.Warn + "●" + reset
				}
				right := p.Status
				if p.ExitCode != nil {
					right = fmt.Sprintf("%s (%d)", p.Status, *p.ExitCode)
				}
				rw := utf8.RuneCountInString(right)
				lbl := clip(sanitizeText(p.Command), max(8, inner-rw-8))
				sp := max(1, inner-utf8.RuneCountInString(lbl)-rw-5)
				if i == cur {
					body = append(body, th.BgSelect+th.Edge+"▌ "+reset+th.BgSelect+dot+" "+bold+th.Text+lbl+strings.Repeat(" ", sp)+th.Edge+right+reset)
				} else {
					body = append(body, "  "+dot+" "+th.Text+lbl+strings.Repeat(" ", sp)+th.Subtle+right+reset)
				}
			}
		}
	}

	for len(body) < 4 {
		body = append(body, "")
	}

	// Footer hints matching the compact OpenCode style.
	var footParts []string
	if st.Tab == tabSubagents || st.Tab == tabShells {
		lbl := "show inactive"
		if st.ShowInactive {
			lbl = "hide inactive"
		}
		footParts = append(footParts, bold+th.Text+lbl+reset+" "+th.Subtle+"ctrl+a"+reset)
	}
	footParts = append(footParts, bold+th.Text+"tabs"+reset+" "+th.Subtle+"←/→"+reset)
	switch st.Tab {
	case tabSubagents:
		footParts = append(footParts, bold+th.Text+"open"+reset+" "+th.Subtle+"enter"+reset)
	case tabShells:
		footParts = append(footParts, bold+th.Text+"output"+reset+" "+th.Subtle+"enter"+reset, bold+th.Text+"stop"+reset+" "+th.Subtle+"x"+reset)
	}
	foot := strings.Join(footParts, "   ")

	row := func(s string) string {
		rowBG := bg
		if strings.HasPrefix(s, th.BgSelect) {
			rowBG = th.BgSelect
		}
		if utf8.RuneCountInString(strip(s)) > inner {
			s = clip(s, inner)
		}
		s = strings.ReplaceAll(s, reset, reset+rowBG)
		pad := max(0, inner-utf8.RuneCountInString(strip(s)))
		return th.Page + margin + bg + th.Edge + "┃" + reset + rowBG + " " + s + strings.Repeat(" ", pad) + " " + reset + gap
	}

	out := make([]string, 0, len(body)+5)
	out = append(out, row(""))
	out = append(out, row(header))
	out = append(out, row(""))
	for _, l := range body {
		out = append(out, row(l))
	}
	out = append(out, row(""))
	out = append(out, row(foot))
	return out
}

func filterSubagents(all []Child, showInactive bool) []Child {
	if showInactive {
		return all
	}
	var out []Child
	for _, ch := range all {
		if ch.State != "" && ch.State != "idle" && ch.State != "stopped" && ch.State != "failed" {
			out = append(out, ch)
		}
	}
	return out
}

func filterProcs(all []BackgroundProc, showInactive bool) []BackgroundProc {
	if showInactive {
		return all
	}
	var out []BackgroundProc
	for _, p := range all {
		if p.Status == "running" {
			out = append(out, p)
		}
	}
	return out
}

func (a *app) openDrawer(tab drawerTab) {
	if a.c != nil && a.root != nil && a.m.ID != "" {
		if ps, err := a.c.Processes(a.root, a.m.ID); err == nil {
			a.procs = ps
			running := 0
			for _, p := range ps {
				if p.Status == "running" {
					running++
				}
			}
			a.mu.Lock()
			a.m.RunningProcs = running
			a.mu.Unlock()
		}
	}
	a.mu.Lock()
	a.drawer.Open = true
	a.drawer.Tab = tab
	a.drawer.Cursor = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) openDefaultDrawer() {
	a.mu.Lock()
	hasTodos := len(a.m.Todos) > 0
	hasKids := len(a.m.children) > 0
	hasProcs := a.m.RunningProcs > 0
	a.mu.Unlock()
	tab := tabTodos
	if hasProcs && !hasTodos {
		tab = tabShells
	} else if !hasTodos && hasKids {
		tab = tabSubagents
	}
	a.openDrawer(tab)
}

func (a *app) drawerCount() int {
	switch a.drawer.Tab {
	case tabTodos:
		return len(a.m.Todos)
	case tabSubagents:
		return len(filterSubagents(a.m.children, a.drawer.ShowInactive))
	case tabShells:
		return len(filterProcs(a.procs, a.drawer.ShowInactive))
	}
	return 0
}

func (a *app) drawerKey(k key) (bool, error) {
	switch {
	case k.is("esc") || k.is("ctrl-t"):
		a.mu.Lock()
		a.drawer.Open = false
		a.mu.Unlock()
	case k.is("ctrl-c"):
		return true, nil
	case k.is("left"):
		a.drawer.Tab = (a.drawer.Tab + 2) % 3
		a.drawer.Cursor = 0
		if a.drawer.Tab == tabShells && a.c != nil && a.root != nil && a.m.ID != "" {
			if ps, err := a.c.Processes(a.root, a.m.ID); err == nil {
				a.procs = ps
			}
		}
	case k.is("right") || k.is("tab"):
		a.drawer.Tab = (a.drawer.Tab + 1) % 3
		a.drawer.Cursor = 0
		if a.drawer.Tab == tabShells && a.c != nil && a.root != nil && a.m.ID != "" {
			if ps, err := a.c.Processes(a.root, a.m.ID); err == nil {
				a.procs = ps
			}
		}
	case k.is("up") || k.is("k"):
		if a.drawer.Cursor == 0 && k.is("up") {
			a.mu.Lock()
			a.drawer.Open = false
			a.mu.Unlock()
			a.ping()
			return false, nil
		}
		a.drawer.Cursor = max(0, a.drawer.Cursor-1)
	case k.is("down") || k.is("j"):
		a.drawer.Cursor = clamp(a.drawer.Cursor+1, 0, max(0, a.drawerCount()-1))
	case k.is("ctrl-a"):
		a.drawer.ShowInactive = !a.drawer.ShowInactive
		a.drawer.Cursor = 0
	case k.is("x") && a.drawer.Tab == tabShells:
		ps := filterProcs(a.procs, a.drawer.ShowInactive)
		if a.drawer.Cursor >= 0 && a.drawer.Cursor < len(ps) && a.c != nil {
			if err := a.c.StopProcess(a.root, a.m.ID, ps[a.drawer.Cursor].ID); err != nil {
				a.noticeErr(err.Error())
			} else if updated, err := a.c.Processes(a.root, a.m.ID); err == nil {
				a.procs = updated
				running := 0
				for _, p := range updated {
					if p.Status == "running" {
						running++
					}
				}
				a.mu.Lock()
				a.m.RunningProcs = running
				a.mu.Unlock()
			}
		}
	case k.is("enter"):
		switch a.drawer.Tab {
		case tabSubagents:
			kids := filterSubagents(a.m.children, a.drawer.ShowInactive)
			if a.drawer.Cursor >= 0 && a.drawer.Cursor < len(kids) {
				target := kids[a.drawer.Cursor].ID
				a.drawer.Open = false
				if err := a.open(a.root, target); err != nil {
					a.noticeErr(err.Error())
				}
			}
		case tabShells:
			ps := filterProcs(a.procs, a.drawer.ShowInactive)
			if a.drawer.Cursor >= 0 && a.drawer.Cursor < len(ps) && a.c != nil {
				p := ps[a.drawer.Cursor]
				out, err := a.c.ProcessOutput(a.root, a.m.ID, p.ID)
				if err != nil {
					a.noticeErr(err.Error())
					break
				}
				a.drawer.Open = false
				a.mu.Lock()
				a.viewModal = &viewer{
					Title:    "Shell · " + p.ID,
					Subtitle: clip(p.Command, 60),
					Lines:    lines(out),
				}
				a.viewKind = "shell"
				a.mu.Unlock()
			}
		}
	}
	a.drawer.Cursor = clamp(a.drawer.Cursor, 0, max(0, a.drawerCount()-1))
	a.ping()
	return false, nil
}
