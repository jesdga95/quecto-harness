package tui

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"
	"unicode/utf8"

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
	homeDir := ""
	if opt.ThemeFile != "" {
		homeDir = filepath.Dir(opt.ThemeFile)
		themes = loadUserThemes(filepath.Join(homeDir, "themes"))
	}
	draftsPath := ""
	verbPath := ""
	if homeDir != "" {
		draftsPath = filepath.Join(homeDir, "tui-drafts.json")
		verbPath = filepath.Join(homeDir, "tui-verbosity")
	}
	a := &app{
		c:                NewClient(opt.Base, opt.Token),
		out:              os.Stdout,
		width:            width,
		height:           height,
		dirty:            make(chan struct{}, 1),
		keys:             make(chan key, 512),
		root:             ctx,
		project:          opt.Project,
		homeDir:          homeDir,
		themePath:        opt.ThemeFile,
		verbosityPath:    verbPath,
		verbosity:        "medium",
		draftsPath:       draftsPath,
		drafts:           loadDrafts(draftsPath),
		theme:            themes[0],
		anchorIdx:        -1,
		histIdx:          -1,
		selAnchor:        -1,
		chatSelAnchorRow: -1,
		inputFollow:      true,
	}
	if verbPath != "" {
		if raw, err := os.ReadFile(verbPath); err == nil {
			if v := strings.TrimSpace(string(raw)); v == "low" || v == "medium" || v == "high" {
				a.verbosity = v
			}
		}
	}
	a.m.Verbosity = a.verbosity
	a.m.Banner = loadBanner(homeDir)
	fmt.Fprint(a.out, "\x1b[?1049h\x1b[?25l\x1b[?2004h\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[>4;2m\x1b[>1u")
	defer func() {
		a.saveCurrentDraft()
		fmt.Fprint(a.out, "\x1b[<u\x1b[>4;0m\x1b[?1006l\x1b[?1002l\x1b[?1000l\x1b[?2004l\x1b[?25h\x1b[?1049l")
		term.Restore(int(os.Stdin.Fd()), state)
	}()

	if opt.ThemeFile != "" {
		if raw, err := os.ReadFile(opt.ThemeFile); err == nil {
			a.theme = themeByName(strings.TrimSpace(string(raw)))
		}
	}
	if err := a.start(ctx, opt.Session); err != nil {
		return err
	}
	go readKeys(os.Stdin, a.keys)

	resize, stopResize := watchResize()
	defer stopResize()
	anim := time.NewTicker(90 * time.Millisecond)
	defer anim.Stop()
	ageTick := time.NewTicker(30 * time.Second)
	defer ageTick.Stop()
	for {
		select {
		case <-ctx.Done():
			return nil
		case <-ageTick.C:
			if a.hasRecentFooter() {
				a.ping()
			}
		case <-anim.C:
			a.mu.Lock()
			s := a.m.Status
			spin := animatable(s) || a.hasRunningTool() || a.m.RunningProcs > 0
			if spin {
				a.phase++
			}
			a.mu.Unlock()
			if spin {
				a.ping()
			}
		case <-resize:
			a.size()
			a.draw()
		case <-a.dirty:
			// Prioritise any queued input before redrawing so trackpad scroll
			// bursts never build a backlog of stale frames.
			select {
			case k, ok := <-a.keys:
				if !ok {
					return nil
				}
				if quit, err := a.drainKeys(k); quit {
					return err
				}
			default:
			}
			a.draw()
		case k, ok := <-a.keys:
			if !ok {
				return nil
			}
			if quit, err := a.drainKeys(k); quit {
				return err
			}
			// Drain dirty signal and paint exactly once for the whole batch.
			select {
			case <-a.dirty:
			default:
			}
			a.draw()
		}
	}
}

// drainKeys handles the first key plus every already-queued key in a.keys,
// coalescing rapid mouse-wheel bursts so scrolling tracks the finger 1:1 with
// zero trailing momentum backlog.
func (a *app) drainKeys(first key) (bool, error) {
	batch := []key{first}
	for len(batch) < 256 {
		select {
		case next, ok := <-a.keys:
			if !ok {
				return true, nil
			}
			batch = append(batch, next)
		default:
			goto run
		}
	}
run:
	for i := 0; i < len(batch); i++ {
		k := batch[i]
		// Coalesce consecutive wheel events targeting the same pane/direction.
		if isWheelKey(k) {
			inBox := a.m.BoxRows > 0 && k.Y >= a.m.BoxTop && k.Y < a.m.BoxTop+a.m.BoxRows
			delta := wheelDir(k)
			ticks := 1
			for i+1 < len(batch) && isWheelKey(batch[i+1]) {
				nextInBox := a.m.BoxRows > 0 && batch[i+1].Y >= a.m.BoxTop && batch[i+1].Y < a.m.BoxTop+a.m.BoxRows
				if nextInBox != inBox {
					break
				}
				delta += wheelDir(batch[i+1])
				ticks++
				i++
			}
			if delta == 0 {
				continue
			}
			step := delta
			if ticks == 1 {
				// Single wheel notch moves 2 rows; multi-tick trackpad bursts
				// move 1 row per tick (capped per frame) for crisp 1:1 control.
				step = delta * 2
			}
			step = clamp(step, -10, 10)
			a.applyWheel(inBox, step)
			continue
		}
		if quit, err := a.handle(k); quit {
			return true, err
		}
	}
	return false, nil
}

func isWheelKey(k key) bool {
	if !k.is("mouse") || !k.Down {
		return false
	}
	btn := k.Btn &^ (4 | 8 | 16)
	return btn == 64 || btn == 65
}

func wheelDir(k key) int {
	if (k.Btn &^ (4 | 8 | 16)) == 64 {
		return -1
	}
	return 1
}

func (a *app) applyWheel(inBox bool, delta int) {
	if a.viewModal != nil {
		v := a.viewModal
		vis := clamp(a.height-10, 4, 34)
		v.Scroll = clamp(v.Scroll+delta, 0, max(0, len(v.Lines)-vis))
		return
	}
	if a.commands || a.pick || a.promptDlg != nil {
		return
	}
	if inBox && !a.drawer.Open && a.m.InputTotal > a.m.InputVis {
		a.scrollInput(delta)
		return
	}
	a.scroll(delta)
}

// app is the whole running screen.
type app struct {
	c       *Client
	out     io.Writer
	width   int
	height  int
	dirty   chan struct{}
	keys    chan key
	root    context.Context
	homeDir string

	agentID     string
	agentName   string
	effort      string
	projects    []string
	agents      []Agent
	models      []ModelInfo
	protocols   []ProtocolInfo
	cfg         Config
	allowlist   []string
	mcpList     []MCPServer
	procs       []BackgroundProc
	toolsDbg    *ToolsDebug
	editAgentID string
	editMCPIdx  int
	editSteerID string
	mcpKVKind   string

	phase            int
	theme            Theme
	prevTheme        Theme
	themePath        string
	verbosity        string
	verbosityPath    string
	draftsPath       string
	drafts           map[string]sessionDraft
	mu               sync.Mutex
	m                Model
	editing          bool
	input            string
	cursor           int
	selAnchor        int
	selecting        bool
	lastClickAt      time.Time
	lastClickPos     int
	clickCount       int
	chatSelecting    bool
	chatSelAnchorRow int
	chatSelAnchorCol int
	chatSelHeadRow   int
	chatSelHeadCol   int
	chatLastClickAt  time.Time
	chatLastClickRow int
	chatLastClickCol int
	chatClickCount   int
	inputScroll      int
	inputFollow      bool
	attachments      []pendingAttach
	attachSeq        int
	history          []string
	histIdx          int
	follow           bool
	anchorIdx        int
	anchorOff        int
	project          string
	sessions         []Session
	sessIdx          int
	stop             context.CancelFunc
	gen              int
	noticeGen        int
	quitArm          bool
	quitGen          int
	stopArm          bool
	stopGen          int

	commands       bool
	query          string
	cmdIdx         int
	pick           bool
	pickKind       string
	pickIdx        int
	pickQuery      string
	slashIdx       int
	slashDismissed bool
	drawer         drawerState
	viewModal      *viewer
	viewKind       string
	promptDlg      *promptBox
	promptDone     func(val string)
}

func (a *app) hasRunningTool() bool {
	for _, it := range a.m.Items {
		if (it.Kind == itemTool || it.Kind == itemProc) && it.Running {
			return true
		}
	}
	return false
}

func (a *app) hasRecentFooter() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	now := time.Now()
	for i := len(a.m.Items) - 1; i >= 0; i-- {
		if f := a.m.Items[i].Footer; f != nil && !f.At.IsZero() && now.Sub(f.At) < 24*time.Hour {
			return true
		}
	}
	return false
}

func (a *app) start(ctx context.Context, wanted string) error {
	state, err := a.c.State(ctx)
	if err != nil {
		return err
	}
	a.applyState(state)
	if len(state.Projects) == 0 {
		// Clean install with no project yet: open cleanly so the user can
		// add a folder via /project and configure an agent via /agent.
		a.mu.Lock()
		a.m.Connection = true
		a.editing = true
		a.follow = true
		a.mu.Unlock()
		a.notice("No project yet: run /project to add a folder, and /agent to add a model server")
		go a.refreshTelemetry()
		return nil
	}
	project, err := pickProject(a.project, state.Projects)
	if err != nil {
		return err
	}
	a.project = project
	a.mu.Lock()
	a.m.Project = project
	a.mu.Unlock()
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
				// Clean install with no agent configured yet: stay open on the
				// empty hero screen so the user can set up an agent via /agent.
				a.mu.Lock()
				a.m.Connection = true
				a.editing = true
				a.follow = true
				a.mu.Unlock()
				a.notice("No agent configured: run /agent to add a model server")
				go a.refreshTelemetry()
				return nil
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
	go a.refreshTelemetry()
	return nil
}

// ensureSession opens or creates a session once a project and agent exist.
func (a *app) ensureSession() bool {
	if a.m.ID != "" {
		return true
	}
	if a.project == "" {
		a.noticeErr("No project selected: run /project to add a folder")
		return false
	}
	s, err := a.c.NewSession(a.root, a.project)
	if err != nil {
		a.noticeErr(err.Error())
		return false
	}
	_ = a.list(a.root)
	if err := a.open(a.root, s.ID); err != nil {
		a.noticeErr(err.Error())
		return false
	}
	return true
}

func (a *app) applyState(state State) {
	a.projects = state.Projects
	a.agents = state.Agents
	a.models = state.Models
	if len(state.Protocols) > 0 {
		a.protocols = state.Protocols
	}
	a.cfg = state.Config
	a.agentID = state.Config.Agent
	a.agentName, a.effort = "", ""
	for _, ag := range state.Agents {
		if ag.ID == state.Config.Agent {
			a.agentName, a.effort = ag.Name, ag.Effort
			if a.m.Model == "" {
				a.m.Model = ag.Model
			}
			break
		}
	}
	a.mu.Lock()
	a.m.Agent = a.agentName
	a.m.Permissions = state.Config.Permissions
	a.m.Toolset = state.Config.Toolset
	a.m.CompactAt = state.Config.CompactAt
	if state.Version != "" {
		a.m.Version = state.Version
	}
	a.mu.Unlock()
}

func (a *app) refreshState() {
	if a.c == nil || a.root == nil {
		return
	}
	ctx, cancel := context.WithTimeout(a.root, 5*time.Second)
	defer cancel()
	if st, err := a.c.State(ctx); err == nil {
		a.applyState(st)
		a.ping()
	}
}

func (a *app) refreshTelemetry() {
	if a.c == nil || a.root == nil {
		return
	}
	ctx, cancel := context.WithTimeout(a.root, 5*time.Second)
	defer cancel()
	var branch string
	var dirty bool
	if gi, err := a.c.GitStatus(ctx, a.project); err == nil && gi.Repo && gi.Status != nil {
		branch = gi.Status.Branch
		if branch == "" && gi.Status.Detached {
			branch = gi.Status.Head
		}
		dirty = len(gi.Status.Staged) > 0 || len(gi.Status.Unstaged) > 0
	}
	var mcpCount, mcpRunning int
	if srvs, err := a.c.MCP(ctx); err == nil {
		a.mcpList = srvs
		for _, s := range srvs {
			if s.Enabled {
				mcpCount++
				if s.State == "running" {
					mcpRunning++
				}
			}
		}
	}
	var runningProcs int
	a.mu.Lock()
	sessID := a.m.ID
	a.mu.Unlock()
	if sessID != "" {
		if ps, err := a.c.Processes(ctx, sessID); err == nil {
			a.procs = ps
			for _, p := range ps {
				if p.Status == "running" {
					runningProcs++
				}
			}
		}
	}
	a.mu.Lock()
	a.m.Branch = branch
	a.m.Dirty = dirty
	a.m.MCPCount = mcpCount
	a.m.MCPRunning = mcpRunning
	if a.m.ID == sessID {
		a.m.RunningProcs = runningProcs
	}
	a.mu.Unlock()
	a.ping()
}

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
		if x.Messages > 0 || a.hasDraft(x.ID) {
			kept = append(kept, x)
		}
	}
	a.sessions = kept
	a.sessIdx = 0
	a.mu.Lock()
	a.m.SessionCount = len(kept)
	a.mu.Unlock()
	return nil
}

// open reads a snapshot and starts its stream. The previous stream ends, and
// unsent composer text is preserved per session ID.
func (a *app) open(ctx context.Context, id string) error {
	a.mu.Lock()
	prevID := a.m.ID
	a.mu.Unlock()
	if prevID != "" && prevID != id {
		a.saveCurrentDraft()
	}
	snap, err := a.c.Transcript(ctx, id)
	if err != nil {
		return err
	}
	a.mu.Lock()
	a.m.reset(snap)
	if a.m.Title == "" {
		for _, s := range a.sessions {
			if s.ID == id && s.Title != "" {
				a.m.Title = s.Title
				break
			}
		}
	}
	if a.m.Title == "" {
		for _, it := range a.m.Items {
			if it.Kind == itemUser && strings.TrimSpace(it.Text) != "" {
				a.m.Title = clip(oneLine(it.Text), 60)
				break
			}
		}
	}
	a.m.Agent = a.agentName
	if a.m.Effort == "" {
		a.m.Effort = a.effort
	}
	if a.m.Permissions == "" {
		a.m.Permissions = a.cfg.Permissions
	}
	a.follow = true
	a.anchorIdx, a.anchorOff = -1, 0
	a.clearChatSelLocked()
	a.editing = true
	a.m.Notice = ""
	a.m.NoticeErr = false
	a.noticeGen++
	if prevID != id {
		a.restoreDraftLocked(id)
	}
	a.mu.Unlock()
	a.ping()
	a.stream(ctx, id)
	go a.refreshTelemetry()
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
		if ev.Type == "title" && a.m.Title != "" {
			for i := range a.sessions {
				if a.sessions[i].ID == a.m.ID {
					a.sessions[i].Title = a.m.Title
					break
				}
			}
		}
		errStream := ev.Type == "error" && a.m.Notice != ""
		var ngen int
		if errStream {
			a.noticeGen++
			ngen = a.noticeGen
		}
		a.mu.Unlock()
		if errStream {
			a.scheduleNoticeClear(ngen, 6*time.Second)
		}
		a.ping()
		if ev.Type == "done" {
			go a.refreshTelemetry()
		}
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
		a.noticeErr(err.Error())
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

func (a *app) setNotice(text string, isErr bool) {
	a.mu.Lock()
	a.m.Notice = text
	a.m.NoticeErr = isErr
	a.noticeGen++
	gen := a.noticeGen
	a.mu.Unlock()
	a.ping()
	if text == "" || a.dirty == nil {
		return
	}
	ttl := 3500 * time.Millisecond
	if isErr {
		ttl = 6 * time.Second
	}
	a.scheduleNoticeClear(gen, ttl)
}

func (a *app) scheduleNoticeClear(gen int, ttl time.Duration) {
	if a.dirty == nil {
		return
	}
	time.AfterFunc(ttl, func() {
		a.mu.Lock()
		if a.noticeGen == gen {
			a.m.Notice = ""
			a.m.NoticeErr = false
			a.mu.Unlock()
			a.ping()
			return
		}
		a.mu.Unlock()
	})
}

func (a *app) notice(text string) {
	a.setNotice(text, false)
}

func (a *app) noticeErr(text string) {
	a.setNotice(text, true)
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

func (a *app) slashMenu() *slashMenuState {
	if !a.editing || a.slashDismissed || a.m.Question != nil {
		return nil
	}
	if !strings.HasPrefix(a.input, "/") || strings.ContainsAny(a.input, " \n") {
		return nil
	}
	items := filterSlash(a.input)
	if len(items) == 0 {
		return nil
	}
	return &slashMenuState{
		Items:  items,
		Cursor: clamp(a.slashIdx, 0, len(items)-1),
	}
}

func (a *app) draw() {
	a.mu.Lock()
	m := a.m
	m.Verbosity = nonEmpty(a.verbosity, "medium")
	m.Follow = a.follow
	m.AnchorIdx, m.AnchorOff = a.anchorIdx, a.anchorOff
	m.InputScroll = a.inputScroll
	m.InputFollow = a.inputFollow
	if lo, hi, ok := a.selRangeLocked(); ok {
		m.InputSelStart, m.InputSelEnd = lo, hi
	} else {
		m.InputSelStart, m.InputSelEnd = -1, -1
	}
	m.ChatSel = a.chatSelLocked()
	m.PendingAttach = append([]pendingAttach(nil), a.attachments...)
	editing, input, cursor := a.editing, a.input, a.cursor
	var over *overlay
	var slash *slashMenuState
	var drawerRows []string
	switch {
	case a.promptDlg != nil:
		cp := *a.promptDlg
		over = &overlay{Prompt: &cp}
	case a.viewModal != nil:
		cv := *a.viewModal
		over = &overlay{Viewer: &cv}
	case a.commands:
		items := a.filteredCommands()
		idx := clamp(a.cmdIdx, 0, max(0, len(items)-1))
		over = &overlay{Palette: &palette{
			Title:      "Commands",
			Query:      a.query,
			Searchable: true,
			Cursor:     idx,
			Items:      items,
			Footer:     "Type to filter · ↑↓ move · Enter run · Esc close",
		}}
	case a.pick:
		p := a.buildPickPalette()
		p.Cursor = clamp(a.pickIdx, 0, max(0, len(p.Items)-1))
		over = &overlay{Palette: &p, LivePreview: a.pickKind == "theme"}
	default:
		if a.drawer.Open {
			left := boxLeft
			if empty(m) {
				bw := min(a.width-4, 84)
				left = max(1, (a.width-bw)/2)
			}
			drawerRows = renderDrawer(m, a.procs, a.drawer, a.width, left, a.theme)
		} else {
			slash = a.slashMenu()
		}
	}
	a.mu.Unlock()

	start := draw(a.out, &m, a.width, a.height, editing, input, cursor, over, slash, drawerRows, a.phase, a.theme)
	a.mu.Lock()
	a.m.Scroll = start
	a.m.HeaderRows = m.HeaderRows
	a.m.TotalRows = m.TotalRows
	a.m.ViewRows = m.ViewRows
	a.m.TransPlain = m.TransPlain
	a.m.BoxTop, a.m.BoxRows = m.BoxTop, m.BoxRows
	a.m.DockTop, a.m.DockRows = m.DockTop, m.DockRows
	a.m.StripRow = m.StripRow
	a.m.QueueHits = m.QueueHits
	a.m.InputScroll = m.InputScroll
	a.m.InputTotal = m.InputTotal
	a.m.InputVis = m.InputVis
	a.inputScroll = m.InputScroll
	a.m.RowItem = m.RowItem
	a.m.Owner = m.Owner
	if a.m.ID == m.ID && len(m.itemCache) <= len(a.m.Items) {
		a.m.itemCache = m.itemCache
	}
	a.mu.Unlock()
}

// handle is one key. It returns true to quit, with an error to print after the
// terminal is restored.
func (a *app) handle(k key) (bool, error) {
	// Global double-tap Ctrl+C quit confirmation: never clears input or closes
	// open cards/modals on the first press.
	if k.is("ctrl-c") {
		return a.handleQuitKey(), nil
	}
	// Ctrl+Shift+C (Linux/Windows) or Cmd+C (macOS CSI-u) copies active selection.
	if k.is("copy-sel") {
		if a.chatSelLocked() != nil {
			a.copyChatSelection()
		} else {
			a.copySelectionToClipboard()
		}
		return false, nil
	}
	if !k.is("mouse") {
		a.disarmQuit()
	}
	// Any key other than Esc disarms a pending double-Esc turn stop.
	if !k.is("esc") && !k.is("mouse") {
		a.disarmStop()
	}
	if a.promptDlg != nil {
		return a.promptKey(k)
	}
	if a.viewModal != nil {
		return a.viewerKey(k)
	}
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
	if a.drawer.Open {
		return a.drawerKey(k)
	}
	if a.editing {
		return a.edit(k)
	}
	switch {
	case k.is("q"):
		return true, nil
	case k.is("enter") || k.is("i"):
		a.mu.Lock()
		a.editing = true
		a.mu.Unlock()
		a.ping()
	case k.is("esc"):
		if a.handleStopEsc() {
			return false, nil
		}
		a.mu.Lock()
		a.m.Notice = ""
		a.mu.Unlock()
		a.ping()
	case k.is("j") || k.is("down"):
		if !a.moveSelVertical(1) {
			a.scroll(1)
		}
	case k.is("k") || k.is("up"):
		if !a.moveSelVertical(-1) {
			a.scroll(-1)
		}
	case k.is("left"):
		a.moveSel(-1)
	case k.is("right"):
		a.moveSel(1)
	case k.is("pagedown") || k.is("ctrl-d"):
		a.scroll(max(5, a.m.ViewRows/2))
	case k.is("pageup") || k.is("ctrl-u"):
		a.scroll(-max(5, a.m.ViewRows/2))
	case k.is("g") || k.is("home"):
		a.toTop()
	case k.is("G") || k.is("end"):
		a.toEnd()
	case k.is("e"):
		a.toggleLastExpandable()
	case k.is("r"):
		a.mu.Lock()
		id := a.m.ID
		a.mu.Unlock()
		if err := a.open(a.root, id); err != nil {
			a.noticeErr(err.Error())
		}
	case k.is("n"):
		a.newSession()
	case k.is("["):
		a.switchSession(-1)
	case k.is("]"):
		a.switchSession(1)
	case k.is("p") || k.is("shift-tab"):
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
			idx := int(k.Rune - '1')
			if idx >= 0 && idx < len(q.Options) {
				a.answerQuestion(q.ID, []int{idx}, "")
			} else if idx == len(q.Options) {
				a.mu.Lock()
				a.m.QIdx = idx
				a.m.QCustom = true
				a.editing = true
				a.mu.Unlock()
				a.ping()
			}
		}
	case k.is("ctrl-o"):
		a.answerNow()
	case k.is("ctrl-p") || k.is("ctrl-x"):
		a.openCommands()
	case k.is("ctrl-s") || k.is("ctrl-dot"):
		a.openSessions()
	case k.is("ctrl-t"):
		a.openDefaultDrawer()
	case k.is("ctrl-l"):
		a.cycleVerbosity()
	case k.is("ctrl-g"):
		a.openGitDiff()
	case k.is("ctrl-e"):
		a.cycleEffort()
	}
	return false, nil
}

// handleQuitKey implements double-tap Ctrl+C to quit: the first press arms a
// short confirmation prompt without erasing input or closing cards/modals, and
// a second Ctrl+C exits cleanly.
func (a *app) handleQuitKey() bool {
	a.mu.Lock()
	if a.quitArm {
		a.quitArm = false
		a.mu.Unlock()
		return true
	}
	a.quitArm = true
	a.quitGen++
	gen := a.quitGen
	a.mu.Unlock()
	a.setNotice("Press Ctrl+C again to quit", false)
	if a.dirty != nil {
		time.AfterFunc(2500*time.Millisecond, func() {
			a.mu.Lock()
			if a.quitGen == gen && a.quitArm {
				a.quitArm = false
				if a.m.Notice == "Press Ctrl+C again to quit" {
					a.m.Notice = ""
				}
				a.mu.Unlock()
				a.ping()
				return
			}
			a.mu.Unlock()
		})
	}
	return false
}

func (a *app) disarmQuit() {
	a.mu.Lock()
	if !a.quitArm {
		a.mu.Unlock()
		return
	}
	a.quitArm = false
	a.quitGen++
	if a.m.Notice == "Press Ctrl+C again to quit" {
		a.m.Notice = ""
	}
	a.mu.Unlock()
	a.ping()
}

const stopPromptText = "Press Esc again to stop the turn (any other key continues)"

// handleStopEsc implements double-tap Esc to stop an active turn. It returns
// true when the turn is busy and Esc was consumed for arming or stopping.
func (a *app) handleStopEsc() bool {
	a.mu.Lock()
	busy := a.m.Status != "" && a.m.Status != "idle"
	id := a.m.ID
	if !busy {
		a.stopArm = false
		a.mu.Unlock()
		return false
	}
	if a.stopArm {
		a.stopArm = false
		a.stopGen++
		if a.m.Notice == stopPromptText {
			a.m.Notice = ""
		}
		a.mu.Unlock()
		if a.c != nil && id != "" {
			a.do(func() error { return a.c.Stop(a.root, id) })
		}
		a.ping()
		return true
	}
	a.stopArm = true
	a.stopGen++
	gen := a.stopGen
	a.mu.Unlock()
	a.setNotice(stopPromptText, false)
	if a.dirty != nil {
		time.AfterFunc(3*time.Second, func() {
			a.mu.Lock()
			if a.stopGen == gen && a.stopArm {
				a.stopArm = false
				if a.m.Notice == stopPromptText {
					a.m.Notice = ""
				}
				a.mu.Unlock()
				a.ping()
				return
			}
			a.mu.Unlock()
		})
	}
	return true
}

func (a *app) disarmStop() {
	a.mu.Lock()
	if !a.stopArm {
		a.mu.Unlock()
		return
	}
	a.stopArm = false
	a.stopGen++
	if a.m.Notice == stopPromptText {
		a.m.Notice = ""
	}
	a.mu.Unlock()
	a.ping()
}

// edit is one key while the composer is active.
func (a *app) edit(k key) (bool, error) {
	// Handle navigation inside the inline / autocomplete popup first.
	if menu := a.slashMenu(); menu != nil {
		switch {
		case k.is("up"):
			a.slashIdx = (menu.Cursor - 1 + len(menu.Items)) % len(menu.Items)
			a.ping()
			return false, nil
		case k.is("down"):
			a.slashIdx = (menu.Cursor + 1) % len(menu.Items)
			a.ping()
			return false, nil
		case k.is("tab"):
			chosen := menu.Items[menu.Cursor]
			fill := chosen.Name
			if chosen.HasArgs {
				fill += " "
			}
			a.mu.Lock()
			a.input = fill
			a.cursor = utf8.RuneCountInString(fill)
			a.slashDismissed = true
			a.mu.Unlock()
			a.ping()
			return false, nil
		case k.is("enter"):
			chosen := menu.Items[menu.Cursor]
			a.mu.Lock()
			a.input = ""
			a.cursor = 0
			a.slashIdx = 0
			a.slashDismissed = false
			a.mu.Unlock()
			quit := a.runSlash(chosen.Name)
			a.ping()
			return quit, nil
		case k.is("esc"):
			a.mu.Lock()
			a.slashDismissed = true
			a.mu.Unlock()
			a.ping()
			return false, nil
		}
	}

	switch {
	case k.is("esc"):
		a.mu.Lock()
		_, _, hadSel := a.selRangeLocked()
		hadChatSel := a.chatSelLocked() != nil
		if hadSel {
			a.clearSelLocked()
		}
		if hadChatSel {
			a.clearChatSelLocked()
		}
		inCustom := !hadSel && !hadChatSel && a.m.Question != nil && a.m.QCustom
		a.mu.Unlock()
		if hadSel || hadChatSel {
			a.ping()
			return false, nil
		}
		if inCustom {
			a.mu.Lock()
			a.m.QCustom = false
			a.input = ""
			a.cursor = 0
			a.mu.Unlock()
			a.ping()
			return false, nil
		}
		if a.handleStopEsc() {
			return false, nil
		}
		a.mu.Lock()
		if a.m.Notice != "" {
			a.m.Notice = ""
		} else {
			a.editing = false
		}
		a.mu.Unlock()
		a.ping()
	case k.is("enter"):
		a.mu.Lock()
		q := a.m.Question
		perm := a.m.Perm
		qCustom := a.m.QCustom
		typed := strings.TrimSpace(a.input) != ""
		a.mu.Unlock()
		if q != nil {
			if qCustom {
				if !typed {
					a.notice("Type your answer first, or press Esc to pick an option")
					return false, nil
				}
				return a.send()
			}
			// Never send stray input while a question option is selected;
			// require choosing an option or explicitly entering "Type your own answer".
			a.choose()
			return false, nil
		}
		if perm != nil && !typed {
			a.choose()
		} else {
			return a.send()
		}
	case k.is("newline") || k.is("ctrl-j"):
		a.insertText("\n")
	case k.is("ctrl-n"):
		a.newSession()
	case k.is("shift-tab"):
		a.togglePlan()
	case k.is("ctrl-p") || k.is("ctrl-x"):
		a.openCommands()
	case k.is("ctrl-s") || k.is("ctrl-dot"):
		a.openSessions()
	case k.is("ctrl-t"):
		a.openDefaultDrawer()
	case k.is("ctrl-l"):
		a.cycleVerbosity()
	case k.is("ctrl-g"):
		a.openGitDiff()
	case k.is("ctrl-e"):
		if a.input == "" {
			a.cycleEffort()
		} else {
			a.mu.Lock()
			a.cursor = utf8.RuneCountInString(a.input)
			a.mu.Unlock()
			a.ping()
		}
	case k.is("ctrl-v") || k.is("empty-paste"):
		if !a.questionLocksInput() {
			a.pasteFromClipboard()
		}
	case k.is("ctrl-o"):
		a.answerNow()
	case k.is("pageup"):
		a.scroll(-max(5, a.m.ViewRows/2))
	case k.is("pagedown"):
		a.scroll(max(5, a.m.ViewRows/2))
	case k.is("end"):
		if a.input == "" {
			a.toEnd()
		} else {
			a.moveInputLineEdge(1)
		}
	case k.is("home") || k.is("ctrl-a"):
		if a.input == "" && k.is("home") {
			a.toTop()
		} else {
			a.moveInputLineEdge(-1)
		}
	case k.is("left"):
		if a.input == "" && a.moveSel(-1) {
			break
		}
		a.mu.Lock()
		if lo, _, ok := a.selRangeLocked(); ok {
			a.cursor = lo
			a.clearSelLocked()
		} else {
			a.cursor = stepOverAttach(a.input, a.cursor, -1)
		}
		a.inputFollow = true
		a.mu.Unlock()
		a.ping()
	case k.is("right"):
		if a.input == "" && a.moveSel(1) {
			break
		}
		a.mu.Lock()
		if _, hi, ok := a.selRangeLocked(); ok {
			a.cursor = hi
			a.clearSelLocked()
		} else {
			a.cursor = stepOverAttach(a.input, a.cursor, 1)
		}
		a.inputFollow = true
		a.mu.Unlock()
		a.ping()
	case k.is("shift-left"):
		a.extendSelectionHorizontal(-1)
	case k.is("shift-right"):
		a.extendSelectionHorizontal(1)
	case k.is("shift-up"):
		a.extendSelectionVertical(-1)
	case k.is("shift-down"):
		a.extendSelectionVertical(1)
	case k.is("word-left"):
		a.moveWord(-1)
	case k.is("word-right"):
		a.moveWord(1)
	case k.is("up"):
		if a.moveSelVertical(-1) {
			break
		}
		if a.moveInputVertical(-1) {
			break
		}
		if a.input == "" && a.follow && a.recallHistory(-1) {
			break
		}
		if a.histIdx >= 0 && a.recallHistory(-1) {
			break
		}
		a.scroll(-1)
	case k.is("down"):
		if a.moveSelVertical(1) {
			break
		}
		if a.moveInputVertical(1) {
			break
		}
		if a.histIdx >= 0 && a.recallHistory(1) {
			break
		}
		if a.input == "" && a.follow && a.m.Question == nil {
			a.openDefaultDrawer()
			break
		}
		a.scroll(1)
	case k.is("backspace"):
		a.mu.Lock()
		if a.deleteSelLocked() {
			a.inputFollow = true
			a.pruneRemovedAttachmentsLocked()
			a.slashIdx = 0
			a.slashDismissed = false
			a.mu.Unlock()
			a.ping()
			break
		}
		r := []rune(a.input)
		if lo, hi, ok := attachSpanTouchingBack(a.input, a.cursor); ok {
			// Delete the entire [Image N] / [File N] token atomically in one press.
			a.input = string(append(r[:lo], r[hi:]...))
			a.cursor = lo
			a.inputFollow = true
			a.pruneRemovedAttachmentsLocked()
			a.slashIdx = 0
			a.slashDismissed = false
			a.mu.Unlock()
			a.ping()
			break
		}
		if a.cursor > 0 && a.cursor <= len(r) {
			r = append(r[:a.cursor-1], r[a.cursor:]...)
			a.input = string(r)
			a.cursor--
			a.inputFollow = true
			a.pruneRemovedAttachmentsLocked()
			a.slashIdx = 0
			a.slashDismissed = false
		}
		a.mu.Unlock()
		a.ping()
	case k.is("delete"):
		a.mu.Lock()
		if a.deleteSelLocked() {
			a.inputFollow = true
			a.pruneRemovedAttachmentsLocked()
			a.slashIdx = 0
			a.slashDismissed = false
			a.mu.Unlock()
			a.ping()
			break
		}
		r := []rune(a.input)
		if lo, hi, ok := attachSpanTouchingForward(a.input, a.cursor); ok {
			// Delete the entire [Image N] / [File N] token atomically in one press.
			a.input = string(append(r[:lo], r[hi:]...))
			a.cursor = lo
			a.inputFollow = true
			a.pruneRemovedAttachmentsLocked()
			a.slashIdx = 0
			a.slashDismissed = false
			a.mu.Unlock()
			a.ping()
			break
		}
		if a.cursor >= 0 && a.cursor < len(r) {
			r = append(r[:a.cursor], r[a.cursor+1:]...)
			a.input = string(r)
			a.inputFollow = true
			a.pruneRemovedAttachmentsLocked()
			a.slashIdx = 0
			a.slashDismissed = false
		}
		a.mu.Unlock()
		a.ping()
	case k.is("ctrl-w"):
		a.deleteWordBack()
	case k.is("ctrl-u"):
		a.mu.Lock()
		r := []rune(a.input)
		if a.cursor > 0 && a.cursor <= len(r) {
			a.input = string(r[a.cursor:])
			a.cursor = 0
		} else {
			a.input = ""
			a.cursor = 0
		}
		a.pruneRemovedAttachmentsLocked()
		a.slashIdx = 0
		a.slashDismissed = false
		a.mu.Unlock()
		a.ping()
	case k.is("ctrl-k"):
		a.mu.Lock()
		r := []rune(a.input)
		if a.cursor >= 0 && a.cursor < len(r) {
			a.input = string(r[:a.cursor])
		}
		a.pruneRemovedAttachmentsLocked()
		a.slashIdx = 0
		a.slashDismissed = false
		a.mu.Unlock()
		a.ping()
	case k.Paste != "":
		if a.questionLocksInput() {
			break
		}
		if dropped := extractDroppedPaths(k.Paste); len(dropped) > 0 {
			for _, p := range dropped {
				a.attachLocalPath(p, filepath.Base(p))
			}
			break
		}
		clean := strings.ReplaceAll(strings.ReplaceAll(k.Paste, "\r\n", "\n"), "\r", "\n")
		a.insertText(clean)
	case k.Rune == ' ' && a.input == "" && a.toggleQuestionOption():
		// Space toggles the highlighted choice in multi-select questions.
	case k.Rune != 0:
		if a.questionLocksInput() {
			break
		}
		a.insertText(string(k.Rune))
	}
	return false, nil
}

func (a *app) insertText(s string) {
	a.mu.Lock()
	a.deleteSelLocked()
	r := []rune(a.input)
	pos := clamp(a.cursor, 0, len(r))
	ins := []rune(s)
	out := make([]rune, 0, len(r)+len(ins))
	out = append(out, r[:pos]...)
	out = append(out, ins...)
	out = append(out, r[pos:]...)
	a.input = string(out)
	a.cursor = pos + len(ins)
	a.clearSelLocked()
	a.inputFollow = true
	a.histIdx = -1
	a.slashIdx = 0
	a.slashDismissed = false
	a.mu.Unlock()
	a.ping()
}

func (a *app) selRangeLocked() (int, int, bool) {
	if a.selAnchor < 0 {
		return 0, 0, false
	}
	n := utf8.RuneCountInString(a.input)
	lo := clamp(min(a.selAnchor, a.cursor), 0, n)
	hi := clamp(max(a.selAnchor, a.cursor), 0, n)
	if lo >= hi {
		return 0, 0, false
	}
	return lo, hi, true
}

func (a *app) clearSelLocked() {
	a.selAnchor = -1
	a.selecting = false
}

func (a *app) chatSelLocked() *chatSelRange {
	if a.chatSelAnchorRow < 0 {
		return nil
	}
	return normalizeChatSel(a.chatSelAnchorRow, a.chatSelAnchorCol, a.chatSelHeadRow, a.chatSelHeadCol)
}

func (a *app) clearChatSelLocked() {
	a.chatSelecting = false
	a.chatSelAnchorRow = -1
	a.chatSelAnchorCol = 0
	a.chatSelHeadRow = -1
	a.chatSelHeadCol = 0
}

func (a *app) copyChatSelection() {
	a.mu.Lock()
	sel := a.chatSelLocked()
	plain := a.m.TransPlain
	a.mu.Unlock()
	txt := extractChatSelection(plain, sel)
	if txt == "" {
		return
	}
	if writeClipboardText(a.root, txt) {
		a.notice(fmt.Sprintf("Copied %d chars", utf8.RuneCountInString(txt)))
	}
}

// chatCoordsLocked maps a 1-based screen (x, y) in the transcript viewport to
// an absolute (transcriptRow, visibleCol) pair.
func (a *app) chatCoordsLocked(x, y int) (int, int, bool) {
	if len(a.m.TransPlain) == 0 || a.m.ViewRows <= 0 {
		return 0, 0, false
	}
	relY := (y - 1) - a.m.HeaderRows
	relY = clamp(relY, 0, a.m.ViewRows-1)
	tRow := clamp(a.m.Scroll+relY, 0, len(a.m.TransPlain)-1)
	col := clamp(x-1, 0, utf8.RuneCountInString(a.m.TransPlain[tRow]))
	return tRow, col, true
}

func (a *app) deleteSelLocked() bool {
	lo, hi, ok := a.selRangeLocked()
	if !ok {
		return false
	}
	r := []rune(a.input)
	a.input = string(append(r[:lo], r[hi:]...))
	a.cursor = lo
	a.clearSelLocked()
	return true
}

func (a *app) copySelectionToClipboard() {
	a.mu.Lock()
	lo, hi, ok := a.selRangeLocked()
	if !ok {
		a.mu.Unlock()
		return
	}
	r := []rune(a.input)
	txt := string(r[lo:hi])
	a.mu.Unlock()
	if writeClipboardText(a.root, txt) {
		a.notice(fmt.Sprintf("Copied %d chars", utf8.RuneCountInString(txt)))
	}
}

func (a *app) extendSelectionHorizontal(dir int) {
	a.mu.Lock()
	if a.selAnchor < 0 {
		a.selAnchor = a.cursor
	}
	n := utf8.RuneCountInString(a.input)
	a.cursor = clamp(a.cursor+dir, 0, n)
	if a.cursor == a.selAnchor {
		a.selAnchor = -1
	}
	a.inputFollow = true
	a.mu.Unlock()
	a.ping()
}

func (a *app) extendSelectionVertical(dir int) {
	a.mu.Lock()
	if a.input == "" {
		a.mu.Unlock()
		return
	}
	if a.selAnchor < 0 {
		a.selAnchor = a.cursor
	}
	vlines := layoutComposer(a.input, a.composerInner())
	row, col := cursorInLayout(vlines, a.cursor)
	if dir < 0 && row > 0 {
		a.cursor = runeAtLayout(vlines, row-1, col)
	} else if dir > 0 && row < len(vlines)-1 {
		a.cursor = runeAtLayout(vlines, row+1, col)
	}
	if a.cursor == a.selAnchor {
		a.selAnchor = -1
	}
	a.inputFollow = true
	a.mu.Unlock()
	a.ping()
}

// composerRuneAtLocked maps a 1-based terminal (x, y) inside or near the
// composer to the nearest rune offset in a.input. Columns to the left of the
// text area (the left margin and the ┃ border bar) clamp to column 0 so the
// border bar is never selectable.
func (a *app) composerRuneAtLocked(x, y int) int {
	vlines := layoutComposer(a.input, a.composerInner())
	if len(vlines) == 0 {
		return 0
	}
	textStartX := a.composerLeft() + 3 // 1-based column of the first text cell (past margin + ┃ + space)
	localRow := y - (a.m.BoxTop + 1)
	if localRow < 0 {
		if a.inputScroll > 0 {
			a.inputScroll--
			a.inputFollow = false
		}
		localRow = 0
	} else if a.m.InputVis > 0 && localRow >= a.m.InputVis {
		maxSc := max(0, len(vlines)-a.m.InputVis)
		if a.inputScroll < maxSc {
			a.inputScroll++
			a.inputFollow = false
		}
		localRow = a.m.InputVis - 1
	}
	col := max(0, x-textStartX)
	return runeAtLayout(vlines, a.inputScroll+localRow, col)
}

func wordBoundsAt(runes []rune, pos int) (int, int) {
	n := len(runes)
	if n == 0 {
		return 0, 0
	}
	pos = clamp(pos, 0, n-1)
	isWord := func(r rune) bool { return unicode.IsLetter(r) || unicode.IsDigit(r) || r == '_' }
	want := isWord(runes[pos])
	lo, hi := pos, pos+1
	for lo > 0 && isWord(runes[lo-1]) == want {
		lo--
	}
	for hi < n && isWord(runes[hi]) == want {
		hi++
	}
	return lo, hi
}

func (a *app) composerLeft() int {
	if empty(a.m) {
		bw := min(max(24, a.width)-4, 84)
		return max(1, (max(24, a.width)-bw)/2)
	}
	return boxLeft
}

func (a *app) composerInner() int {
	w := a.width
	if w < 24 {
		w = 80
	}
	return composerInnerWidth(w, a.composerLeft())
}

// moveInputVertical moves the cursor up or down across wrapped lines inside
// the composer. Whenever non-empty text is being edited (and not browsing
// history), it owns Up/Down so editing never hijacks the chat transcript.
func (a *app) moveInputVertical(dir int) bool {
	a.mu.Lock()
	if a.input == "" || a.histIdx >= 0 {
		a.mu.Unlock()
		return false
	}
	vlines := layoutComposer(a.input, a.composerInner())
	row, col := cursorInLayout(vlines, a.cursor)
	if dir < 0 && row > 0 {
		a.cursor = runeAtLayout(vlines, row-1, col)
	} else if dir > 0 && row < len(vlines)-1 {
		a.cursor = runeAtLayout(vlines, row+1, col)
	}
	a.clearSelLocked()
	a.inputFollow = true
	a.mu.Unlock()
	a.ping()
	return true
}

func (a *app) moveInputLineEdge(dir int) {
	a.mu.Lock()
	vlines := layoutComposer(a.input, a.composerInner())
	row, _ := cursorInLayout(vlines, a.cursor)
	if dir < 0 {
		if a.cursor == vlines[row].Start {
			a.cursor = 0
		} else {
			a.cursor = vlines[row].Start
		}
	} else {
		if a.cursor == vlines[row].End {
			a.cursor = utf8.RuneCountInString(a.input)
		} else {
			a.cursor = vlines[row].End
		}
	}
	a.clearSelLocked()
	a.inputFollow = true
	a.mu.Unlock()
	a.ping()
}

func (a *app) scrollInput(n int) {
	a.mu.Lock()
	maxSc := max(0, a.m.InputTotal-a.m.InputVis)
	a.inputScroll = clamp(a.inputScroll+n, 0, maxSc)
	a.inputFollow = false
	a.mu.Unlock()
	a.ping()
}

func (a *app) moveWord(dir int) {
	a.mu.Lock()
	r := []rune(a.input)
	pos := clamp(a.cursor, 0, len(r))
	if dir < 0 {
		for pos > 0 && unicode.IsSpace(r[pos-1]) {
			pos--
		}
		for pos > 0 && !unicode.IsSpace(r[pos-1]) {
			pos--
		}
	} else {
		for pos < len(r) && !unicode.IsSpace(r[pos]) {
			pos++
		}
		for pos < len(r) && unicode.IsSpace(r[pos]) {
			pos++
		}
	}
	a.cursor = pos
	a.inputFollow = true
	a.mu.Unlock()
	a.ping()
}

func (a *app) deleteWordBack() {
	a.mu.Lock()
	r := []rune(a.input)
	pos := clamp(a.cursor, 0, len(r))
	start := pos
	for start > 0 && unicode.IsSpace(r[start-1]) {
		start--
	}
	for start > 0 && !unicode.IsSpace(r[start-1]) {
		start--
	}
	a.input = string(append(r[:start], r[pos:]...))
	a.cursor = start
	a.pruneRemovedAttachmentsLocked()
	a.mu.Unlock()
	a.ping()
}

func (a *app) pruneRemovedAttachmentsLocked() {
	if len(a.attachments) == 0 {
		return
	}
	kept := a.attachments[:0]
	for _, att := range a.attachments {
		if strings.Contains(a.input, att.Tag) {
			kept = append(kept, att)
		}
	}
	a.attachments = kept
	if len(a.attachments) == 0 {
		a.attachSeq = 0
	}
}

func (a *app) attachLocalPath(path, displayName string) {
	img := isImagePath(path)
	a.mu.Lock()
	a.attachSeq++
	kind := "File"
	if img {
		kind = "Image"
	}
	tag := fmt.Sprintf("[%s %d]", kind, a.attachSeq)
	if displayName == "" {
		displayName = filepath.Base(path)
	}
	a.attachments = append(a.attachments, pendingAttach{
		Tag:     tag,
		Name:    displayName,
		Path:    path,
		IsImage: img,
	})
	// Add a surrounding space when attaching next to existing text.
	ins := tag + " "
	if a.cursor > 0 {
		r := []rune(a.input)
		if a.cursor <= len(r) && !unicode.IsSpace(r[a.cursor-1]) {
			ins = " " + ins
		}
	}
	a.mu.Unlock()
	a.insertText(ins)
}

// pasteFromClipboard reads an image or file from the host clipboard, stores
// image bytes in the local harness uploads folder (~/.quecto-harness/uploads),
// and attaches the local path to the current message. Falls back to text paste.
func (a *app) pasteFromClipboard() {
	if a.root == nil {
		return
	}
	if name, data, ok := readClipboardImage(a.root); ok {
		if a.c == nil {
			a.noticeErr("No harness connection for local image upload")
			return
		}
		saved, err := a.c.PasteUpload(a.root, name, data)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.attachLocalPath(saved, name)
		return
	}
	if filePath, ok := readClipboardFile(a.root); ok {
		a.attachLocalPath(filePath, filepath.Base(filePath))
		return
	}
	if txt, ok := readClipboardText(a.root); ok {
		if dropped := extractDroppedPaths(txt); len(dropped) > 0 {
			for _, p := range dropped {
				a.attachLocalPath(p, filepath.Base(p))
			}
			return
		}
		clean := strings.ReplaceAll(strings.ReplaceAll(txt, "\r\n", "\n"), "\r", "\n")
		a.insertText(clean)
		return
	}
	a.notice("Clipboard is empty")
}

func (a *app) recallHistory(dir int) bool {
	if len(a.history) == 0 {
		return false
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if dir < 0 {
		if a.histIdx < 0 {
			a.histIdx = len(a.history) - 1
		} else if a.histIdx > 0 {
			a.histIdx--
		} else {
			return false
		}
		a.input = a.history[a.histIdx]
		a.cursor = utf8.RuneCountInString(a.input)
		a.ping()
		return true
	}
	if a.histIdx < 0 {
		return false
	}
	a.histIdx++
	if a.histIdx >= len(a.history) {
		a.histIdx = -1
		a.input = ""
		a.cursor = 0
	} else {
		a.input = a.history[a.histIdx]
		a.cursor = utf8.RuneCountInString(a.input)
	}
	a.ping()
	return true
}

func (a *app) send() (bool, error) {
	a.mu.Lock()
	id, text := a.m.ID, strings.TrimSpace(a.input)
	q := a.m.Question
	pending := append([]pendingAttach(nil), a.attachments...)
	a.mu.Unlock()
	if text == "" && len(pending) == 0 && q == nil {
		a.mu.Lock()
		a.editing = false
		a.mu.Unlock()
		a.ping()
		return false, nil
	}
	// Handle slash commands directly from the composer.
	if q == nil && len(pending) == 0 && strings.HasPrefix(text, "/") {
		a.mu.Lock()
		a.input = ""
		a.cursor = 0
		a.histIdx = -1
		a.mu.Unlock()
		quit := a.runSlash(text)
		a.ping()
		return quit, nil
	}
	if text != "" {
		a.history = append(a.history, text)
		if len(a.history) > 100 {
			a.history = a.history[len(a.history)-100:]
		}
	}
	var attachPaths []string
	var sentAtts []Attachment
	for _, pa := range pending {
		attachPaths = append(attachPaths, pa.Path)
		kind := "file"
		if pa.IsImage {
			kind = "image"
		}
		sentAtts = append(sentAtts, Attachment{Path: pa.Name, Kind: kind})
	}
	queued := false
	var queuedSteers []Steer
	if q != nil {
		a.answerQuestion(q.ID, nil, text)
	} else {
		if id == "" {
			if !a.ensureSession() {
				return false, nil
			}
			a.mu.Lock()
			id = a.m.ID
			a.mu.Unlock()
		}
		res, err := a.c.Send(a.root, id, text, attachPaths...)
		if err != nil {
			a.noticeErr(err.Error())
			return false, nil
		}
		queued = res.Queued
		queuedSteers = res.Steers
	}
	a.mu.Lock()
	if q == nil {
		if queued {
			if queuedSteers != nil {
				a.m.Steers = queuedSteers
			}
		} else {
			a.m.Items = append(a.m.Items, Item{Kind: itemUser, Text: text, Attachments: sentAtts})
			if a.m.Title == "" && text != "" {
				a.m.Title = clip(oneLine(text), 60)
			}
		}
	}
	a.input = ""
	a.cursor = 0
	a.clearSelLocked()
	a.inputScroll = 0
	a.inputFollow = true
	a.attachments = nil
	a.attachSeq = 0
	a.histIdx = -1
	a.slashIdx = 0
	a.slashDismissed = false
	a.editing = true
	a.follow = true
	a.anchorIdx, a.anchorOff = -1, 0
	a.m.Notice = ""
	a.mu.Unlock()
	if q == nil {
		a.deleteDraft(id)
	}
	a.ping()
	return false, nil
}

func (a *app) runSlash(raw string) bool {
	fields := strings.Fields(raw)
	if len(fields) == 0 {
		return false
	}
	cmd := strings.ToLower(strings.TrimPrefix(fields[0], "/"))
	arg := strings.TrimSpace(strings.TrimPrefix(raw, fields[0]))
	switch cmd {
	case "", "commands":
		a.openCommands()
	case "new":
		a.newSession()
	case "sessions", "session":
		a.openSessions()
	case "rename":
		if arg != "" {
			a.renameCurrent(arg)
		} else {
			a.promptRename(a.m.ID, a.m.Title)
		}
	case "plan":
		a.setMode("plan")
	case "execute", "exec", "build":
		a.setMode("execute")
	case "mode":
		a.togglePlan()
	case "effort":
		if arg != "" {
			a.setEffort(strings.ToLower(arg))
		} else {
			a.openEfforts()
		}
	case "model", "models":
		a.openModels()
	case "agent", "agents":
		a.openAgents()
	case "attach":
		if arg == "" {
			a.openPrompt("Attach file or image", "Enter a local file path to attach.", "", func(v string) {
				if paths := extractDroppedPaths(v); len(paths) > 0 {
					for _, p := range paths {
						a.attachLocalPath(p, filepath.Base(p))
					}
				} else {
					a.noticeErr("File not found: " + strings.TrimSpace(v))
				}
			})
		} else if paths := extractDroppedPaths(arg); len(paths) > 0 {
			for _, p := range paths {
				a.attachLocalPath(p, filepath.Base(p))
			}
		} else {
			a.noticeErr("File not found: " + arg)
		}
	case "paste":
		a.pasteFromClipboard()
	case "perm", "perms", "permissions":
		a.openPermissions()
	case "allowlist", "allow":
		a.openAllowlist()
	case "tools", "toolset":
		a.openTools()
	case "verbosity", "verbose":
		if arg != "" {
			a.setVerbosity(strings.ToLower(arg))
		} else {
			a.openVerbosity()
		}
	case "settings", "config":
		a.openSettings()
	case "mcp", "mcps":
		a.openMCP()
	case "diff", "git":
		a.openGitDiff()
	case "ps", "proc", "procs", "processes":
		a.openDrawer(tabShells)
	case "queue", "queued":
		a.openQueue()
	case "todos", "tasks", "activity", "subagents":
		if cmd == "subagents" {
			a.openDrawer(tabSubagents)
		} else {
			a.openDrawer(tabTodos)
		}
	case "memory", "mem":
		a.openMemory()
	case "project", "projects":
		a.openProjects()
	case "theme", "themes":
		if arg != "" {
			for i, t := range themes {
				if strings.EqualFold(t.Name, arg) {
					a.applyTheme(i)
					a.notice("Theme set to " + t.Name)
					return false
				}
			}
			a.noticeErr("Unknown theme: " + arg)
		} else {
			a.openThemes()
		}
	case "theme-export":
		a.exportTheme()
	case "compact":
		a.compact()
	case "context", "ctx":
		a.openContext()
	case "resend", "retry":
		a.resendLast()
	case "stop":
		a.mu.Lock()
		id := a.m.ID
		a.mu.Unlock()
		a.do(func() error { return a.c.Stop(a.root, id) })
	case "answer":
		a.answerNow()
	case "status":
		a.status()
	case "help", "?":
		a.openHelp()
	case "quit", "exit", "q":
		return true
	default:
		a.noticeErr("Unknown command /" + cmd + ": try /help or Ctrl+X")
	}
	return false
}

func (a *app) do(f func() error) {
	if err := f(); err != nil {
		a.noticeErr(err.Error())
	}
}

// scroll moves the viewport by n rows, anchoring strictly by item index and
// row offset from that item's first row so scrolling is mathematically
// monotonic in both directions and can never collide across items.
func (a *app) scroll(n int) {
	a.mu.Lock()
	maxStart := max(0, a.m.TotalRows-a.m.ViewRows)
	if len(a.m.Owner) > 0 && a.m.TotalRows == 0 {
		maxStart = len(a.m.Owner) - 1
	}
	next := clamp(a.m.Scroll+n, 0, maxStart)
	a.m.Scroll = next
	if n > 0 && next >= maxStart {
		a.follow = true
		a.anchorIdx, a.anchorOff = -1, 0
	} else {
		a.follow = false
		a.anchorIdx, a.anchorOff = anchorAt(a.m.Owner, a.m.Items, next)
	}
	a.mu.Unlock()
	a.ping()
}

// anchorAt ties a scroll position to an item index and its exact offset from
// that item's first rendered row, guaranteeing firstRow(owner, idx) + off == at.
func anchorAt(rowItem []int, items []Item, at int) (int, int) {
	if len(rowItem) == 0 {
		return -1, 0
	}
	at = clamp(at, 0, len(rowItem)-1)
	for i := at; i < len(rowItem); i++ {
		if id := rowItem[i]; id >= 0 && id < len(items) {
			return id, at - firstRow(rowItem, id)
		}
	}
	for i := at - 1; i >= 0; i-- {
		if id := rowItem[i]; id >= 0 && id < len(items) {
			return id, at - firstRow(rowItem, id)
		}
	}
	return -1, 0
}

func (a *app) toTop() {
	a.mu.Lock()
	a.m.Scroll = 0
	a.follow = false
	a.anchorIdx, a.anchorOff = -1, 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) toEnd() {
	a.mu.Lock()
	a.follow = true
	a.anchorIdx, a.anchorOff = -1, 0
	a.mu.Unlock()
	a.ping()
}

func min(a, b int) int {
	if a < b {
		return a
	}
	return b
}

// questionLocksInput keeps the composer locked while a question card is open
// unless the user explicitly picked "Type your own answer". Typing directly
// while highlighting "Type your own answer" unlocks it seamlessly.
func (a *app) questionLocksInput() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.m.Question == nil || a.m.QCustom {
		return false
	}
	if a.m.QIdx == len(a.m.Question.Options) {
		a.m.QCustom = true
		return false
	}
	return true
}

// moveSel walks a waiting card's choices horizontally (or question options)
// and reports whether it handled the key.
func (a *app) moveSel(d int) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	switch {
	case a.m.Question != nil && !a.m.QCustom:
		a.m.QIdx = clamp(a.m.QIdx+d, 0, len(a.m.Question.Options))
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

// moveSelVertical consumes up/down for vertical question option lists when
// not typing a custom answer; horizontal permission cards never hijack
// vertical scrolling, and PageUp/PageDown/mouse wheel always scroll freely.
func (a *app) moveSelVertical(d int) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.m.Question != nil && !a.m.QCustom {
		a.m.QIdx = clamp(a.m.QIdx+d, 0, len(a.m.Question.Options))
		a.ping()
		return true
	}
	return false
}

func (a *app) toggleQuestionOption() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.m.Question == nil || !a.m.Question.Multi || a.m.QCustom || len(a.m.Question.Options) == 0 {
		return false
	}
	if a.m.QIdx >= len(a.m.Question.Options) {
		return false
	}
	if a.m.QChosen == nil {
		a.m.QChosen = map[int]bool{}
	}
	idx := clamp(a.m.QIdx, 0, len(a.m.Question.Options)-1)
	if a.m.QChosen[idx] {
		delete(a.m.QChosen, idx)
	} else {
		a.m.QChosen[idx] = true
	}
	a.ping()
	return true
}

func (a *app) answerQuestion(id string, options []int, text string) {
	if err := a.c.Answer(a.root, id, options, text); err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.mu.Lock()
	if a.m.Question != nil && a.m.Question.ID == id {
		a.m.Question = nil
		a.m.QChosen = nil
		a.m.QCustom = false
	}
	a.mu.Unlock()
	a.ping()
}

// choose answers the selected choice of the waiting card.
func (a *app) choose() {
	a.mu.Lock()
	q, p := a.m.Question, a.m.Perm
	qIdx, pIdx := a.m.QIdx, a.m.PermIdx
	var chosen []int
	if q != nil && q.Multi && len(a.m.QChosen) > 0 {
		for i := range q.Options {
			if a.m.QChosen[i] {
				chosen = append(chosen, i)
			}
		}
	}
	a.mu.Unlock()
	switch {
	case q != nil:
		// Selecting the final "Type your own answer" row unlocks custom input.
		if qIdx >= len(q.Options) {
			a.mu.Lock()
			a.m.QCustom = true
			a.editing = true
			a.mu.Unlock()
			a.ping()
			return
		}
		if len(chosen) == 0 {
			chosen = []int{clamp(qIdx, 0, len(q.Options)-1)}
		}
		a.answerQuestion(q.ID, chosen, "")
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
	case "thinking", "streaming", "running", "loading", "compacting":
		return true
	}
	return false
}

func clamp(n, lo, hi int) int {
	if hi < lo {
		return lo
	}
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

// commandItems is the complete command palette covering every harness feature.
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
		{Category: "Session", Name: "New session", Badge: "ctrl+n", Hint: "Start a fresh conversation in this project", run: closeIt(a.newSession)},
		{Category: "Session", Name: "Switch session", Badge: "ctrl+s", Hint: "Browse, rename or delete project sessions", run: func() bool { a.commands = false; a.openSessions(); return false }},
		{Category: "Session", Name: "Rename session", Badge: "/rename", Hint: "Set a custom title for the current session", run: func() bool { a.commands = false; a.promptRename(a.m.ID, a.m.Title); return false }},
		{Category: "Session", Name: "Toggle plan mode", Badge: "shift+tab", Hint: "Switch between Execute and Plan modes", run: closeIt(a.togglePlan)},
		{Category: "Session", Name: "Compact conversation", Badge: "/compact", Hint: "Summarize older turns to free context", run: closeIt(a.compact)},
		{Category: "Session", Name: "Context window", Badge: "/context", Hint: "Inspect context fill, token breakdown and window limit", run: func() bool { a.commands = false; a.openContext(); return false }},
		{Category: "Session", Name: "Resend last message", Badge: "/resend", Hint: "Run the previous user message again", run: closeIt(a.resendLast)},
		{Category: "Session", Name: "Answer now", Badge: "ctrl+o", Hint: "Ask a thinking reply to finish and answer", run: closeIt(a.answerNow)},
		{Category: "Session", Name: "Queued messages", Badge: "/queue", Hint: "Reorder, edit, force send or delete queued prompts", run: func() bool { a.commands = false; a.openQueue(); return false }},

		{Category: "Model & agent", Name: "Switch model", Badge: clip(a.m.Model, 22), Hint: "Choose a model on the active agent without loading it", run: func() bool { a.commands = false; a.openModels(); return false }},
		{Category: "Model & agent", Name: "Switch agent", Badge: clip(a.agentName, 18), Hint: "Point the harness at another configured agent", run: func() bool { a.commands = false; a.openAgents(); return false }},
		{Category: "Model & agent", Name: "Reasoning effort", Badge: "ctrl+e · " + nonEmpty(a.m.Effort, "auto"), Hint: "Set thinking budget: auto, off, low, medium, high, xhigh", run: func() bool { a.commands = false; a.openEfforts(); return false }},

		{Category: "Workspace & git", Name: "Git diff & status", Badge: "ctrl+g", Hint: "Inspect staged and unstaged changes in this repo", run: func() bool { a.commands = false; a.openGitDiff(); return false }},
		{Category: "Workspace & git", Name: "Switch project", Badge: "/project", Hint: "Move to another folder registered in the harness", run: func() bool { a.commands = false; a.openProjects(); return false }},
		{Category: "Workspace & git", Name: "Activity drawer (todos/agents/shells)", Badge: "ctrl+t · ↓", Hint: "Inspect todos, subagents and background shells in tabbed tabs", run: func() bool { a.commands = false; a.openDefaultDrawer(); return false }},
		{Category: "Workspace & git", Name: "Background processes", Badge: "/ps", Hint: "Inspect output or stop background shell commands", run: func() bool { a.commands = false; a.openDrawer(tabShells); return false }},
		{Category: "Workspace & git", Name: "View memory notes", Badge: "/memory", Hint: "Read remembered notes stored by the harness", run: func() bool { a.commands = false; a.openMemory(); return false }},

		{Category: "Harness settings", Name: "Permission policy", Badge: nonEmpty(a.cfg.Permissions, "ask"), Hint: "Switch between ask, allowlist and full auto", run: func() bool { a.commands = false; a.openPermissions(); return false }},
		{Category: "Harness settings", Name: "Project allowlist", Badge: "/allowlist", Hint: "Review or remove permanently allowed command prefixes", run: func() bool { a.commands = false; a.openAllowlist(); return false }},
		{Category: "Harness settings", Name: "Toolset & tools", Badge: nonEmpty(a.cfg.Toolset, "full"), Hint: "Pick preset (full, minimal, readonly) or toggle tools", run: func() bool { a.commands = false; a.openTools(); return false }},
		{Category: "Harness settings", Name: "MCP servers", Badge: "/mcp", Hint: "Inspect MCP status and toggle servers on or off", run: func() bool { a.commands = false; a.openMCP(); return false }},
		{Category: "Harness settings", Name: "General settings", Badge: "/settings", Hint: "Edit compaction threshold, shell, timeouts and limits", run: func() bool { a.commands = false; a.openSettings(); return false }},

		{Category: "Appearance & system", Name: "Theme", Badge: a.theme.Name, Hint: "Live preview built-in and ~/.quecto-harness/themes/*.json themes", run: func() bool { a.commands = false; a.openThemes(); return false }},
		{Category: "Appearance & system", Name: "Verbosity", Badge: "ctrl+l · " + nonEmpty(a.verbosity, "medium"), Hint: "Control transcript detail: low, medium or high", run: func() bool { a.commands = false; a.openVerbosity(); return false }},
		{Category: "Appearance & system", Name: "Export theme template", Badge: "/theme-export", Hint: "Write a customizable JSON theme into ~/.quecto-harness/themes", run: closeIt(a.exportTheme)},
		{Category: "Appearance & system", Name: "View status", Badge: "/status", Hint: "Show active mode, agent, model, context fill and policy", run: closeIt(a.status)},
		{Category: "Appearance & system", Name: "Help & keybindings", Badge: "/help", Hint: "Show shortcuts, slash commands and customization paths", run: func() bool { a.commands = false; a.openHelp(); return false }},
		{Category: "Appearance & system", Name: "Quit", Badge: "ctrl+c", Hint: "Leave the terminal UI (the harness keeps running)", run: func() bool { return true }},
	}
}

func nonEmpty(s, fallback string) string {
	if s == "" {
		return fallback
	}
	return s
}

func (a *app) filteredCommands() []command {
	q := strings.ToLower(strings.TrimSpace(a.query))
	items := a.commandItems()
	if q == "" {
		return items
	}
	out := make([]command, 0, len(items))
	for _, c := range items {
		hay := strings.ToLower(c.Category + " " + c.Name + " " + c.Badge + " " + c.Hint)
		if strings.Contains(hay, q) {
			out = append(out, c)
		}
	}
	return out
}

func (a *app) buildPickPalette() palette {
	switch a.pickKind {
	case "theme":
		return palette{
			Title:    "Themes",
			Subtitle: "Custom themes load from ~/.quecto-harness/themes/*.json",
			Items:    a.themeItems(),
			Footer:   "↑↓ live preview · Enter save · Esc revert",
		}
	case "verbosity":
		return palette{
			Title:    "Verbosity",
			Subtitle: "Controls transcript detail (saved in ~/.quecto-harness/tui-verbosity)",
			Items:    a.verbosityItems(),
			Footer:   "↑↓ move · Enter apply · Esc close",
		}
	case "model":
		return palette{
			Title:      "Models",
			Subtitle:   "Active agent: " + nonEmpty(a.agentName, "(none)"),
			Query:      a.pickQuery,
			Searchable: true,
			Items:      a.modelItems(),
			Footer:     "Type to filter · Enter select · r refresh · Esc close",
		}
	case "agent":
		return palette{
			Title:    "Agents",
			Subtitle: "Manage model endpoints, sampling and instructions",
			Items:    a.agentItems(),
			Footer:   "Enter select · e edit · t probe · d delete · Esc close",
		}
	case "agent-edit":
		name := "Agent"
		sub := ""
		if ag := a.editingAgent(); ag != nil {
			name = "Edit agent · " + ag.Name
			sub = nonEmpty(ag.URL, "Configure URL, protocol and model")
		}
		return palette{
			Title:    name,
			Subtitle: sub,
			Items:    a.agentEditItems(),
			Footer:   "↑↓ move · Enter edit or toggle · Esc back",
		}
	case "effort":
		return palette{
			Title:    "Reasoning effort",
			Subtitle: "Applies to this session",
			Items:    a.effortItems(),
			Footer:   "↑↓ move · Enter apply · Esc close",
		}
	case "permissions":
		return palette{
			Title:    "Permission policy",
			Subtitle: "Applies across harness sessions",
			Items:    a.permissionItems(),
			Footer:   "↑↓ move · Enter apply · Esc close",
		}
	case "allowlist":
		return palette{
			Title:    "Project allowlist",
			Subtitle: shortProject(a.project, 52),
			Items:    a.allowlistItems(),
			Footer:   "↑↓ move · d or Backspace remove · Esc close",
		}
	case "tools":
		return palette{
			Title:    "Toolset & tools",
			Subtitle: "Preset applies to new sessions (active: " + nonEmpty(a.cfg.Toolset, "full") + ")",
			Items:    a.toolItems(),
			Footer:   "↑↓ move · Enter pick preset or toggle tool · Esc close",
		}
	case "settings":
		return palette{
			Title:    "General settings",
			Subtitle: "Saved directly to ~/.quecto-harness/config.json",
			Items:    a.settingsItems(),
			Footer:   "↑↓ move · Enter edit or toggle · Esc close",
		}
	case "mcp":
		return palette{
			Title:    "MCP servers",
			Subtitle: "Configured in ~/.quecto-harness/mcp.json",
			Items:    a.mcpItems(),
			Footer:   "Enter toggle · e edit · t probe · d delete · r refresh · Esc close",
		}
	case "mcp-edit":
		title := "Edit MCP server"
		sub := ""
		if srv := a.editingMCP(); srv != nil {
			title = "Edit MCP · " + srv.Name
			sub = nonEmpty(srv.Transport, "stdio")
			if srv.Error != "" {
				sub += " · " + srv.Error
			} else if srv.Problem != "" {
				sub += " · " + srv.Problem
			}
		}
		return palette{
			Title:    title,
			Subtitle: sub,
			Items:    a.mcpEditItems(),
			Footer:   "↑↓ move · Enter edit or toggle · Esc back",
		}
	case "mcp-kv":
		title := "MCP environment"
		if a.mcpKVKind == "headers" {
			title = "MCP HTTP headers"
		}
		if srv := a.editingMCP(); srv != nil {
			title += " · " + srv.Name
		}
		return palette{
			Title:  title,
			Items:  a.mcpKVItems(),
			Footer: "Enter add or edit · d delete · Esc back",
		}
	case "processes":
		return palette{
			Title:    "Background processes",
			Subtitle: "Processes launched by this session",
			Items:    a.processItems(),
			Footer:   "↑↓ move · Enter view output · x stop · Esc close",
		}
	case "projects":
		return palette{
			Title:  "Projects",
			Items:  a.projectItems(),
			Footer: "↑↓ move · Enter switch · a add path · Esc close",
		}
	case "queue":
		return palette{
			Title:    "Queued messages",
			Subtitle: fmt.Sprintf("%d waiting in queue", len(a.m.Steers)),
			Items:    a.queueListItems(),
			Footer:   "↑↓ move · Enter actions · d delete · Esc close",
		}
	case "queue-item":
		title := "Queued message"
		sub := ""
		if idx, st, ok := a.findSteer(a.editSteerID); ok {
			title = fmt.Sprintf("Queued #%d of %d", idx+1, len(a.m.Steers))
			sub = clip(oneLine(st.Text), 60)
			if sub == "" && len(st.Attachments) > 0 {
				sub = fmt.Sprintf("(%d attachment(s))", len(st.Attachments))
			}
		}
		return palette{
			Title:    title,
			Subtitle: sub,
			Items:    a.queueActionItems(),
			Footer:   "↑↓ move · Enter run · Esc close",
		}
	default:
		return palette{
			Title:    "Sessions",
			Subtitle: shortProject(a.project, 52),
			Items:    a.sessionItems(),
			Footer:   "↑↓ move · Enter open · r rename · d delete · Esc close",
		}
	}
}

func (a *app) pickItems() []command {
	return a.buildPickPalette().Items
}

func (a *app) sessionItems() []command {
	out := make([]command, 0, len(a.sessions)+1)
	out = append(out, command{Name: "+ New session", Badge: "ctrl+n", Hint: "Start a fresh conversation"})
	for _, s := range a.sessions {
		hasD := a.hasDraft(s.ID)
		title := clip(s.Title, 44)
		if title == "" && hasD {
			title = clip(a.draftPreview(s.ID), 44)
		}
		if title == "" {
			title = "(untitled)"
		}
		var bparts []string
		if hasD {
			bparts = append(bparts, "draft")
		}
		if s.State != "" && s.State != "idle" {
			bparts = append(bparts, s.State)
		}
		if s.Messages > 0 {
			bparts = append(bparts, fmt.Sprintf("%d msg", s.Messages))
		}
		out = append(out, command{
			Name:   title,
			Badge:  strings.Join(bparts, " · "),
			Active: s.ID == a.m.ID,
			Hint:   s.ID,
		})
	}
	return out
}

func (a *app) themeItems() []command {
	out := make([]command, 0, len(themes))
	for _, t := range themes {
		out = append(out, command{
			Name:   t.Name,
			Active: t.Name == a.theme.Name,
			Hint:   t.Desc,
		})
	}
	return out
}

func (a *app) modelItems() []command {
	q := strings.ToLower(strings.TrimSpace(a.pickQuery))
	var out []command
	for _, m := range a.models {
		if q != "" && !strings.Contains(strings.ToLower(m.ID), q) {
			continue
		}
		badge := m.Status
		if m.CtxHint > 0 {
			if badge != "" {
				badge += " · "
			}
			badge += fmtTokens(m.CtxHint)
		}
		out = append(out, command{
			Name:   m.ID,
			Badge:  badge,
			Active: m.ID == a.m.Model,
		})
	}
	return out
}

func (a *app) agentItems() []command {
	out := make([]command, 0, len(a.agents)+1)
	out = append(out, command{Name: "+ Create new agent", Badge: "new", Hint: "Register a new model server endpoint in config.json"})
	for _, ag := range a.agents {
		badge := ag.Model
		if !ag.Enabled {
			badge = "disabled"
		}
		out = append(out, command{
			Name:   ag.Name,
			Badge:  clip(badge, 24),
			Active: ag.ID == a.agentID,
			Hint:   nonEmpty(ag.URL, "(no URL set)"),
		})
	}
	return out
}

var effortLevels = []struct {
	id   string
	hint string
}{
	{"auto", "Let the model server decide thinking depth"},
	{"off", "Disable extended thinking"},
	{"low", "Fast, light reasoning"},
	{"medium", "Balanced reasoning depth"},
	{"high", "Deep reasoning for complex edits"},
	{"xhigh", "Maximum reasoning budget"},
}

func (a *app) effortItems() []command {
	cur := nonEmpty(a.m.Effort, "auto")
	out := make([]command, 0, len(effortLevels))
	for _, lv := range effortLevels {
		out = append(out, command{
			Name:   lv.id,
			Active: lv.id == cur,
			Hint:   lv.hint,
		})
	}
	return out
}

func (a *app) permissionItems() []command {
	cur := nonEmpty(a.cfg.Permissions, "ask")
	return []command{
		{Name: "Ask", Badge: "ask", Active: cur == "ask", Hint: "Every write and command asks before running"},
		{Name: "Allowlist", Badge: "allowlist", Active: cur == "allowlist", Hint: "Writes and allowlisted commands run automatically; the rest ask"},
		{Name: "IDGAF (full auto)", Badge: "full", Active: cur == "full", Hint: "Every tool call runs unreviewed (asks confirmation)"},
	}
}

var verbosityLevels = []struct {
	id   string
	hint string
}{
	{"low", "Minimal: hides thoughts and collapses tool output to one line"},
	{"medium", "Balanced: collapsed thoughts and compact tool previews"},
	{"high", "Full detail: expands thoughts and up to 40 lines of tool output"},
}

func (a *app) verbosityItems() []command {
	cur := nonEmpty(a.verbosity, "medium")
	out := make([]command, 0, len(verbosityLevels))
	for _, lv := range verbosityLevels {
		out = append(out, command{
			Name:   lv.id,
			Active: lv.id == cur,
			Hint:   lv.hint,
		})
	}
	return out
}

func (a *app) openVerbosity() {
	a.mu.Lock()
	a.pick = true
	a.pickKind = "verbosity"
	a.pickQuery = ""
	a.pickIdx = 1
	cur := nonEmpty(a.verbosity, "medium")
	for i, lv := range verbosityLevels {
		if lv.id == cur {
			a.pickIdx = i
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) setVerbosity(level string) {
	switch level {
	case "low", "medium", "high":
	default:
		a.noticeErr("Verbosity must be low, medium or high")
		return
	}
	a.mu.Lock()
	a.verbosity = level
	a.m.Verbosity = level
	path := a.verbosityPath
	a.mu.Unlock()
	if path != "" {
		_ = os.WriteFile(path, []byte(level+"\n"), 0o600)
	}
	a.notice("Verbosity set to " + level)
}

func (a *app) cycleVerbosity() {
	cur := nonEmpty(a.verbosity, "medium")
	next := "medium"
	switch cur {
	case "low":
		next = "medium"
	case "medium":
		next = "high"
	case "high":
		next = "low"
	}
	a.setVerbosity(next)
}

func (a *app) allowlistItems() []command {
	out := make([]command, 0, len(a.allowlist))
	for _, p := range a.allowlist {
		out = append(out, command{Name: p, Badge: "allowed"})
	}
	return out
}

func (a *app) toolItems() []command {
	cur := nonEmpty(a.cfg.Toolset, "full")
	out := []command{
		{Category: "Presets", Name: "Full", Badge: "full", Active: cur == "full", Hint: "Every tool the harness ships with"},
		{Category: "Presets", Name: "Minimal", Badge: "minimal", Active: cur == "minimal", Hint: "Reads and edits files, runs commands"},
		{Category: "Presets", Name: "Read only", Badge: "readonly", Active: cur == "readonly", Hint: "Looks around and asks; changes nothing"},
	}
	if a.toolsDbg != nil {
		on := map[string]bool{}
		if cur == "custom" {
			for _, n := range a.cfg.Tools {
				on[n] = true
			}
		} else if list, ok := a.toolsDbg.Sent[cur]; ok {
			for _, n := range list {
				on[n] = true
			}
		}
		for _, spec := range a.toolsDbg.Tools {
			badge := "off"
			if on[spec.Name] {
				badge = fmt.Sprintf("on · %dt", spec.Tokens)
			}
			out = append(out, command{
				Category: "Tools",
				Name:     spec.Name,
				Badge:    badge,
				Active:   on[spec.Name],
			})
		}
	}
	return out
}

func (a *app) settingsItems() []command {
	c := a.cfg
	waitVal := "off"
	if c.SubagentWait {
		waitVal = "on"
	}
	return []command{
		{Category: "Execution", Name: "Compact at", Badge: fmt.Sprintf("%.2f", c.CompactAt), Hint: "Context fill fraction (0.05 to 0.95) that triggers compaction"},
		{Category: "Execution", Name: "Shell", Badge: nonEmpty(c.Shell, "default"), Hint: "Shell binary used for bash commands"},
		{Category: "Execution", Name: "Command timeout (s)", Badge: fmt.Sprint(c.CommandTimeoutS), Hint: "Maximum seconds a foreground command runs (1 to 3600)"},
		{Category: "Execution", Name: "Background after (s)", Badge: fmt.Sprint(c.BackgroundAfterS), Hint: "Seconds before moving a running command to background (0 disables)"},
		{Category: "Execution", Name: "Output limit (bytes)", Badge: fmt.Sprint(c.OutputLimitBytes), Hint: "Maximum bytes captured per tool call (1024 to 4194304)"},
		{Category: "Execution", Name: "Max tool calls", Badge: fmt.Sprint(c.MaxToolCalls), Hint: "Tool call budget per turn (0 is unlimited, max 1000)"},
		{Category: "Execution", Name: "Wait for subagents", Badge: waitVal, Active: c.SubagentWait, Hint: "Toggle whether a turn waits for spawned subagents"},
	}
}

func (a *app) mcpItems() []command {
	out := make([]command, 0, len(a.mcpList)+1)
	out = append(out, command{Name: "+ Add MCP server", Badge: "new", Hint: "Add a stdio or HTTP MCP server to mcp.json"})
	for _, s := range a.mcpList {
		st := s.State
		if !s.Enabled {
			st = "disabled"
		} else if s.Error != "" {
			st = "error"
		}
		badge := fmt.Sprintf("%s · %d tools", st, len(s.Tools))
		hint := s.Command
		if s.URL != "" {
			hint = s.URL
		}
		if s.Error != "" {
			hint = s.Error
		}
		out = append(out, command{
			Name:   s.Name,
			Badge:  badge,
			Active: s.Enabled && s.State == "running",
			Hint:   hint,
		})
	}
	return out
}

func (a *app) processItems() []command {
	out := make([]command, 0, len(a.procs))
	for _, p := range a.procs {
		badge := p.Status
		if p.ExitCode != nil {
			badge = fmt.Sprintf("%s (exit %d)", p.Status, *p.ExitCode)
		}
		out = append(out, command{
			Name:   clip(p.Command, 40),
			Badge:  badge,
			Active: p.Status == "running",
			Hint:   "id " + p.ID,
		})
	}
	return out
}

func (a *app) findSteer(id string) (int, Steer, bool) {
	for i, st := range a.m.Steers {
		if st.ID == id {
			return i, st, true
		}
	}
	return -1, Steer{}, false
}

func (a *app) queueListItems() []command {
	out := make([]command, 0, len(a.m.Steers))
	for i, st := range a.m.Steers {
		lbl := clip(oneLine(st.Text), 48)
		if lbl == "" && len(st.Attachments) > 0 {
			lbl = fmt.Sprintf("(%d attachment(s))", len(st.Attachments))
		}
		out = append(out, command{
			Name:  lbl,
			Badge: fmt.Sprintf("#%d", i+1),
			Hint:  "Enter for actions (force send, edit, move, delete)",
		})
	}
	return out
}

func (a *app) queueActionItems() []command {
	idx, _, ok := a.findSteer(a.editSteerID)
	if !ok {
		return nil
	}
	total := len(a.m.Steers)
	out := []command{
		{Name: "Force send now", Badge: "stop & send", Hint: "Stop the active turn and run this prompt immediately"},
		{Name: "Edit message", Badge: "dequeue", Hint: "Pull out of queue into composer so it cannot send while editing"},
	}
	if idx > 0 {
		out = append(out, command{Name: "Move up in queue", Badge: fmt.Sprintf("#%d -> #%d", idx+1, idx), Hint: "Raise priority ahead of the previous queued prompt"})
	}
	if idx < total-1 {
		out = append(out, command{Name: "Move down in queue", Badge: fmt.Sprintf("#%d -> #%d", idx+1, idx+2), Hint: "Lower priority behind the next queued prompt"})
	}
	out = append(out, command{Name: "Delete from queue", Badge: "remove", Hint: "Discard this queued message permanently"})
	return out
}

func (a *app) openQueue() {
	a.mu.Lock()
	n := len(a.m.Steers)
	var firstID string
	if n == 1 {
		firstID = a.m.Steers[0].ID
	}
	a.mu.Unlock()
	if n == 0 {
		a.notice("No messages waiting in queue")
		return
	}
	if n == 1 {
		a.openQueueItem(firstID)
		return
	}
	a.mu.Lock()
	a.pick = true
	a.pickKind = "queue"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) openQueueItem(steerID string) {
	a.mu.Lock()
	a.editSteerID = steerID
	a.pick = true
	a.pickKind = "queue-item"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) queueActionSelect(idx int) {
	items := a.queueActionItems()
	if idx < 0 || idx >= len(items) {
		a.pick = false
		return
	}
	action := items[idx].Name
	a.mu.Lock()
	sessID := a.m.ID
	steerID := a.editSteerID
	_, st, ok := a.findSteer(steerID)
	a.mu.Unlock()
	if !ok {
		a.pick = false
		a.notice("That message was already sent")
		return
	}

	switch action {
	case "Force send now":
		a.pick = false
		go a.forceSendSteer(sessID, st)
	case "Edit message":
		// Pull out of the queue immediately so the running turn can never
		// consume or auto-send the message while the user is editing it.
		a.pick = false
		if a.c != nil && a.root != nil {
			updated, err := a.c.DeleteSteer(a.root, sessID, steerID)
			if err != nil {
				a.noticeErr(err.Error())
				return
			}
			a.mu.Lock()
			a.m.Steers = updated
			a.mu.Unlock()
		}
		a.mu.Lock()
		a.input = st.Text
		a.cursor = utf8.RuneCountInString(st.Text)
		a.clearSelLocked()
		a.inputFollow = true
		a.editing = true
		a.mu.Unlock()
		a.notice("Removed from queue for editing: press Enter to send")
	case "Move up in queue":
		if a.c != nil && a.root != nil {
			updated, err := a.c.MoveSteer(a.root, sessID, steerID, -1)
			if err != nil {
				a.noticeErr(err.Error())
				return
			}
			a.mu.Lock()
			a.m.Steers = updated
			a.mu.Unlock()
		}
	case "Move down in queue":
		if a.c != nil && a.root != nil {
			updated, err := a.c.MoveSteer(a.root, sessID, steerID, 1)
			if err != nil {
				a.noticeErr(err.Error())
				return
			}
			a.mu.Lock()
			a.m.Steers = updated
			a.mu.Unlock()
		}
	case "Delete from queue":
		a.pick = false
		if a.c != nil && a.root != nil {
			updated, err := a.c.DeleteSteer(a.root, sessID, steerID)
			if err != nil {
				a.noticeErr(err.Error())
				return
			}
			a.mu.Lock()
			a.m.Steers = updated
			a.mu.Unlock()
		}
		a.notice("Deleted queued message")
	}
}

// forceSendSteer removes one queued message, stops the running turn, waits
// briefly for the session to become idle, and sends the prompt immediately.
func (a *app) forceSendSteer(sessID string, st Steer) {
	if a.c == nil || a.root == nil {
		return
	}
	if updated, err := a.c.DeleteSteer(a.root, sessID, st.ID); err != nil {
		a.noticeErr(err.Error())
		return
	} else {
		a.mu.Lock()
		a.m.Steers = updated
		a.mu.Unlock()
		a.ping()
	}
	_ = a.c.Stop(a.root, sessID)
	deadline := time.Now().Add(2500 * time.Millisecond)
	for time.Now().Before(deadline) {
		a.mu.Lock()
		idle := a.m.Status == "" || a.m.Status == "idle"
		a.mu.Unlock()
		if idle {
			break
		}
		time.Sleep(60 * time.Millisecond)
	}
	var attachPaths []string
	for _, att := range st.Attachments {
		if att.Path != "" {
			attachPaths = append(attachPaths, att.Path)
		}
	}
	res, err := a.c.Send(a.root, sessID, st.Text, attachPaths...)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.mu.Lock()
	if res.Queued {
		a.m.Steers = res.Steers
	} else {
		a.m.Items = append(a.m.Items, Item{Kind: itemUser, Text: st.Text, Attachments: st.Attachments})
	}
	a.follow = true
	a.anchorIdx, a.anchorOff = -1, 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) projectItems() []command {
	out := make([]command, 0, len(a.projects))
	for _, p := range a.projects {
		out = append(out, command{
			Name:   shortProject(p, 52),
			Active: p == a.project,
			Hint:   p,
		})
	}
	return out
}

// Modal openers.

func (a *app) openSessions() {
	a.saveCurrentDraft()
	if a.c != nil && a.root != nil {
		_ = a.list(a.root)
	}
	a.mu.Lock()
	a.pick = true
	a.pickKind = ""
	a.pickQuery = ""
	a.pickIdx = 0
	for i, s := range a.sessions {
		if s.ID == a.m.ID {
			a.pickIdx = i + 1
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) openThemes() {
	if a.homeDir != "" {
		themes = loadUserThemes(filepath.Join(a.homeDir, "themes"))
	}
	a.mu.Lock()
	a.prevTheme = a.theme
	a.pick = true
	a.pickKind = "theme"
	a.pickQuery = ""
	a.pickIdx = 0
	for i, t := range themes {
		if t.Name == a.theme.Name {
			a.pickIdx = i
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) openModels() {
	if a.c != nil && a.root != nil {
		if ms, err := a.c.Models(a.root, false); err == nil {
			a.models = ms
		} else {
			a.noticeErr(err.Error())
		}
	}
	a.mu.Lock()
	a.pick = true
	a.pickKind = "model"
	a.pickQuery = ""
	a.pickIdx = 0
	for i, m := range a.models {
		if m.ID == a.m.Model {
			a.pickIdx = i
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) openAgents() {
	a.refreshState()
	a.mu.Lock()
	a.pick = true
	a.pickKind = "agent"
	a.pickQuery = ""
	a.pickIdx = 0
	for i, ag := range a.agents {
		if ag.ID == a.agentID {
			a.pickIdx = i + 1
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) openEfforts() {
	a.mu.Lock()
	a.pick = true
	a.pickKind = "effort"
	a.pickQuery = ""
	a.pickIdx = 0
	cur := nonEmpty(a.m.Effort, "auto")
	for i, lv := range effortLevels {
		if lv.id == cur {
			a.pickIdx = i
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) openPermissions() {
	a.refreshState()
	a.mu.Lock()
	a.pick = true
	a.pickKind = "permissions"
	a.pickQuery = ""
	a.pickIdx = 0
	switch a.cfg.Permissions {
	case "allowlist":
		a.pickIdx = 1
	case "full":
		a.pickIdx = 2
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) openAllowlist() {
	if a.c != nil && a.root != nil {
		list, err := a.c.Allowlist(a.root, a.project)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.allowlist = list
	}
	a.mu.Lock()
	a.pick = true
	a.pickKind = "allowlist"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) openTools() {
	a.refreshState()
	if a.c != nil && a.root != nil {
		if dbg, err := a.c.Tools(a.root); err == nil {
			a.toolsDbg = &dbg
		}
	}
	a.mu.Lock()
	a.pick = true
	a.pickKind = "tools"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) openSettings() {
	a.refreshState()
	a.mu.Lock()
	a.pick = true
	a.pickKind = "settings"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) openMCP() {
	if a.c != nil && a.root != nil {
		srvs, err := a.c.MCP(a.root)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.mcpList = srvs
	}
	a.mu.Lock()
	a.pick = true
	a.pickKind = "mcp"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) openProcesses() {
	if a.m.ID == "" {
		a.notice("No active session yet")
		return
	}
	if a.c != nil && a.root != nil {
		ps, err := a.c.Processes(a.root, a.m.ID)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.procs = ps
	}
	a.mu.Lock()
	a.pick = true
	a.pickKind = "processes"
	a.pickQuery = ""
	a.pickIdx = 0
	a.mu.Unlock()
	a.ping()
}

func (a *app) openProjects() {
	a.refreshState()
	a.mu.Lock()
	a.pick = true
	a.pickKind = "projects"
	a.pickQuery = ""
	a.pickIdx = 0
	for i, p := range a.projects {
		if p == a.project {
			a.pickIdx = i
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) openGitDiff() {
	if a.c == nil || a.root == nil {
		return
	}
	gi, err := a.c.GitStatus(a.root, a.project)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	th := a.theme
	inner := clamp(a.width-10, 40, 104)
	var out []string
	sub := shortProject(a.project, 60)
	if !gi.Available {
		out = append(out, th.Warn+"Git is not available on this machine."+reset)
	} else if !gi.Repo || gi.Status == nil {
		out = append(out, th.Subtle+"This project folder is not a git repository."+reset)
	} else {
		st := gi.Status
		br := st.Branch
		if br == "" && st.Detached {
			br = "HEAD@" + st.Head
		}
		sub = fmt.Sprintf("Branch %s · %d staged · %d unstaged", br, len(st.Staged), len(st.Unstaged))
		if len(st.Staged) > 0 {
			out = append(out, bold+th.Ok+"Staged changes"+reset)
			for _, f := range st.Staged {
				out = append(out, fmt.Sprintf("  %s%-10s%s %s %s+%d%s %s-%d%s", th.Ok, f.State, reset, f.Path, th.Ok, f.Added, reset, th.Red, f.Removed, reset))
			}
			out = append(out, "")
		}
		if len(st.Unstaged) > 0 {
			out = append(out, bold+th.Warn+"Unstaged changes"+reset)
			for _, f := range st.Unstaged {
				out = append(out, fmt.Sprintf("  %s%-10s%s %s %s+%d%s %s-%d%s", th.Warn, f.State, reset, f.Path, th.Ok, f.Added, reset, th.Red, f.Removed, reset))
			}
			out = append(out, "")
		}
		patch, err := a.c.GitPatch(a.root, a.project)
		if err == nil && strings.TrimSpace(patch) != "" {
			out = append(out, bold+th.Edge+"Unified diff"+reset, th.Muted+strings.Repeat("─", min(inner, 60))+reset)
			for _, l := range strings.Split(strings.TrimRight(patch, "\n"), "\n") {
				out = append(out, styleDiffLine(l, inner, th))
			}
		} else if len(st.Staged) == 0 && len(st.Unstaged) == 0 {
			out = append(out, th.Ok+"Working tree clean."+reset)
		}
	}
	a.mu.Lock()
	a.viewModal = &viewer{Title: "Git diff", Subtitle: sub, Lines: out}
	a.viewKind = "diff"
	a.mu.Unlock()
	a.ping()
}

func (a *app) openContext() {
	a.mu.Lock()
	m := a.m
	a.mu.Unlock()
	th := a.theme
	barW := clamp(a.width-34, 20, 44)
	var out []string

	// Top meter bar.
	if m.NCtx > 0 {
		pct := clamp((m.Fill*100)/m.NCtx, 0, 100)
		col := th.Teal
		if pct >= 85 {
			col = th.Red
		} else if pct >= 60 {
			col = th.Warn
		}
		filled := clamp((pct*barW+50)/100, 0, barW)
		if m.Fill > 0 && filled == 0 {
			filled = 1
		}
		bar := col + strings.Repeat("█", filled) + th.Muted + strings.Repeat("░", barW-filled) + reset
		out = append(out,
			bold+th.Edge+"Context usage"+reset,
			fmt.Sprintf("  %s  %s%s / %s (%d%%)%s", bar, bold+col, fmtTokens(m.Fill), fmtTokens(m.NCtx), pct, reset),
			fmt.Sprintf("  %sFree:%s %s tokens", th.Subtle, reset, fmtTokens(max(0, m.NCtx-m.Fill))),
		)
		if m.CompactAt > 0 && m.CompactAt < 1 {
			thresh := int(float64(m.NCtx) * m.CompactAt)
			out = append(out, fmt.Sprintf("  %sAuto-compact at:%s %s (%.0f%%)", th.Subtle, reset, fmtTokens(thresh), m.CompactAt*100))
		}
	} else {
		out = append(out,
			bold+th.Edge+"Context usage"+reset,
			fmt.Sprintf("  %sUsed:%s %s tokens", th.Subtle, reset, bold+th.Text+fmtTokens(m.Fill)+reset),
			"  "+th.Subtle+"Window limit not reported by model server."+reset,
			"  "+th.Accent+"Press m to set max_context on this agent and enable the % progress bar."+reset,
		)
	}

	// Token breakdown when available.
	if m.Breakdown != nil {
		b := m.Breakdown
		whole := m.NCtx
		if whole <= 0 {
			whole = max(1, m.Fill)
		}
		out = append(out, "", bold+th.Accent+"Breakdown"+reset)
		addRow := func(label string, tokens int, col string, est bool) {
			pct := (tokens * 100) / whole
			f := clamp((tokens*18+whole/2)/whole, 0, 18)
			if tokens > 0 && f == 0 {
				f = 1
			}
			prefix := ""
			if est {
				prefix = "~"
			}
			bar := col + strings.Repeat("█", f) + th.Muted + strings.Repeat("░", 18-f) + reset
			out = append(out, fmt.Sprintf("  %-14s %s  %s%6s%s  %s(%2d%%)%s", label, bar, th.Text, prefix+fmtTokens(tokens), reset, th.Subtle, pct, reset))
		}
		addRow("System prompt", b.System, th.Accent, true)
		addRow("Agents/rules", b.Rules, th.Teal, true)
		addRow("Tools", b.Tools, th.Warn, true)
		addRow("Messages", b.Messages, th.Ok, false)
	}

	sub := nonEmpty(m.Model, "no model")
	if m.Agent != "" {
		sub = m.Agent + " · " + sub
	}
	a.mu.Lock()
	a.viewModal = &viewer{
		Title:    "Context window",
		Subtitle: sub,
		Lines:    out,
		Footer:   "m set max_context · c compact · Esc close",
	}
	a.viewKind = "context"
	a.mu.Unlock()
	a.ping()
}

func (a *app) promptMaxContext() {
	if a.agentID == "" {
		a.noticeErr("No active agent selected")
		return
	}
	cur := ""
	for _, ag := range a.agents {
		if ag.ID == a.agentID && ag.MaxContext != nil {
			cur = fmt.Sprint(*ag.MaxContext)
			break
		}
	}
	a.openPrompt("Set agent max_context", "Enter token window size (e.g. 131072 or 262144), or blank to clear.", cur, func(v string) {
		trimmed := strings.TrimSpace(v)
		var val *int
		if trimmed != "" {
			n, err := strconv.Atoi(trimmed)
			if err != nil || n < 1024 {
				a.noticeErr("Enter a number of tokens (at least 1024), or leave blank")
				return
			}
			val = &n
		}
		if err := a.c.UpdateAgentMaxContext(a.root, a.agentID, val); err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.refreshState()
		_ = a.open(a.root, a.m.ID)
		if val != nil {
			a.notice(fmt.Sprintf("Context window set to %s", fmtTokens(*val)))
		} else {
			a.notice("Cleared agent max_context override")
		}
	})
}

func (a *app) openMemory() {
	if a.c == nil || a.root == nil {
		return
	}
	notes, problem, err := a.c.Memory(a.root)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	th := a.theme
	inner := clamp(a.width-10, 40, 100)
	var out []string
	if problem != "" {
		out = append(out, th.Red+problem+reset, "")
	}
	if len(notes) == 0 {
		out = append(out, th.Subtle+"No memory notes saved yet."+reset)
	}
	for i, n := range notes {
		for k, wl := range wrap(n, inner-5) {
			if k == 0 {
				out = append(out, fmt.Sprintf("%s%2d.%s %s", th.Accent, i+1, reset, th.Text+wl+reset))
			} else {
				out = append(out, "    "+th.Text+wl+reset)
			}
		}
	}
	a.mu.Lock()
	a.viewModal = &viewer{Title: "Memory", Subtitle: fmt.Sprintf("%d notes", len(notes)), Lines: out}
	a.viewKind = "memory"
	a.mu.Unlock()
	a.ping()
}

func (a *app) openHelp() {
	th := a.theme
	row := func(k, desc string) string {
		return fmt.Sprintf("  %s%-18s%s %s", th.Edge+bold, k, reset, th.Text+desc+reset)
	}
	head := func(t string) string { return bold + th.Accent + t + reset }
	lines := []string{
		head("Navigation & composer"),
		row("Ctrl+X", "Open command palette"),
		row("Ctrl+S", "Switch, rename or delete sessions"),
		row("Ctrl+G", "Open Git diff & status viewer"),
		row("Ctrl+T / ↓", "Open activity drawer (Todos, Subagents, Shells)"),
		row("Ctrl+V / drop", "Paste clipboard image/file locally or drag-drop a file"),
		row("Ctrl+E", "Cycle reasoning effort (when input is empty)"),
		row("Shift+Tab", "Toggle Plan / Execute mode"),
		row("Shift/Alt+Enter", "Insert newline in composer (Ctrl+J also works)"),
		row("PgUp / PgDn", "Scroll transcript smoothly (mouse wheel works too)"),
		row("End / Home", "Jump to bottom (re-follow) or top"),
		row("Esc (x2 while busy)", "Stop the active turn (first Esc prompts, any other key continues)"),
		row("Ctrl+O", "Ask thinking turn to answer now"),
		row("Ctrl+C (x2)", "Confirm and quit TUI (never clears input or options)"),
		"",
		head("Browse mode (after Esc)"),
		row("j / k / ↑ / ↓", "Scroll transcript line by line"),
		row("g / G", "Jump to top / bottom"),
		row("e / click card", "Expand or fold long tool output or thoughts"),
		row("y / a / d", "Approve once / always / deny pending permission"),
		row("i / Enter", "Return to composer"),
		"",
		head("Slash commands"),
		row("/new /sessions", "Manage sessions (/rename <title>)"),
		row("/model /agent", "Switch model or agent"),
		row("/effort /plan", "Set reasoning effort or toggle plan mode"),
		row("/perm /allowlist", "Configure permission policy and allowlist"),
		row("/tools /mcp", "Manage toolset presets and MCP servers"),
		row("/settings /diff", "Edit harness config or view Git diff"),
		row("/ps /memory", "Background processes and saved memory notes"),
		row("/theme", "Live preview themes (/theme-export writes JSON template)"),
		"",
		head("Customization"),
		row("Global rules", "~/.quecto-harness/AGENTS.md"),
		row("Custom themes", "~/.quecto-harness/themes/<name>.json"),
		row("Custom ASCII art", "~/.quecto-harness/tui-banner.txt"),
	}
	a.mu.Lock()
	a.viewModal = &viewer{Title: "Help & keybindings", Subtitle: "Quecto TUI", Lines: lines}
	a.viewKind = "help"
	a.mu.Unlock()
	a.ping()
}

// applyTheme takes the theme at i and keeps it on disk.
func (a *app) applyTheme(i int) {
	if i < 0 || i >= len(themes) {
		return
	}
	a.theme = themes[i]
	if a.themePath != "" {
		_ = os.WriteFile(a.themePath, []byte(a.theme.Name+"\n"), 0o600)
	}
}

func (a *app) exportTheme() {
	if a.homeDir == "" {
		a.noticeErr("No state directory configured for theme export")
		return
	}
	dir := filepath.Join(a.homeDir, "themes")
	path, err := exportThemeTemplate(dir, a.theme)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	themes = loadUserThemes(dir)
	a.notice("Wrote theme template to " + path)
}

func (a *app) commandKey(k key) (bool, error) {
	switch {
	case k.is("esc") || k.is("ctrl-x") || k.is("ctrl-p"):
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
	case k.is("pageup"):
		a.cmdIdx = max(0, a.cmdIdx-8)
	case k.is("pagedown"):
		a.cmdIdx += 8
	case k.is("backspace"):
		if r := []rune(a.query); len(r) > 0 {
			a.query = string(r[:len(r)-1])
		}
		a.cmdIdx = 0
	case k.is("ctrl-u"):
		a.query = ""
		a.cmdIdx = 0
	case k.is("enter"):
		items := a.filteredCommands()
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
	a.cmdIdx = clamp(a.cmdIdx, 0, max(0, len(a.filteredCommands())-1))
	a.ping()
	return false, nil
}

func (a *app) pickKey(k key) (bool, error) {
	items := a.pickItems()
	last := len(items) - 1
	searchable := a.pickKind == "model"

	switch {
	case k.is("esc") || k.is("ctrl-x") || k.is("ctrl-p") || k.is("ctrl-s") || k.is("ctrl-dot"):
		switch a.pickKind {
		case "agent-edit":
			a.openAgents()
			return false, nil
		case "mcp-kv":
			a.openMCPEdit(a.editMCPIdx)
			return false, nil
		case "mcp-edit":
			a.openMCP()
			return false, nil
		}
		a.mu.Lock()
		if a.pickKind == "theme" && a.prevTheme.Name != "" {
			a.theme = a.prevTheme
		}
		a.pick = false
		a.mu.Unlock()
	case k.is("ctrl-c"):
		return true, nil
	case k.is("up") || (!searchable && k.is("k")):
		a.pickIdx = max(0, a.pickIdx-1)
		if a.pickKind == "theme" && a.pickIdx < len(themes) {
			a.theme = themes[a.pickIdx]
		}
	case k.is("down") || (!searchable && k.is("j")):
		a.pickIdx = min(a.pickIdx+1, max(0, last))
		if a.pickKind == "theme" && a.pickIdx < len(themes) {
			a.theme = themes[a.pickIdx]
		}
	case k.is("pageup"):
		a.pickIdx = max(0, a.pickIdx-8)
		if a.pickKind == "theme" && a.pickIdx < len(themes) {
			a.theme = themes[a.pickIdx]
		}
	case k.is("pagedown"):
		a.pickIdx = min(a.pickIdx+8, max(0, last))
		if a.pickKind == "theme" && a.pickIdx < len(themes) {
			a.theme = themes[a.pickIdx]
		}
	case searchable && k.is("backspace"):
		if r := []rune(a.pickQuery); len(r) > 0 {
			a.pickQuery = string(r[:len(r)-1])
		}
		a.pickIdx = 0
	case !searchable && k.is("r"):
		switch a.pickKind {
		case "":
			if a.pickIdx > 0 && a.pickIdx-1 < len(a.sessions) {
				s := a.sessions[a.pickIdx-1]
				a.pick = false
				a.promptRename(s.ID, s.Title)
			}
		case "mcp":
			a.openMCP()
		}
	case searchable && k.is("ctrl-r"):
		if a.pickKind == "model" && a.c != nil {
			if ms, err := a.c.Models(a.root, true); err == nil {
				a.models = ms
			}
		}
	case !searchable && k.is("e"):
		switch a.pickKind {
		case "agent":
			if a.pickIdx > 0 && a.pickIdx-1 < len(a.agents) {
				a.openAgentEdit(a.agents[a.pickIdx-1].ID)
				return false, nil
			}
		case "mcp":
			if a.pickIdx > 0 && a.pickIdx-1 < len(a.mcpList) {
				a.openMCPEdit(a.pickIdx - 1)
				return false, nil
			}
		}
	case !searchable && k.is("t"):
		switch a.pickKind {
		case "agent":
			if a.pickIdx > 0 && a.pickIdx-1 < len(a.agents) {
				ag := a.agents[a.pickIdx-1]
				a.pick = false
				a.probeAgentView(&ag)
				return false, nil
			}
		case "mcp":
			if a.pickIdx > 0 && a.pickIdx-1 < len(a.mcpList) {
				srv := a.mcpList[a.pickIdx-1]
				a.pick = false
				a.probeMCPView(srv)
				return false, nil
			}
		}
	case !searchable && (k.is("d") || k.is("backspace") || k.is("x")):
		a.pickDelete(a.pickIdx)
	case !searchable && k.is("a") && a.pickKind == "projects":
		a.pick = false
		a.promptAddProject()
	case k.is("enter"):
		a.pickSelect(a.pickIdx)
	case searchable && k.Rune != 0:
		if k.Rune == 'r' && a.pickQuery == "" && a.pickKind == "model" {
			// Typing 'r' filters models normally; Ctrl+R forces refresh.
		}
		a.pickQuery += string(k.Rune)
		a.pickIdx = 0
	}
	a.pickIdx = clamp(a.pickIdx, 0, max(0, len(a.pickItems())-1))
	a.ping()
	return false, nil
}

func (a *app) pickDelete(idx int) {
	switch a.pickKind {
	case "agent":
		if idx <= 0 || idx-1 >= len(a.agents) {
			return
		}
		ag := a.agents[idx-1]
		a.pick = false
		a.deleteAgentConfirm(ag)
	case "mcp":
		if idx <= 0 || idx-1 >= len(a.mcpList) {
			return
		}
		a.pick = false
		a.deleteMCPConfirm(idx - 1)
	case "mcp-kv":
		a.mcpKVDelete(idx)
	case "":
		if idx <= 0 || idx-1 >= len(a.sessions) {
			return
		}
		s := a.sessions[idx-1]
		title := nonEmpty(s.Title, s.ID)
		a.pick = false
		a.openConfirm("Delete session", "Delete \""+clip(title, 44)+"\"?", func() {
			if err := a.c.DeleteSession(a.root, s.ID); err != nil {
				a.noticeErr(err.Error())
				return
			}
			a.deleteDraft(s.ID)
			_ = a.list(a.root)
			if s.ID == a.m.ID {
				if len(a.sessions) > 0 {
					_ = a.open(a.root, a.sessions[0].ID)
				} else {
					a.newSession()
				}
			}
			a.notice("Deleted session")
		})
	case "allowlist":
		if idx < 0 || idx >= len(a.allowlist) {
			return
		}
		prefix := a.allowlist[idx]
		list, err := a.c.RemoveAllow(a.root, a.project, prefix)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.allowlist = list
	case "queue":
		if idx < 0 || idx >= len(a.m.Steers) {
			return
		}
		st := a.m.Steers[idx]
		if a.c != nil && a.root != nil {
			updated, err := a.c.DeleteSteer(a.root, a.m.ID, st.ID)
			if err != nil {
				a.noticeErr(err.Error())
				return
			}
			a.mu.Lock()
			a.m.Steers = updated
			if len(updated) == 0 {
				a.pick = false
			}
			a.mu.Unlock()
		}
	case "processes":
		if idx < 0 || idx >= len(a.procs) {
			return
		}
		p := a.procs[idx]
		if err := a.c.StopProcess(a.root, a.m.ID, p.ID); err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.openProcesses()
	}
}

func (a *app) pickSelect(idx int) {
	kind := a.pickKind
	switch kind {
	case "theme":
		a.pick = false
		a.applyTheme(idx)
	case "verbosity":
		a.pick = false
		if idx >= 0 && idx < len(verbosityLevels) {
			a.setVerbosity(verbosityLevels[idx].id)
		}
	case "":
		a.pick = false
		if idx == 0 {
			a.newSession()
			return
		}
		if idx-1 < len(a.sessions) {
			if err := a.open(a.root, a.sessions[idx-1].ID); err != nil {
				a.noticeErr(err.Error())
			} else {
				a.sessIdx = idx - 1
			}
		}
	case "model":
		items := a.modelItems()
		if idx < 0 || idx >= len(items) || a.agentID == "" {
			a.pick = false
			return
		}
		chosen := items[idx].Name
		a.pick = false
		if err := a.c.UpdateAgentModel(a.root, a.agentID, chosen); err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.mu.Lock()
		a.m.Model = chosen
		a.mu.Unlock()
		a.notice("Model set to " + chosen)
		go a.refreshState()
	case "agent":
		if idx == 0 {
			a.createAgentPrompt()
			return
		}
		if idx-1 < 0 || idx-1 >= len(a.agents) {
			a.pick = false
			return
		}
		ag := a.agents[idx-1]
		a.pick = false
		if err := a.c.SelectAgent(a.root, ag.ID); err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.refreshState()
		a.mu.Lock()
		a.m.Model = ag.Model
		a.mu.Unlock()
		if a.m.ID == "" && a.project != "" {
			a.ensureSession()
		}
		a.notice("Active agent: " + ag.Name)
	case "agent-edit":
		a.agentEditSelect(idx)
	case "effort":
		a.pick = false
		if idx >= 0 && idx < len(effortLevels) {
			a.setEffort(effortLevels[idx].id)
		}
	case "permissions":
		a.pick = false
		modes := []string{"ask", "allowlist", "full"}
		if idx < 0 || idx >= len(modes) {
			return
		}
		chosen := modes[idx]
		if chosen == "full" {
			a.openConfirm("Enable full auto", "Every tool call and shell command will run unreviewed. Continue?", func() {
				a.saveConfig(map[string]any{"permissions": "full"}, "Permissions set to full auto")
			})
			return
		}
		a.saveConfig(map[string]any{"permissions": chosen}, "Permissions set to "+chosen)
	case "tools":
		items := a.toolItems()
		if idx < 0 || idx >= len(items) {
			return
		}
		if idx < 3 {
			presets := []string{"full", "minimal", "readonly"}
			a.saveConfig(map[string]any{"toolset": presets[idx]}, "Toolset set to "+presets[idx])
			a.openTools()
			return
		}
		if a.toolsDbg == nil {
			return
		}
		name := items[idx].Name
		on := map[string]bool{}
		cur := nonEmpty(a.cfg.Toolset, "full")
		if cur == "custom" {
			for _, n := range a.cfg.Tools {
				on[n] = true
			}
		} else if list, ok := a.toolsDbg.Sent[cur]; ok {
			for _, n := range list {
				on[n] = true
			}
		}
		want := !on[name]
		// Toggle linked tools together.
		group := []string{name}
		for _, g := range a.toolsDbg.Linked {
			for _, n := range g {
				if n == name {
					group = g
					break
				}
			}
		}
		for _, n := range group {
			if want {
				on[n] = true
			} else {
				delete(on, n)
			}
		}
		if len(on) == 0 {
			return
		}
		var picked []string
		for _, spec := range a.toolsDbg.Tools {
			if on[spec.Name] {
				picked = append(picked, spec.Name)
			}
		}
		a.saveConfig(map[string]any{"toolset": "custom", "tools": picked}, "")
		a.openTools()
	case "settings":
		a.editSetting(idx)
	case "mcp":
		if idx == 0 {
			a.createMCPPrompt()
			return
		}
		if idx-1 < 0 || idx-1 >= len(a.mcpList) {
			return
		}
		next := append([]MCPServer(nil), a.mcpList...)
		next[idx-1].Enabled = !next[idx-1].Enabled
		updated, err := a.c.SetMCP(a.root, next)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.mcpList = updated
		go a.refreshTelemetry()
	case "mcp-edit":
		a.mcpEditSelect(idx)
	case "mcp-kv":
		a.mcpKVSelect(idx)
	case "processes":
		if idx < 0 || idx >= len(a.procs) {
			return
		}
		p := a.procs[idx]
		out, err := a.c.ProcessOutput(a.root, a.m.ID, p.ID)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.pick = false
		a.mu.Lock()
		a.viewModal = &viewer{
			Title:    "Process " + p.ID,
			Subtitle: clip(p.Command, 60),
			Lines:    lines(out),
		}
		a.mu.Unlock()
	case "queue":
		if idx < 0 || idx >= len(a.m.Steers) {
			a.pick = false
			return
		}
		a.openQueueItem(a.m.Steers[idx].ID)
	case "queue-item":
		a.queueActionSelect(idx)
	case "projects":
		if idx < 0 || idx >= len(a.projects) {
			a.pick = false
			return
		}
		a.pick = false
		target := a.projects[idx]
		if target == a.project {
			return
		}
		a.saveCurrentDraft()
		a.project = target
		if err := a.list(a.root); err != nil {
			a.noticeErr(err.Error())
			return
		}
		if len(a.sessions) > 0 {
			_ = a.open(a.root, a.sessions[0].ID)
		} else {
			a.newSession()
		}
		go a.refreshTelemetry()
	}
}

func (a *app) editSetting(idx int) {
	c := a.cfg
	switch idx {
	case 0:
		a.pick = false
		a.openPrompt("Compact at", "Context fill threshold between 0.05 and 0.95.", fmt.Sprintf("%.2f", c.CompactAt), func(v string) {
			f, err := strconv.ParseFloat(strings.TrimSpace(v), 64)
			if err != nil || f < 0.05 || f > 0.95 {
				a.noticeErr("Enter a number between 0.05 and 0.95")
				return
			}
			a.saveConfig(map[string]any{"compact_at": f}, fmt.Sprintf("Compact threshold set to %.2f", f))
		})
	case 1:
		a.pick = false
		a.openPrompt("Shell", "Path to the shell binary used for commands.", c.Shell, func(v string) {
			a.saveConfig(map[string]any{"shell": strings.TrimSpace(v)}, "Shell updated")
		})
	case 2:
		a.pick = false
		a.openPrompt("Command timeout (s)", "Foreground command timeout in seconds (1 to 3600).", fmt.Sprint(c.CommandTimeoutS), func(v string) {
			n, err := strconv.Atoi(strings.TrimSpace(v))
			if err != nil || n < 1 || n > 3600 {
				a.noticeErr("Enter seconds between 1 and 3600")
				return
			}
			a.saveConfig(map[string]any{"command_timeout_s": n}, fmt.Sprintf("Command timeout set to %ds", n))
		})
	case 3:
		a.pick = false
		a.openPrompt("Background after (s)", "Seconds before moving a command to background (0 to 3600).", fmt.Sprint(c.BackgroundAfterS), func(v string) {
			n, err := strconv.Atoi(strings.TrimSpace(v))
			if err != nil || n < 0 || n > 3600 {
				a.noticeErr("Enter seconds between 0 and 3600")
				return
			}
			a.saveConfig(map[string]any{"background_after_s": n}, fmt.Sprintf("Background threshold set to %ds", n))
		})
	case 4:
		a.pick = false
		a.openPrompt("Output limit (bytes)", "Max captured output bytes (1024 to 4194304).", fmt.Sprint(c.OutputLimitBytes), func(v string) {
			n, err := strconv.Atoi(strings.TrimSpace(v))
			if err != nil || n < 1024 || n > 4194304 {
				a.noticeErr("Enter bytes between 1024 and 4194304")
				return
			}
			a.saveConfig(map[string]any{"output_limit_bytes": n}, fmt.Sprintf("Output limit set to %d bytes", n))
		})
	case 5:
		a.pick = false
		a.openPrompt("Max tool calls", "Tool call cap per turn (0 for unlimited, max 1000).", fmt.Sprint(c.MaxToolCalls), func(v string) {
			n, err := strconv.Atoi(strings.TrimSpace(v))
			if err != nil || n < 0 || n > 1000 {
				a.noticeErr("Enter a number between 0 and 1000")
				return
			}
			a.saveConfig(map[string]any{"max_tool_calls": n}, fmt.Sprintf("Max tool calls set to %d", n))
		})
	case 6:
		a.saveConfig(map[string]any{"subagent_wait": !c.SubagentWait}, "")
	}
}

func (a *app) saveConfig(patch map[string]any, okMsg string) {
	cfg, err := a.c.UpdateConfig(a.root, patch)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.cfg = cfg
	a.mu.Lock()
	a.m.Permissions = cfg.Permissions
	a.m.Toolset = cfg.Toolset
	a.mu.Unlock()
	if okMsg != "" {
		a.notice(okMsg)
	}
}

func (a *app) viewerKey(k key) (bool, error) {
	v := a.viewModal
	kind := a.viewKind
	vis := clamp(a.height-10, 4, 34)
	maxScroll := max(0, len(v.Lines)-vis)
	switch {
	case k.is("esc") || k.is("q") || k.is("ctrl-g"):
		a.mu.Lock()
		a.viewModal = nil
		a.viewKind = ""
		a.mu.Unlock()
	case k.is("ctrl-c"):
		return true, nil
	case kind == "context" && k.is("m"):
		a.mu.Lock()
		a.viewModal = nil
		a.viewKind = ""
		a.mu.Unlock()
		a.promptMaxContext()
		return false, nil
	case kind == "context" && k.is("c"):
		a.mu.Lock()
		a.viewModal = nil
		a.viewKind = ""
		a.mu.Unlock()
		a.compact()
		return false, nil
	case k.is("j") || k.is("down"):
		v.Scroll = clamp(v.Scroll+1, 0, maxScroll)
	case k.is("k") || k.is("up"):
		v.Scroll = clamp(v.Scroll-1, 0, maxScroll)
	case k.is("pagedown") || k.is("ctrl-d") || k.is(" "):
		v.Scroll = clamp(v.Scroll+max(4, vis/2), 0, maxScroll)
	case k.is("pageup") || k.is("ctrl-u"):
		v.Scroll = clamp(v.Scroll-max(4, vis/2), 0, maxScroll)
	case k.is("g") || k.is("home"):
		v.Scroll = 0
	case k.is("G") || k.is("end"):
		v.Scroll = maxScroll
	case k.is("mouse") && k.Down:
		if k.Btn == 64 {
			v.Scroll = clamp(v.Scroll-3, 0, maxScroll)
		} else if k.Btn == 65 {
			v.Scroll = clamp(v.Scroll+3, 0, maxScroll)
		}
	}
	a.ping()
	return false, nil
}

func (a *app) openPrompt(title, message, initial string, onDone func(string)) {
	a.mu.Lock()
	a.promptDlg = &promptBox{Title: title, Message: message, Value: initial}
	a.promptDone = onDone
	a.mu.Unlock()
	a.ping()
}

func (a *app) openConfirm(title, message string, onConfirm func()) {
	a.mu.Lock()
	a.promptDlg = &promptBox{Title: title, Message: message, Confirm: true}
	a.promptDone = func(string) { onConfirm() }
	a.mu.Unlock()
	a.ping()
}

func (a *app) promptKey(k key) (bool, error) {
	pr := a.promptDlg
	switch {
	case k.is("esc"):
		a.mu.Lock()
		a.promptDlg = nil
		a.promptDone = nil
		a.mu.Unlock()
	case k.is("ctrl-c"):
		return true, nil
	case k.is("enter"):
		val := pr.Value
		fn := a.promptDone
		a.mu.Lock()
		a.promptDlg = nil
		a.promptDone = nil
		a.mu.Unlock()
		if fn != nil {
			fn(val)
		}
	case !pr.Confirm && k.is("backspace"):
		if r := []rune(pr.Value); len(r) > 0 {
			pr.Value = string(r[:len(r)-1])
		}
	case !pr.Confirm && k.is("ctrl-u"):
		pr.Value = ""
	case !pr.Confirm && k.Paste != "":
		pr.Value += oneLine(k.Paste)
	case !pr.Confirm && k.Rune != 0:
		pr.Value += string(k.Rune)
	}
	a.ping()
	return false, nil
}

func (a *app) promptRename(id, current string) {
	a.openPrompt("Rename session", "Enter a title for this session.", current, func(v string) {
		title := strings.TrimSpace(v)
		if title == "" {
			return
		}
		if err := a.c.Rename(a.root, id, title); err != nil {
			a.noticeErr(err.Error())
			return
		}
		if id == a.m.ID {
			a.mu.Lock()
			a.m.Title = title
			a.mu.Unlock()
		}
		_ = a.list(a.root)
		a.notice("Renamed session")
	})
}

func (a *app) renameCurrent(title string) {
	if err := a.c.Rename(a.root, a.m.ID, title); err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.mu.Lock()
	a.m.Title = title
	a.mu.Unlock()
	_ = a.list(a.root)
	a.notice("Renamed session")
}

func (a *app) promptAddProject() {
	a.openPrompt("Add project folder", "Enter an absolute folder path to register.", a.project, func(v string) {
		path := strings.TrimSpace(v)
		if path == "" {
			return
		}
		projs, err := a.c.AddProject(a.root, path)
		if err != nil {
			a.noticeErr(err.Error())
			return
		}
		a.projects = projs
		a.project = path
		_ = a.list(a.root)
		if len(a.sessions) > 0 {
			_ = a.open(a.root, a.sessions[0].ID)
		} else {
			a.newSession()
		}
		go a.refreshTelemetry()
	})
}

func (a *app) compact() {
	a.mu.Lock()
	id := a.m.ID
	a.mu.Unlock()
	if id == "" {
		a.notice("No active session to compact")
		return
	}
	a.do(func() error { return a.c.Compact(a.root, id) })
}

func (a *app) resendLast() {
	a.mu.Lock()
	id := a.m.ID
	seq := a.m.lastUserSeq()
	a.mu.Unlock()
	if seq == 0 {
		a.noticeErr("No previous message to resend")
		return
	}
	a.do(func() error { return a.c.Resend(a.root, id, seq) })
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
	a.notice(fmt.Sprintf("%s · %s · %s · effort %s · policy %s · ctx %s/%s",
		nonEmpty(m.Mode, "execute"), nonEmpty(m.Agent, "agent"), nonEmpty(m.Model, "no model"),
		nonEmpty(m.Effort, "auto"), nonEmpty(m.Permissions, "ask"), fmtTokens(m.Fill), fmtTokens(m.NCtx)))
}

func (a *app) setEffort(level string) {
	valid := false
	for _, lv := range effortLevels {
		if lv.id == level {
			valid = true
			break
		}
	}
	if !valid {
		a.noticeErr("Effort must be auto, off, low, medium, high or xhigh")
		return
	}
	a.mu.Lock()
	id := a.m.ID
	a.mu.Unlock()
	if id == "" {
		a.notice("Configure an agent with /agent first")
		return
	}
	if err := a.c.SetEffort(a.root, id, level); err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.mu.Lock()
	a.m.Effort = level
	a.mu.Unlock()
	a.notice("Effort set to " + level)
}

func (a *app) cycleEffort() {
	cur := nonEmpty(a.m.Effort, "auto")
	next := effortLevels[0].id
	for i, lv := range effortLevels {
		if lv.id == cur {
			next = effortLevels[(i+1)%len(effortLevels)].id
			break
		}
	}
	a.setEffort(next)
}

func (a *app) setMode(mode string) {
	a.mu.Lock()
	id := a.m.ID
	a.mu.Unlock()
	if id == "" {
		a.notice("Configure an agent with /agent first")
		return
	}
	if err := a.c.SetMode(a.root, id, mode); err != nil {
		a.noticeErr(err.Error())
		return
	}
	a.mu.Lock()
	a.m.Mode = mode
	a.mu.Unlock()
	a.ping()
}

// mouse routes wheel events to whichever pane the pointer hovers over (composer
// when overflowing, drawer when open, otherwise the transcript) and supports
// click-to-cursor, drag selection, double/triple-click and copy-on-select in
// both the composer and the chat transcript.
func (a *app) mouse(k key) {
	inBox := a.m.BoxRows > 0 && k.Y >= a.m.BoxTop && k.Y < a.m.BoxTop+a.m.BoxRows
	btn := k.Btn &^ (4 | 8 | 16)

	// Mouse button release ends any active composer or transcript drag selection.
	if !k.Down {
		a.mu.Lock()
		wasCompSel := a.selecting
		a.selecting = false
		_, _, hasCompRange := a.selRangeLocked()
		if wasCompSel && !hasCompRange {
			a.selAnchor = -1
		}
		wasChatSel := a.chatSelecting
		a.chatSelecting = false
		hasChatRange := a.chatSelLocked() != nil
		if wasChatSel && !hasChatRange {
			a.clearChatSelLocked()
		}
		a.mu.Unlock()
		if wasCompSel && hasCompRange {
			a.copySelectionToClipboard()
		}
		if wasChatSel {
			if hasChatRange {
				a.copyChatSelection()
			} else {
				// Single click without drag preserves card click-to-expand.
				a.expand(k.Y)
			}
		}
		if wasCompSel || wasChatSel {
			a.ping()
		}
		return
	}

	// Button-motion drag (SGR btn 32 = left button held while moving).
	if btn == 32 {
		a.mu.Lock()
		if a.selecting && a.input != "" && !a.drawer.Open {
			a.cursor = a.composerRuneAtLocked(k.X, k.Y)
			a.mu.Unlock()
			a.ping()
			return
		}
		if a.chatSelecting && len(a.m.TransPlain) > 0 {
			relY := (k.Y - 1) - a.m.HeaderRows
			needScroll := 0
			if relY < 0 {
				needScroll = -1
			} else if relY >= a.m.ViewRows {
				needScroll = 1
			}
			tRow, col, ok := a.chatCoordsLocked(k.X, k.Y)
			if ok {
				a.chatSelHeadRow, a.chatSelHeadCol = tRow, col
			}
			a.mu.Unlock()
			if needScroll != 0 {
				a.scroll(needScroll)
				a.mu.Lock()
				if tRow2, col2, ok2 := a.chatCoordsLocked(k.X, k.Y); ok2 {
					a.chatSelHeadRow, a.chatSelHeadCol = tRow2, col2
				}
				a.mu.Unlock()
			}
			a.ping()
			return
		}
		a.mu.Unlock()
		return
	}

	switch btn {
	case 64:
		if inBox && !a.drawer.Open && a.m.InputTotal > a.m.InputVis {
			a.scrollInput(-2)
			return
		}
		a.scroll(-2)
		return
	case 65:
		if inBox && !a.drawer.Open && a.m.InputTotal > a.m.InputVis {
			a.scrollInput(2)
			return
		}
		a.scroll(2)
		return
	}
	if a.m.StripRow > 0 && k.Y == a.m.StripRow {
		a.openDefaultDrawer()
		return
	}
	if btn == 0 && !a.drawer.Open {
		for _, qh := range a.m.QueueHits {
			if k.Y >= qh.Top && k.Y <= qh.Bot && qh.Index >= 0 && qh.Index < len(a.m.Steers) {
				a.openQueueItem(a.m.Steers[qh.Index].ID)
				return
			}
		}
	}
	if inBox && btn == 0 {
		copiedMulti := false
		a.mu.Lock()
		a.clearChatSelLocked()
		if !a.drawer.Open {
			a.editing = true
			textStartX := a.composerLeft() + 3
			localRow := k.Y - (a.m.BoxTop + 1)
			// Ignore clicks on the top/bottom borders or on the ┃ bar when
			// starting a selection; clicking inside text rows starts selection.
			if a.input != "" && localRow >= 0 && localRow < a.m.InputVis && k.X >= textStartX {
				pos := a.composerRuneAtLocked(k.X, k.Y)
				now := time.Now()
				if now.Sub(a.lastClickAt) < 350*time.Millisecond && absInt(pos-a.lastClickPos) <= 1 {
					a.clickCount++
				} else {
					a.clickCount = 1
				}
				a.lastClickAt = now
				a.lastClickPos = pos

				switch a.clickCount {
				case 2:
					lo, hi := wordBoundsAt([]rune(a.input), pos)
					a.selAnchor = lo
					a.cursor = hi
					a.selecting = false
					copiedMulti = lo < hi
				case 3:
					vlines := layoutComposer(a.input, a.composerInner())
					row, _ := cursorInLayout(vlines, pos)
					a.selAnchor = vlines[row].Start
					a.cursor = vlines[row].End
					a.selecting = false
					a.clickCount = 0
					copiedMulti = a.selAnchor < a.cursor
				default:
					a.cursor = pos
					a.selAnchor = pos
					a.selecting = true
				}
				a.inputFollow = true
			} else {
				a.clearSelLocked()
			}
		}
		a.mu.Unlock()
		if copiedMulti {
			a.copySelectionToClipboard()
		}
		a.ping()
		return
	}
	// Click inside the scrollable transcript starts drag selection (or double/
	// triple-click word/line selection); a plain click without drag folds/unfolds
	// cards on release.
	if btn == 0 {
		copiedChat := false
		a.mu.Lock()
		a.clearSelLocked()
		relY := (k.Y - 1) - a.m.HeaderRows
		if relY >= 0 && relY < a.m.ViewRows && len(a.m.TransPlain) > 0 {
			if tRow, col, ok := a.chatCoordsLocked(k.X, k.Y); ok {
				now := time.Now()
				if now.Sub(a.chatLastClickAt) < 350*time.Millisecond && tRow == a.chatLastClickRow && absInt(col-a.chatLastClickCol) <= 1 {
					a.chatClickCount++
				} else {
					a.chatClickCount = 1
				}
				a.chatLastClickAt = now
				a.chatLastClickRow = tRow
				a.chatLastClickCol = col

				switch a.chatClickCount {
				case 2:
					lo, hi := wordBoundsAt([]rune(a.m.TransPlain[tRow]), col)
					a.chatSelAnchorRow, a.chatSelAnchorCol = tRow, lo
					a.chatSelHeadRow, a.chatSelHeadCol = tRow, hi
					a.chatSelecting = false
					copiedChat = lo < hi
				case 3:
					lo, hi := trimContentBounds(a.m.TransPlain[tRow])
					a.chatSelAnchorRow, a.chatSelAnchorCol = tRow, lo
					a.chatSelHeadRow, a.chatSelHeadCol = tRow, hi
					a.chatSelecting = false
					a.chatClickCount = 0
					copiedChat = lo < hi
				default:
					a.chatSelAnchorRow, a.chatSelAnchorCol = tRow, col
					a.chatSelHeadRow, a.chatSelHeadCol = tRow, col
					a.chatSelecting = true
				}
			}
		} else {
			a.clearChatSelLocked()
		}
		a.mu.Unlock()
		if copiedChat {
			a.copyChatSelection()
		}
		a.ping()
	}
}

func absInt(n int) int {
	if n < 0 {
		return -n
	}
	return n
}

// expand folds or unfolds the card drawn on row y.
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

func (a *app) toggleLastExpandable() {
	a.mu.Lock()
	for i := len(a.m.Items) - 1; i >= 0; i-- {
		it := &a.m.Items[i]
		if (it.Kind == itemTool || it.Kind == itemProc) && len(lines(it.Output)) > 8 {
			it.Expanded = !it.Expanded
			break
		}
		if it.Kind == itemReasoning && len(wrap(it.Text, 60)) > 1 {
			it.Expanded = !it.Expanded
			break
		}
	}
	a.mu.Unlock()
	a.ping()
}

func (a *app) togglePlan() {
	a.mu.Lock()
	mode := a.m.Mode
	a.mu.Unlock()
	next := "plan"
	if mode == "plan" {
		next = "execute"
	}
	a.setMode(next)
}

func (a *app) newSession() {
	a.saveCurrentDraft()
	s, err := a.c.NewSession(a.root, a.project)
	if err != nil {
		a.noticeErr(err.Error())
		return
	}
	if err := a.list(a.root); err != nil {
		a.noticeErr(err.Error())
		return
	}
	for i := range a.sessions {
		if a.sessions[i].ID == s.ID {
			a.sessIdx = i
		}
	}
	if err := a.open(a.root, s.ID); err != nil {
		a.noticeErr(err.Error())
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
		a.noticeErr(err.Error())
	}
}
