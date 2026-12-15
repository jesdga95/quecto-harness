package tui

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/signal"
	"strings"
	"sync"
	"syscall"
	"time"

	"golang.org/x/term"
)

// Options is where to reach the harness and which session to open. An empty
// Session opens the newest one, or starts the first when there is none.
type Options struct {
	Base      string
	Token     string
	Session   string
	Project   string
	ThemeFile string
}

// Run holds the terminal until the context ends or the person quits.
func Run(ctx context.Context, opt Options) error {
	if !term.IsTerminal(int(os.Stdin.Fd())) {
		return errors.New("This is not a terminal: run quecto-harness tui from a shell or a tmux pane")
	}
	width, height := termSize(80, 24)
	state, err := term.MakeRaw(int(os.Stdin.Fd()))
	if err != nil {
		return fmt.Errorf("Put the terminal in raw mode: %w", err)
	}
	a := &app{
		c:       NewClient(opt.Base, opt.Token),
		out:     os.Stdout,
		width:   width,
		height:  height,
		dirty:   make(chan struct{}, 1),
		keys:    make(chan key),
		project: "",
	}
	fmt.Fprint(a.out, "\x1b[?1049h\x1b[?25l\x1b[?2004h\x1b[?1000h\x1b[?1006h")
	defer func() {
		fmt.Fprint(a.out, "\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[?25h\x1b[?1049l")
		term.Restore(int(os.Stdin.Fd()), state)
	}()

	a.root = ctx
	a.project = opt.Project
	a.themePath = opt.ThemeFile
	a.theme = themes[0]
	if opt.ThemeFile != "" {
		if raw, err := os.ReadFile(opt.ThemeFile); err == nil {
			a.theme = themeByName(strings.TrimSpace(string(raw)))
		}
	}
	if err := a.start(ctx, opt.Session); err != nil {
		return err
	}
	go readKeys(os.Stdin, a.keys)

	resize := make(chan os.Signal, 1)
	signal.Notify(resize, syscall.SIGWINCH)
	defer signal.Stop(resize)
	anim := time.NewTicker(90 * time.Millisecond)
	defer anim.Stop()
	for {
		select {
		case <-ctx.Done():
			return nil
		case <-anim.C:
			a.mu.Lock()
			s := a.m.Status
			if animatable(s) {
				a.phase++
			}
			a.mu.Unlock()
			if animatable(s) {
				a.ping()
			}
		case <-resize:
			a.size()
			a.draw()
		case <-a.dirty:
			a.draw()
		case k, ok := <-a.keys:
			if !ok {
				return nil
			}
			if quit, err := a.handle(k); quit {
				return err
			}
		}
	}
}

// app is the whole running screen.
type app struct {
	c      *Client
	out    io.Writer
	width  int
	height int
	dirty  chan struct{}
	keys   chan key

	root      context.Context
	agentName string
	effort    string
	phase     int
	theme     Theme
	themePath string
	mu        sync.Mutex
	m         Model
	editing   bool
	input     string
	follow    bool
	anchor    int64
	anchorIdx int
	anchorOff int
	project   string
	sessions  []Session
	sessIdx   int
	stop      context.CancelFunc
	gen       int

	commands bool
	query    string
	cmdIdx   int
	pick     bool
	pickKind string
	pickIdx  int
}

func (a *app) start(ctx context.Context, wanted string) error {
	state, err := a.c.State(ctx)
	if err != nil {
		return err
	}
	if len(state.Projects) == 0 {
		return errors.New("No project: add a folder in the harness settings first")
	}
	project, err := pickProject(a.project, state.Projects)
	if err != nil {
		return err
	}
	a.project = project
	for _, ag := range state.Agents {
		if ag.ID == state.Config.Agent {
			a.agentName, a.effort = ag.Name, ag.Effort
			break
		}
	}
	if err := a.list(ctx); err != nil {
		return err
	}
	id := wanted
	if id == "" {
		if len(a.sessions) > 0 {
			id = a.sessions[0].ID
		} else {
			s, err := a.c.NewSession(ctx, a.project)
			if err != nil {
				return err
			}
			id = s.ID
			if err := a.list(ctx); err != nil {
				return err
			}
		}
	}
	if err := a.open(ctx, id); err != nil {
		return err
	}
	return nil
}

// list keeps the conversations that hold chat; an abandoned empty one is not
// a place to come back to.
// pickProject is the folder the session runs in: the asked one when it is on
// the list, else the first, which is the newest project added.
func pickProject(asked string, projects []string) (string, error) {
	if asked == "" {
		return projects[0], nil
	}
	for _, p := range projects {
		if p == asked {
			return p, nil
		}
	}
	return "", fmt.Errorf("The folder %s is not on the project list", asked)
}

func (a *app) list(ctx context.Context) error {
	s, err := a.c.Sessions(ctx, a.project)
	if err != nil {
		return err
	}
	kept := s[:0]
	for _, x := range s {
		if x.Messages > 0 {
			kept = append(kept, x)
		}
	}
	a.sessions = kept
	a.sessIdx = 0
	return nil
}

// open reads a snapshot and starts its stream. The previous stream ends.
func (a *app) open(ctx context.Context, id string) error {
	snap, err := a.c.Transcript(ctx, id)
	if err != nil {
		return err
	}
	a.mu.Lock()
	a.m.reset(snap)
	a.m.Agent = a.agentName
	if a.m.Effort == "" {
		a.m.Effort = a.effort
	}
	a.follow = true
	a.editing = true
	a.mu.Unlock()
	a.ping()
	a.stream(ctx, id)
	return nil
}

func (a *app) stream(ctx context.Context, id string) {
	if a.stop != nil {
		a.stop()
	}
	sctx, cancel := context.WithCancel(ctx)
	a.stop = cancel
	a.gen++
	gen := a.gen
	from := func() int64 {
		a.mu.Lock()
		defer a.mu.Unlock()
		return a.m.LastSeq
	}
	on := func(ev Event) bool {
		if a.gen != gen {
			return false
		}
		a.mu.Lock()
		a.m.apply(ev)
		a.mu.Unlock()
		a.ping()
		if ev.Type == "resync" {
			go a.rewind(ctx, gen)
			return false
		}
		return true
	}
	go func() {
		Stream(sctx, a.c, id, from, on)
		if a.gen == gen {
			a.mu.Lock()
			a.m.Connection = false
			a.mu.Unlock()
			a.ping()
		}
	}()
}

func (a *app) rewind(ctx context.Context, gen int) {
	a.mu.Lock()
	id := a.m.ID
	a.mu.Unlock()
	snap, err := a.c.Transcript(ctx, id)
	if err != nil {
		a.notice(err.Error())
		return
	}
	if a.gen != gen {
		return
	}
	a.mu.Lock()
	a.m.reset(snap)
	a.mu.Unlock()
	a.ping()
	a.stream(ctx, id)
}

func (a *app) notice(text string) {
	a.mu.Lock()
	a.m.Notice = text
	a.mu.Unlock()
	a.ping()
}

func (a *app) ping() {
	select {
	case a.dirty <- struct{}{}:
	default:
	}
}

func (a *app) size() {
	a.width, a.height = termSize(a.width, a.height)
}

// termSize reports the window, or the defaults when a pty cannot say.
func termSize(defW, defH int) (int, int) {
	w, h, err := term.GetSize(int(os.Stdout.Fd()))
	if err != nil || w <= 0 || h <= 0 {
		return defW, defH
	}
	return w, h
}

func (a *app) draw() {
	a.mu.Lock()
	m := a.m
	m.Follow = a.follow
	m.Anchor, m.AnchorIdx, m.AnchorOff = a.anchor, a.anchorIdx, a.anchorOff
	editing, input := a.editing, a.input
	var over *palette
	if a.commands {
		over = &palette{Query: a.query, Cursor: a.cmdIdx, Items: a.filtered()}
	}
	if a.pick {
		title := "Sessions"
		if a.pickKind == "theme" {
			title = "Theme"
		}
		over = &palette{Title: title, Cursor: a.pickIdx, Items: a.pickItems()}
	}
	a.mu.Unlock()
	if over != nil {
		over.Cursor = clamp(over.Cursor, 0, len(over.Items)-1)
	}
	start := draw(a.out, &m, a.width, a.height, editing, input, over, a.phase, a.theme)
	a.mu.Lock()
	a.m.Scroll = start
	a.m.BoxTop, a.m.BoxRows = m.BoxTop, m.BoxRows
	a.m.RowItem = m.RowItem
	a.m.Owner = m.Owner
	a.m.Anchor, a.m.AnchorOff = m.Anchor, m.AnchorOff
	a.mu.Unlock()
}

// handle is one key. It returns true to quit, with an error to print after the
// terminal is restored.
func (a *app) handle(k key) (bool, error) {
	if a.commands {
		return a.commandKey(k)
	}
	if a.pick {
		return a.pickKey(k)
	}
	if k.is("mouse") {
		a.mouse(k)
		return false, nil
	}
	if a.editing {
		return a.edit(k)
	}
	switch {
	case k.is("q"):
		return true, nil
	case k.is("ctrl-c"):
		a.mu.Lock()
		busy := a.m.Status != "" && a.m.Status != "idle"
		id := a.m.ID
		a.mu.Unlock()
		if !busy {
			return true, nil
		}
		a.do(func() error { return a.c.Stop(a.root, id) })
	case k.is("enter"):
		a.mu.Lock()
		a.editing = true
		a.mu.Unlock()
		a.ping()
	case k.is("esc"):
		a.mu.Lock()
		a.m.Notice = ""
		a.mu.Unlock()
		a.ping()
	case k.is("j") || k.is("down"):
		a.scroll(1)
	case k.is("k") || k.is("up"):
		a.scroll(-1)
	case k.is("pagedown"):
		a.scroll(10)
	case k.is("pageup"):
		a.scroll(-10)
	case k.is("g"):
		a.toTop()
	case k.is("G"):
		a.toEnd()
	case k.is("r"):
		a.mu.Lock()
		id := a.m.ID
		a.mu.Unlock()
		if err := a.open(a.root, id); err != nil {
			a.notice(err.Error())
		}
	case k.is("n"):
		a.newSession()
	case k.is("["):
		a.switchSession(-1)
	case k.is("]"):
		a.switchSession(1)
	case k.is("p"):
		a.togglePlan()
	case k.is("shift-tab"):
		a.togglePlan()
	case k.is("a"):
		a.mu.Lock()
		p := a.m.Perm
		a.mu.Unlock()
		if p != nil && (p.Tool == "bash" || strings.HasPrefix(p.Tool, "mcp__")) {
			a.do(func() error { return a.c.Decide(a.root, p.ID, "always", p.Prefix, "") })
		}
	case k.is("y"):
		a.mu.Lock()
		p := a.m.Perm
		a.mu.Unlock()
		if p != nil {
			a.do(func() error { return a.c.Decide(a.root, p.ID, "once", "", "") })
		}
	case k.is("d"):
		a.mu.Lock()
		p := a.m.Perm
		a.mu.Unlock()
		if p != nil {
			a.do(func() error { return a.c.Decide(a.root, p.ID, "deny", "", "") })
		}
	case k.Rune >= '1' && k.Rune <= '9':
		a.mu.Lock()
		q := a.m.Question
		a.mu.Unlock()
		if q != nil {
			a.do(func() error { return a.c.Answer(a.root, q.ID, []int{int(k.Rune - '1')}, "") })
		}
	case k.is("ctrl-o"):
		a.mu.Lock()
		id, ok := a.m.ID, a.m.AnswerNow
		a.mu.Unlock()
		if ok {
			a.do(func() error {
				_, err := a.c.AnswerNow(a.root, id)
				return err
			})
		}
	case k.is("ctrl-d"):
		a.compact()
	case k.is("ctrl-x"):
		a.openCommands()
	case k.is("ctrl-s") || k.is("ctrl-dot"):
		a.openSessions()
	}
	return false, nil
}

// edit is one key while the composer is open.
func (a *app) edit(k key) (bool, error) {
	switch {
	case k.is("esc"):
		a.mu.Lock()
		a.editing = false
		a.mu.Unlock()
		a.ping()
	case k.is("enter"):
		a.mu.Lock()
		card := a.m.Question != nil || a.m.Perm != nil
		typed := strings.TrimSpace(a.input) != ""
		a.mu.Unlock()
		if card && !typed {
			a.choose()
		} else {
			a.send()
		}
	case k.is("ctrl-c"):
		a.mu.Lock()
		typing := a.input != ""
		if !typing {
			a.editing = false
		}
		a.input = ""
		a.mu.Unlock()
		if !typing {
			return true, nil
		}
		a.ping()
	case k.is("ctrl-n"):
		a.newSession()
	case k.is("shift-tab"):
		a.togglePlan()
	case k.is("ctrl-x"):
		a.openCommands()
	case k.is("ctrl-s") || k.is("ctrl-dot"):
		a.openSessions()
	case k.is("pageup"):
		a.scroll(-10)
	case k.is("pagedown"):
		a.scroll(10)
	case k.is("up"):
		if !a.moveSel(-1) {
			a.scroll(-1)
		}
	case k.is("down"):
		if !a.moveSel(1) {
			a.scroll(1)
		}
	case k.is("backspace"):
		a.mu.Lock()
		if r := []rune(a.input); len(r) > 0 {
			a.input = string(r[:len(r)-1])
		}
		a.mu.Unlock()
		a.ping()
	case k.is("ctrl-u"):
		a.mu.Lock()
		a.input = ""
		a.mu.Unlock()
		a.ping()
	case k.Paste != "":
		a.mu.Lock()
		a.input += strings.ReplaceAll(k.Paste, "\r\n", "\n")
		a.mu.Unlock()
		a.ping()
	case k.Rune != 0:
		a.mu.Lock()
		a.input += string(k.Rune)
		a.mu.Unlock()
		a.ping()
	}
	return false, nil
}

func (a *app) send() {
	a.mu.Lock()
	id, text := a.m.ID, strings.TrimSpace(a.input)
	q := a.m.Question
	a.mu.Unlock()
	if text == "" && q == nil {
		a.mu.Lock()
		a.editing = false
		a.mu.Unlock()
		a.ping()
		return
	}
	if q != nil {
		a.do(func() error { return a.c.Answer(a.root, q.ID, nil, text) })
	} else {
		a.do(func() error { return a.c.Send(a.root, id, text) })
	}
	a.mu.Lock()
	if q == nil {
		a.m.Items = append(a.m.Items, Item{Kind: itemUser, Text: text})
	}
	a.input = ""
	a.editing = true
	a.follow = true
	a.anchor, a.anchorIdx, a.anchorOff = 0, -1, 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) do(f func() error) {
	if err := f(); err != nil {
		a.notice(err.Error())
	}
}

func (a *app) scroll(n int) {
	a.mu.Lock()
	a.follow = false
	a.m.Scroll += n
	if a.m.Scroll >= len(a.m.Owner) {
		a.m.Scroll = len(a.m.Owner) - 1
	}
	if a.m.Scroll < 0 {
		a.m.Scroll = 0
	}
	a.anchor, a.anchorIdx, a.anchorOff = anchorAt(a.m.Owner, a.m.Items, a.m.Scroll)
	a.mu.Unlock()
	a.ping()
}

// anchorAt ties a scroll position to an item and an offset from its first row,
// so streamed output above does not shift what is on screen.
func anchorAt(rowItem []int, items []Item, at int) (int64, int, int) {
	if at >= len(rowItem) {
		at = len(rowItem) - 1
	}
	for i := max(0, at); i < len(rowItem); i++ {
		if id := rowItem[i]; id >= 0 && id < len(items) {
			return items[id].Seq, id, at - i
		}
	}
	for i := at - 1; i >= 0; i-- {
		if id := rowItem[i]; id >= 0 && id < len(items) {
			return items[id].Seq, id, at - i
		}
	}
	return 0, -1, 0
}

func (a *app) toTop() {
	a.mu.Lock()
	a.m.Scroll = 0
	a.follow = false
	a.anchor, a.anchorIdx, a.anchorOff = 0, -1, 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) toEnd() {
	a.mu.Lock()
	a.follow = true
	a.anchor, a.anchorIdx, a.anchorOff = 0, -1, 0
	a.mu.Unlock()
	a.ping()
}

func min(a, b int) int {
	if a < b {
		return a
	}
	return b
}

// moveSel walks a waiting card's choices and reports whether it did.
func (a *app) moveSel(d int) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	switch {
	case a.m.Question != nil && len(a.m.Question.Option) > 0:
		a.m.QIdx = clamp(a.m.QIdx+d, 0, len(a.m.Question.Option)-1)
	case a.m.Perm != nil:
		hi := 2
		if a.m.Perm.Tool != "bash" && !strings.HasPrefix(a.m.Perm.Tool, "mcp__") {
			hi = 1
		}
		a.m.PermIdx = clamp(a.m.PermIdx+d, 0, hi)
	default:
		return false
	}
	a.ping()
	return true
}

// choose answers the selected choice of the waiting card.
func (a *app) choose() {
	a.mu.Lock()
	q, p := a.m.Question, a.m.Perm
	qIdx, pIdx := a.m.QIdx, a.m.PermIdx
	a.mu.Unlock()
	switch {
	case q != nil && len(q.Option) > 0:
		idx := clamp(qIdx, 0, len(q.Option)-1)
		a.do(func() error { return a.c.Answer(a.root, q.ID, []int{idx}, "") })
	case p != nil:
		acts := []string{"once"}
		if p.Tool == "bash" || strings.HasPrefix(p.Tool, "mcp__") {
			acts = append(acts, "always")
		}
		acts = append(acts, "deny")
		dec := acts[clamp(pIdx, 0, len(acts)-1)]
		prefix := ""
		if dec == "always" {
			prefix = p.Prefix
		}
		a.do(func() error { return a.c.Decide(a.root, p.ID, dec, prefix, "") })
	}
}

func animatable(s string) bool {
	switch s {
	case "thinking", "streaming", "running", "waiting", "loading", "compacting":
		return true
	}
	return false
}

func clamp(n, lo, hi int) int {
	if n < lo {
		return lo
	}
	if n > hi {
		return hi
	}
	return n
}

func (a *app) openCommands() {
	a.mu.Lock()
	a.commands = true
	a.query = ""
	a.cmdIdx = 0
	a.mu.Unlock()
	a.ping()
}

// commandItems is what the palette offers. run reports whether to quit.
func (a *app) commandItems() []command {
	closeIt := func(f func()) func() bool {
		return func() bool {
			a.commands = false
			f()
			a.ping()
			return false
		}
	}
	return []command{
		{"Suggested", "New session", closeIt(a.newSession)},
		{"Suggested", "Switch session", func() bool {
			a.commands = false
			a.openSessions()
			return false
		}},
		{"Suggested", "Toggle plan", closeIt(a.togglePlan)},
		{"VCS", "Diff of this session", closeIt(func() { a.notice("The diff panel is the next piece") })},
		{"System", "Compact conversation", closeIt(a.compact)},
		{"System", "Answer now", closeIt(a.answerNow)},
		{"System", "Theme · " + a.theme.Name, func() bool {
			a.commands = false
			a.openThemes()
			return false
		}},
		{"System", "View status", closeIt(a.status)},
		{"System", "Quit", func() bool { return true }},
	}
}

func (a *app) filtered() []command {
	q := strings.ToLower(a.query)
	items := a.commandItems()
	if q == "" {
		return items
	}
	out := make([]command, 0, len(items))
	for _, c := range items {
		if strings.Contains(strings.ToLower(c.Name), q) {
			out = append(out, c)
		}
	}
	return out
}

// sessionItems lists the switcher: a new session first, then this project's.
func (a *app) sessionItems() []command {
	out := make([]command, 0, len(a.sessions)+1)
	out = append(out, command{Name: "New session"})
	for i, s := range a.sessions {
		title := clip(s.Title, 50)
		if title == "" {
			title = "(untitled)"
		}
		if i == a.sessIdx {
			title = "● " + title
		}
		out = append(out, command{Name: title})
	}
	return out
}

// themeItems lists the themes, marking the one in use.
func (a *app) themeItems() []command {
	out := make([]command, 0, len(themes))
	for _, t := range themes {
		name := t.Name
		if t.Name == a.theme.Name {
			name = "● " + name
		}
		out = append(out, command{Name: name})
	}
	return out
}

func (a *app) pickItems() []command {
	if a.pickKind == "theme" {
		return a.themeItems()
	}
	return a.sessionItems()
}

// openSessions opens the switcher on the new-session row.
func (a *app) openSessions() {
	a.mu.Lock()
	a.pick = true
	a.pickKind = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

// openThemes opens the theme window on the theme in use.
func (a *app) openThemes() {
	a.mu.Lock()
	a.pick = true
	a.pickKind = "theme"
	a.pickIdx = 0
	for i, t := range themes {
		if t.Name == a.theme.Name {
			a.pickIdx = i
		}
	}
	a.mu.Unlock()
	a.ping()
}

// applyTheme takes the theme at i and keeps it on disk. It leaves the chat
// alone, so the choice does not add a transcript row.
func (a *app) applyTheme(i int) {
	if i < 0 || i >= len(themes) {
		return
	}
	a.theme = themes[i]
	if a.themePath != "" {
		_ = os.WriteFile(a.themePath, []byte(a.theme.Name+"\n"), 0o600)
	}
}

func (a *app) commandKey(k key) (bool, error) {
	switch {
	case k.is("esc") || k.is("ctrl-x"):
		a.mu.Lock()
		a.commands = false
		a.query = ""
		a.mu.Unlock()
	case k.is("ctrl-c"):
		return true, nil
	case k.is("up"):
		a.cmdIdx = max(0, a.cmdIdx-1)
	case k.is("down"):
		a.cmdIdx++
	case k.is("backspace"):
		if r := []rune(a.query); len(r) > 0 {
			a.query = string(r[:len(r)-1])
		}
		a.cmdIdx = 0
	case k.is("ctrl-u"):
		a.query = ""
		a.cmdIdx = 0
	case k.is("enter"):
		items := a.filtered()
		if len(items) == 0 {
			break
		}
		if items[clamp(a.cmdIdx, 0, len(items)-1)].run() {
			return true, nil
		}
	case k.Rune != 0:
		a.query += string(k.Rune)
		a.cmdIdx = 0
	}
	a.cmdIdx = clamp(a.cmdIdx, 0, max(0, len(a.filtered())-1))
	a.ping()
	return false, nil
}

func (a *app) pickKey(k key) (bool, error) {
	last := len(a.pickItems()) - 1
	switch {
	case k.is("esc") || k.is("ctrl-x") || k.is("ctrl-s") || k.is("ctrl-dot"):
		a.mu.Lock()
		a.pick = false
		a.mu.Unlock()
	case k.is("up"):
		a.pickIdx = max(0, a.pickIdx-1)
	case k.is("down"):
		a.pickIdx = min(a.pickIdx+1, last)
	case k.is("enter"):
		idx := a.pickIdx
		kind := a.pickKind
		a.pick = false
		if kind == "theme" {
			a.applyTheme(idx)
			break
		}
		if idx == 0 {
			a.newSession()
			break
		}
		a.mu.Lock()
		a.input = ""
		a.mu.Unlock()
		if idx-1 < len(a.sessions) {
			if err := a.open(a.root, a.sessions[idx-1].ID); err != nil {
				a.notice(err.Error())
			} else {
				a.sessIdx = idx - 1
			}
		}
	}
	a.pickIdx = clamp(a.pickIdx, 0, max(0, last))
	a.ping()
	return false, nil
}

func (a *app) compact() {
	a.mu.Lock()
	id := a.m.ID
	a.mu.Unlock()
	a.do(func() error { return a.c.Compact(a.root, id) })
}

func (a *app) answerNow() {
	a.mu.Lock()
	id, ok := a.m.ID, a.m.AnswerNow
	a.mu.Unlock()
	if !ok {
		return
	}
	a.do(func() error {
		_, err := a.c.AnswerNow(a.root, id)
		return err
	})
}

func (a *app) status() {
	a.mu.Lock()
	m := a.m
	a.mu.Unlock()
	a.notice(fmt.Sprintf("%s · %s · %s · fill %d/%d", m.Mode, m.Agent, m.Model, m.Fill, m.NCtx))
}

// mouse scrolls on the wheel and puts the caret on the input when its box is
// clicked.
func (a *app) mouse(k key) {
	if !k.Down {
		return
	}
	switch k.Btn {
	case 64:
		a.scroll(-3)
		return
	case 65:
		a.scroll(3)
		return
	}
	if k.Y >= a.m.BoxTop && k.Y < a.m.BoxTop+a.m.BoxRows {
		a.mu.Lock()
		a.editing = true
		a.mu.Unlock()
		a.ping()
		return
	}
	if a.expand(k.Y) != "" {
		a.ping()
	}
}

// expand folds or unfolds the card drawn on row y. It reports the item row it
// touched, or "" when the row is not part of an expandable card.
func (a *app) expand(y int) string {
	a.mu.Lock()
	defer a.mu.Unlock()
	if y < 1 || y > len(a.m.RowItem) {
		return ""
	}
	i := a.m.RowItem[y-1]
	if i < 0 || i >= len(a.m.Items) {
		return ""
	}
	it := &a.m.Items[i]
	switch it.Kind {
	case itemTool, itemProc:
		if len(lines(it.Output)) <= 8 {
			return ""
		}
	case itemReasoning:
		if len(wrap(it.Text, 60)) <= 1 {
			return ""
		}
	default:
		return ""
	}
	it.Expanded = !it.Expanded
	return fmt.Sprint(i)
}

func (a *app) togglePlan() {
	a.mu.Lock()
	id, mode := a.m.ID, a.m.Mode
	a.mu.Unlock()
	next := "plan"
	if mode == "plan" {
		next = "execute"
	}
	a.do(func() error { return a.c.SetMode(a.root, id, next) })
	if err := a.open(a.root, id); err != nil {
		a.notice(err.Error())
	}
}

func (a *app) newSession() {
	a.mu.Lock()
	a.input = ""
	a.mu.Unlock()
	s, err := a.c.NewSession(a.root, a.project)
	if err != nil {
		a.notice(err.Error())
		return
	}
	if err := a.list(a.root); err != nil {
		a.notice(err.Error())
		return
	}
	for i := range a.sessions {
		if a.sessions[i].ID == s.ID {
			a.sessIdx = i
		}
	}
	if err := a.open(a.root, s.ID); err != nil {
		a.notice(err.Error())
	}
}

func (a *app) switchSession(d int) {
	a.mu.Lock()
	i := a.sessIdx + d
	if i < 0 || i >= len(a.sessions) {
		a.mu.Unlock()
		return
	}
	a.sessIdx = i
	id := a.sessions[i].ID
	a.mu.Unlock()
	if err := a.open(a.root, id); err != nil {
		a.notice(err.Error())
	}
}

// bufio is used for the terminal reader so one paste is read whole.
