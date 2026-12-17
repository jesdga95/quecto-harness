package tui

import (
	"bytes"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"testing"
	"time"
	"unicode/utf8"
)

func dock(m Model) string {
	var out []string
	for _, b := range dockBlocks(m, 60, themes[0]) {
		out = append(out, b...)
	}
	return strings.Join(out, "\n")
}

func TestDockShowsThePermission(t *testing.T) {
	m := Model{Perm: &Pending{Tool: "bash", Command: "git status", Description: "Show the working tree", Prefix: "git status"}}
	out := dock(m)
	for _, want := range []string{"git status", "Show the working tree", "once", "always", "deny", "Enter answers"} {
		if !strings.Contains(out, want) {
			t.Fatalf("dock lacks %q:\n%s", want, out)
		}
	}
}

func TestDockOffersAllowAlwaysForBashOnly(t *testing.T) {
	write := Model{Perm: &Pending{Tool: "write", Command: "/p/a.go"}}
	if out := dock(write); strings.Contains(out, "always") {
		t.Fatalf("write offered always:\n%s", out)
	}
}

func TestWaitingBorderStaysSteadyWithoutBlinking(t *testing.T) {
	m := Model{Status: "waiting"}
	th := themes[0]
	first := toneFor(m, 0, 0, th)
	for p := 1; p < 30; p++ {
		if got := toneFor(m, p, 0, th); got != first || got != th.Warn {
			t.Fatalf("waiting border flickered at phase %d: %q vs %q", p, got, first)
		}
	}
}

func TestPinnedPermissionCardStaysVisibleWhenScrolledUp(t *testing.T) {
	var lines []string
	for i := 0; i < 40; i++ {
		lines = append(lines, "line "+strconv.Itoa(i))
	}
	m := Model{
		Title:  "Long chat",
		Items:  []Item{{Kind: itemAssistant, Text: strings.Join(lines, "\n")}},
		Perm:   &Pending{ID: "p1", Tool: "bash", Command: "rm -rf /tmp/test", Prefix: "rm"},
		Follow: false,
		Scroll: 0,
	}
	var buf bytes.Buffer
	draw(&buf, &m, 80, 24, true, "", 0, nil, nil, nil, 0, themes[0])
	plain := strip(buf.String())
	if !strings.Contains(plain, "line 0") {
		t.Fatalf("scrolled view lost top line")
	}
	if !strings.Contains(plain, "rm -rf /tmp/test") || !strings.Contains(plain, "once") {
		t.Fatalf("pinned permission card disappeared when scrolled up")
	}
	// Card rows must never contain page-coloured stripes inside the card fill.
	if strings.Contains(buf.String(), themes[0].BgCard+themes[0].Page) {
		t.Fatalf("permission card leaked page background inside its fill")
	}
}

func TestFieldLeavesTheCursorToTheTerminal(t *testing.T) {
	box, row, col := inputBox(Model{}, 40, false, "abc", 0, themes[0], false, 0)
	if strings.Contains(strings.Join(box, "\n"), "▌") {
		t.Fatal("the field draws its own cursor")
	}
	if row != 1 || col != 3 {
		t.Fatalf("cursor lands at %d,%d", row, col)
	}
	var m Model
	m.reset(Snapshot{ID: "s1"})
	var buf bytes.Buffer
	draw(&buf, &m, 40, 14, false, "", 0, nil, nil, nil, 0, themes[0])
	if !strings.Contains(buf.String(), "\x1b[?25h") {
		t.Fatal("draw hides the terminal cursor")
	}
	if !strings.HasPrefix(buf.String(), "\x1b[?2026h\x1b[?25l") {
		t.Fatal("draw does not wrap frame in synchronized output with hidden cursor")
	}
	if !strings.HasSuffix(buf.String(), "\x1b[?2026l") {
		t.Fatal("draw does not close synchronized output")
	}
}

func TestPaletteListsAndMarksTheCursor(t *testing.T) {
	p := palette{
		Title:      "Commands",
		Searchable: true,
		Cursor:     0,
		Items: []command{
			{Category: "Session", Name: "New session"},
			{Category: "System", Name: "Quit"},
		},
	}
	out := strings.Join(paletteFrame(p, 80, 20, themes[0]), "\n")
	for _, want := range []string{"Search commands", "Session", "Quit", "▌", "New session"} {
		if !strings.Contains(out, want) {
			t.Fatalf("palette lacks %q:\n%s", want, out)
		}
	}
}

func TestFieldCapsAndShowsScrollbarOnOverflow(t *testing.T) {
	box, _, _ := inputBox(Model{}, 40, true, strings.Repeat("a", 2000), 0, themes[0], false, 0)
	n := 0
	hasBar := false
	for _, l := range box[1:] {
		plain := strip(l)
		if strings.HasSuffix(plain, "┃") || strings.HasSuffix(plain, "│") {
			hasBar = true
		}
		body := strings.TrimSpace(strings.TrimSuffix(strings.TrimSuffix(strings.TrimPrefix(plain, "┃"), "┃"), "│"))
		if body != "" && strings.Trim(body, "a ") == "" {
			n++
		}
	}
	want := composerMaxVis(48)
	if n != want {
		t.Fatalf("field drew %d rows, want %d", n, want)
	}
	if !hasBar {
		t.Fatal("overflowing composer lacks mini scrollbar")
	}
}

func TestWrapWithCursorMiddleAndMultiline(t *testing.T) {
	rows, row, col := wrapWithCursor("hello\nworld", 2, 20)
	if len(rows) != 2 || row != 1 || col != 2 {
		t.Fatalf("got rows=%q row=%d col=%d", rows, row, col)
	}
	rows, row, col = wrapWithCursor("hello\nworld", 8, 20)
	if len(rows) != 2 || row != 2 || col != 2 {
		t.Fatalf("second line got rows=%q row=%d col=%d", rows, row, col)
	}
}

func TestSpanPaintsTheWholeWidth(t *testing.T) {
	line := span([]string{"code"}, themes[0].BgCode, 20, 0, 2, themes[0].Page)[0]
	if !strings.Contains(line, themes[0].BgCode) {
		t.Fatal("the line has no background")
	}
	if utf8.RuneCountInString(strip(line)) != 20 {
		t.Fatalf("the block is %d wide", utf8.RuneCountInString(strip(line)))
	}
}

func TestThemeFallbackAndCustomJSONTheme(t *testing.T) {
	if themeByName("nope").Name != "quecto" {
		t.Fatal("an unknown theme does not fall back to quecto")
	}
	dir := t.TempDir()
	path, err := exportThemeTemplate(dir, themes[1])
	if err != nil {
		t.Fatalf("export: %v", err)
	}
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("exported file missing: %v", err)
	}
	loaded := loadUserThemes(dir)
	found := false
	for _, th := range loaded {
		if th.Name == "custom-"+themes[1].Name {
			found = true
			break
		}
	}
	if !found {
		t.Fatalf("custom theme not loaded from %s", filepath.Base(path))
	}
}

func TestDrawFillsExactRows(t *testing.T) {
	var m Model
	m.reset(Snapshot{ID: "s1"})
	var buf bytes.Buffer
	draw(&buf, &m, 40, 12, false, "", 0, nil, nil, nil, 0, themes[0])
	if got := strings.Count(buf.String(), ";1H"); got != 12 {
		t.Fatalf("placed %d rows, want 12", got)
	}
}

func TestCardBoxPaintsBothMargins(t *testing.T) {
	m := Model{Perm: &Pending{Tool: "bash", Command: "ls"}}
	box, _, _ := inputBox(m, 40, true, "hi", 0, themes[0], true, boxLeft)
	bg := themes[0].BgCard
	for _, l := range box[:len(box)-2] {
		if !strings.HasPrefix(l, themes[0].Page+strings.Repeat(" ", 2)+bg) {
			t.Fatalf("no card background on the margin: %q", l)
		}
		if !strings.HasSuffix(l, themes[0].Page+"  ") {
			t.Fatalf("no page gap on the right: %q", l)
		}
		if utf8.RuneCountInString(strip(l)) != 40 {
			t.Fatalf("row is %d wide", utf8.RuneCountInString(strip(l)))
		}
	}
}

func TestToolBlockCoversTheWholeRowAndHumanizesBash(t *testing.T) {
	m := Model{Items: []Item{{Kind: itemTool, Name: "bash", Args: `{"command":"ls -la","description":"List files"}`, Output: "a.go"}}}
	bg := themes[0].BgCode
	lines, _ := transcript(m, 50, 0, themes[0])
	found := false
	plain := strip(strings.Join(lines, "\n"))
	if !strings.Contains(plain, "$ ls -la") {
		t.Fatalf("tool header not humanized:\n%s", plain)
	}
	for _, l := range lines {
		if !strings.Contains(l, bg) {
			continue
		}
		found = true
		if utf8.RuneCountInString(strip(l)) != 50 {
			t.Fatalf("row is %d wide", utf8.RuneCountInString(strip(l)))
		}
		if !strings.Contains(l, reset+themes[0].Page+"  ") {
			t.Fatalf("row touches the right edge: %q", l)
		}
	}
	if !found {
		t.Fatal("no block carried a background")
	}
}

func TestMarkdownRendersCodeAndBullets(t *testing.T) {
	md := "# Title\n- item one\n```go\nfmt.Println(1)\n```"
	out := strings.Join(renderMarkdown(md, 60, themes[0]), "\n")
	plain := strip(out)
	for _, want := range []string{"Title", "• item one", "╭─ go", "fmt.Println(1)", "╰─"} {
		if !strings.Contains(plain, want) {
			t.Fatalf("markdown missing %q:\n%s", want, plain)
		}
	}
}

func TestEmptyFrameShowsHeroAndFooterHints(t *testing.T) {
	var b bytes.Buffer
	var m Model
	draw(&b, &m, 80, 24, false, "", 0, nil, nil, nil, 0, themes[0])
	rows := regexp.MustCompile(`\x1b\[\d+;1H`).Split(b.String(), -1)[1:]
	if len(rows) < 24 {
		t.Fatalf("frame has %d rows", len(rows))
	}
	if !strings.Contains(strip(rows[len(rows)-2]), "ctrl+s sessions") {
		t.Fatalf("hints are not one row above the edge: %q", strip(rows[len(rows)-2]))
	}
	full := strip(b.String())
	if !strings.Contains(full, "▀") || !strings.Contains(full, "Q U E C T O") || !strings.Contains(full, "HARNESS") {
		t.Fatalf("empty screen lacks Quecto emblem or wordmark badge")
	}
}

func TestShortRowsTakeThePageColour(t *testing.T) {
	var b bytes.Buffer
	var m Model
	draw(&b, &m, 40, 14, false, "", 0, nil, nil, nil, 0, themes[0])
	if !strings.Contains(b.String(), themes[0].Page) {
		t.Fatal("frame rows carry no page colour")
	}
}

func TestCursorSitsAfterTheTypedText(t *testing.T) {
	var b bytes.Buffer
	var m Model
	draw(&b, &m, 40, 14, false, "abc", 3, nil, nil, nil, 0, themes[0])
	at := regexp.MustCompile(`\x1b\[(\d+);(\d+)H\x1b\[\?25h`).FindStringSubmatch(b.String())
	if at == nil {
		t.Fatal("no cursor placed")
	}
	body := regexp.MustCompile(`\x1b\[` + at[1] + `;1H(.*?)(\x1b\[\d+;1H|$)`).FindStringSubmatch(b.String())
	if body == nil {
		t.Fatal("no row under the cursor")
	}
	row := strip(body[1])
	at2 := strings.Index(row, "abc")
	if at2 < 0 {
		t.Fatalf("no typed text on the cursor row: %q", row)
	}
	want := strconv.Itoa(utf8.RuneCountInString(row[:at2]) + 3 + 1)
	if at[2] != want {
		t.Fatalf("cursor at %s, text ends at %s", at[2], want)
	}
}

func TestBlockIsASquareCard(t *testing.T) {
	m := Model{Items: []Item{{Kind: itemTool, Name: "bash", Args: `{"command":"ls"}`, Output: "a.go"}}}
	bg := themes[0].BgCode
	page := themes[0].Page
	rows := 0
	for _, l := range firstOf(transcript(m, 40, 0, themes[0])) {
		if !strings.Contains(l, bg) {
			continue
		}
		rows++
		if !strings.HasPrefix(l, page+"  "+bg) {
			t.Fatalf("left margin is not page: %q", l)
		}
		if !strings.HasPrefix(strip(l), "  ") {
			t.Fatalf("card starts too far left: %q", strip(l))
		}
		if !strings.HasSuffix(l, page+"  "+reset) {
			t.Fatalf("right margin is not page: %q", l)
		}
		if utf8.RuneCountInString(strip(l)) != 40 {
			t.Fatalf("row is %d wide", utf8.RuneCountInString(strip(l)))
		}
	}
	if rows < 3 {
		t.Fatalf("only %d rows of card", rows)
	}
}

func firstOf(lines []string, _ []int) []string { return lines }

func TestWrapBreaksOnSpaces(t *testing.T) {
	for _, l := range wrap("the quick brown fox jumps over the lazy dog again and again", 20) {
		if utf8.RuneCountInString(l) > 20 {
			t.Fatalf("line is %d wide: %q", utf8.RuneCountInString(l), l)
		}
		if strings.HasPrefix(l, " ") || strings.HasSuffix(l, " ") {
			t.Fatalf("line keeps a stray space: %q", l)
		}
	}
	wide := wrap("abcdefghijklmnopqrstuvwxyz", 10)
	if len(wide) != 3 || wide[0] != "abcdefghij" {
		t.Fatalf("a long word does not hard break: %q", wide)
	}
}

func TestWrapKeepsBlankLines(t *testing.T) {
	if got := wrap("a\n\nb", 10); len(got) != 3 || got[1] != "" {
		t.Fatalf("blank line lost: %q", got)
	}
}

func TestUserCardKeepsEveryLine(t *testing.T) {
	m := Model{Items: []Item{{Kind: itemUser, Text: "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu"}}}
	lines, owner := transcript(m, 40, 0, themes[0])
	text := strip(strings.Join(lines, ""))
	for _, w := range []string{"alpha", "lambda", "mu"} {
		if !strings.Contains(text, w) {
			t.Fatalf("%q is missing from the card", w)
		}
	}
	for _, l := range lines {
		if utf8.RuneCountInString(strip(l)) > 40 {
			t.Fatalf("row overflows: %q", strip(l))
		}
	}
	if owner[1] != 0 {
		t.Fatalf("card rows are not tied to the item: %v", owner)
	}
}

func TestScrollHoldsWhileTextGrows(t *testing.T) {
	var b bytes.Buffer
	m := Model{
		Title:  "test",
		Items:  []Item{{Kind: itemAssistant, Text: "alpha"}, {Kind: itemAssistant, Text: "beta"}},
		Follow: false,
		Scroll: 0,
	}
	first := func() string {
		b.Reset()
		draw(&b, &m, 40, 14, false, "", 0, nil, nil, nil, 0, themes[0])
		rows := regexp.MustCompile(`\x1b\[\d+;1H`).Split(b.String(), -1)[1:]
		// Row 0 & 1 are header bar + rule; row 2 is first transcript line.
		return strip(rows[2])
	}
	before := first()
	m.Items[0].Text = "alpha\nmore\nmore\nmore"
	after := first()
	if !strings.Contains(before, "alpha") || !strings.Contains(after, "alpha") {
		t.Fatalf("top row moved: %q then %q", before, after)
	}
}

func TestOverlayRendersBackdropScrimAndDropShadow(t *testing.T) {
	var b bytes.Buffer
	m := Model{Title: "Demo", Items: []Item{{Kind: itemAssistant, Text: "hello world"}}}
	ov := &overlay{Palette: &palette{Title: "Commands", Items: []command{{Name: "New session"}}}}
	draw(&b, &m, 80, 24, false, "", 0, ov, nil, nil, 0, themes[0])
	out := b.String()
	if !strings.Contains(out, "\x1b[48;2;4;5;8m") {
		t.Fatal("overlay missing dimmed backdrop scrim")
	}
	if !strings.Contains(out, "\x1b[48;2;2;2;4m") {
		t.Fatal("overlay missing drop shadow")
	}
}

func TestSlashPopupRendersDirectlyAboveComposer(t *testing.T) {
	var b bytes.Buffer
	var m Model
	menu := &slashMenuState{Items: filterSlash("/"), Cursor: 0}
	draw(&b, &m, 80, 24, true, "/", 1, nil, menu, nil, 0, themes[0])
	plain := strip(b.String())
	if !strings.Contains(plain, "/agent") || !strings.Contains(plain, "/diff") {
		t.Fatalf("slash popup did not render commands:\n%s", plain)
	}
}

func TestContextIndicatorShowsCompactPercentAndLivesInComposerOnly(t *testing.T) {
	th := themes[0]
	// 80K fill with 100K n_ctx and 0.8 compact_at = 100% of compact trigger!
	m := Model{
		Title:     "Demo",
		Model:     "alpha-12b",
		Fill:      40000,
		NCtx:      100000,
		CompactAt: 0.8,
		Items:     []Item{{Kind: itemAssistant, Text: "hi"}},
	}
	pill := strip(contextPill(m, th, false))
	if pill != "50%  40.0K tok" {
		t.Fatalf("compact-relative pill = %q, want %q", pill, "50%  40.0K tok")
	}
	m.Fill = 80000
	if got := strip(contextPill(m, th, false)); got != "100%  80.0K tok" {
		t.Fatalf("at compact threshold pill = %q, want %q", got, "100%  80.0K tok")
	}
	withoutLimit := strip(contextPill(Model{Fill: 29600, NCtx: 0}, th, false))
	if withoutLimit != "29.6K tok" {
		t.Fatalf("context pill without limit unexpected: %q", withoutLimit)
	}

	// Verify header and footer do NOT duplicate the token count; it lives in composer meta row.
	head := strip(strings.Join(headerBar(m, 100, th), "\n"))
	foot := strip(footer(m, 100, th))
	if strings.Contains(head, "80.0K tok") || strings.Contains(foot, "80.0K tok") {
		t.Fatalf("token count still duplicated in header/footer:\nhead=%q\nfoot=%q", head, foot)
	}
	box, _, _ := inputBox(m, 100, true, "", 0, th, false, boxLeft)
	metaRow := strip(box[len(box)-2])
	if !strings.Contains(metaRow, "100%  80.0K tok") {
		t.Fatalf("composer meta row missing right-aligned context meter: %q", metaRow)
	}
}

func TestComposerTitleAdvertisesBackgroundShellsWhenIdle(t *testing.T) {
	if got := composerTitle(Model{Status: "idle", RunningProcs: 1}); got != "↓ 1 Background shell" {
		t.Fatalf("got %q, want ↓ 1 Background shell", got)
	}
	if got := composerTitle(Model{Status: "idle", RunningProcs: 3}); got != "↓ 3 Background shells" {
		t.Fatalf("got %q, want ↓ 3 Background shells", got)
	}
	if got := composerTitle(Model{Status: "running", RunningProcs: 2}); got != "CODING" {
		t.Fatalf("active turn should keep CODING, got %q", got)
	}
	// Background shell wave must cycle gently without hitting Vivid.
	th := themes[0]
	seen := map[string]bool{}
	for p := 0; p < 200; p += 10 {
		c := toneFor(Model{Status: "idle", RunningProcs: 1}, p, 0, th)
		if c == th.Vivid {
			t.Fatalf("background shell wave hit Vivid at phase %d", p)
		}
		seen[c] = true
	}
	if len(seen) < 2 {
		t.Fatalf("background shell border did not animate gently: %+v", seen)
	}
}

func TestVerbosityHeaderIDGAFAndFramedUserCard(t *testing.T) {
	th := themes[0]
	// Header shows IDGAF for full permissions and distinct verbosity styling.
	lowH := headerBar(Model{Title: "T", Permissions: "full", Verbosity: "low"}, 100, th)[0]
	medH := headerBar(Model{Title: "T", Permissions: "full", Verbosity: "medium"}, 100, th)[0]
	highH := headerBar(Model{Title: "T", Permissions: "full", Verbosity: "high"}, 100, th)[0]
	if !strings.Contains(strip(highH), "IDGAF") || strings.Contains(strip(highH), "FULL AUTO") {
		t.Fatalf("expected IDGAF badge in header: %q", strip(highH))
	}
	if !strings.Contains(lowH, dim+th.Muted+"verbose") {
		t.Fatalf("low verbosity pill wrong: %q", lowH)
	}
	if !strings.Contains(medH, th.Text+"verbose") {
		t.Fatalf("medium verbosity pill wrong: %q", medH)
	}
	if !strings.Contains(highH, bold+th.Red+"verbose") {
		t.Fatalf("high verbosity pill wrong: %q", highH)
	}

	// Low verbosity hides collapsed thoughts; high auto-expands them.
	thought := Item{Kind: itemReasoning, Text: "line 1\nline 2\nline 3"}
	if got := itemLinesVerb(thought, 60, 0, "low", th); len(got) != 0 {
		t.Fatalf("low verbosity did not hide thought: %q", got)
	}
	if got := itemLinesVerb(thought, 60, 0, "high", th); len(got) < 3 {
		t.Fatalf("high verbosity did not auto-expand thought: %q", got)
	}

	// Human user message gets a full 360-degree border; Background process does not.
	m := Model{Items: []Item{
		{Kind: itemUser, Text: "run sleep"},
		{Kind: itemUser, Agent: "Background process", Text: "p-1 exited"},
	}}
	rows, owner := transcript(m, 60, 0, th)
	humanFramed, bgFramed := false, false
	for i, r := range rows {
		pl := strip(r)
		if owner[i] == 0 && strings.Contains(pl, "╭") {
			humanFramed = true
		}
		if owner[i] == 1 && strings.Contains(pl, "╭") {
			bgFramed = true
		}
	}
	if !humanFramed || bgFramed {
		t.Fatalf("card framing wrong: humanFramed=%v bgFramed=%v", humanFramed, bgFramed)
	}
}

func TestMarkdownRendersGFMTablesAndPreservesDiagrams(t *testing.T) {
	md := "| Metric | Value |\n|---|---:|\n| `CPU temp` | **41 C** |\n| Load avg | 13.1 on a long wrapped description |\n\n┌───┐\n│ A │\n└───┘"
	rows := renderMarkdown(md, 48, themes[0])
	plain := strip(strings.Join(rows, "\n"))
	for _, want := range []string{"╭", "┬", "╮", "├", "┼", "┤", "╰", "┴", "╯", "Metric", "CPU temp", "41 C", "┌───┐", "│ A │"} {
		if !strings.Contains(plain, want) {
			t.Fatalf("table/diagram missing %q:\n%s", want, plain)
		}
	}
}

func TestQueuedPromptCardsShowPriorityAndClickOpensActions(t *testing.T) {
	var out bytes.Buffer
	a := &app{
		out:              &out,
		width:            80,
		height:           26,
		theme:            themes[0],
		editing:          true,
		follow:           true,
		inputFollow:      true,
		anchorIdx:        -1,
		histIdx:          -1,
		selAnchor:        -1,
		chatSelAnchorRow: -1,
	}
	a.m.Items = []Item{{Kind: itemAssistant, Text: "working"}}
	a.m.Steers = []Steer{
		{ID: "q1", Text: "first queued prompt"},
		{ID: "q2", Text: "second queued prompt"},
	}
	a.draw()
	plain := strip(out.String())
	for _, want := range []string{"QUEUED #1/2", "first queued prompt", "QUEUED #2/2", "second queued prompt"} {
		if !strings.Contains(plain, want) {
			t.Fatalf("queued card missing %q:\n%s", want, plain)
		}
	}
	if len(a.m.QueueHits) != 2 {
		t.Fatalf("expected 2 QueueHits, got %d", len(a.m.QueueHits))
	}

	// Click card #2 -> opens queue-item modal with Move up (and no Move down).
	a.handle(key{Name: "mouse", Btn: 0, X: 10, Y: a.m.QueueHits[1].Top, Down: true})
	if !a.pick || a.pickKind != "queue-item" || a.editSteerID != "q2" {
		t.Fatalf("clicking card #2 gave pick=%v kind=%q id=%q", a.pick, a.pickKind, a.editSteerID)
	}
	names := map[string]bool{}
	for _, it := range a.queueActionItems() {
		names[it.Name] = true
	}
	if !names["Force send now"] || !names["Edit message"] || !names["Move up in queue"] || names["Move down in queue"] || !names["Delete from queue"] {
		t.Fatalf("unexpected actions for #2 of 2: %+v", names)
	}

	// Open card #1 -> offers Move down (and no Move up).
	a.openQueueItem("q1")
	names = map[string]bool{}
	for _, it := range a.queueActionItems() {
		names[it.Name] = true
	}
	if names["Move up in queue"] || !names["Move down in queue"] {
		t.Fatalf("unexpected actions for #1 of 2: %+v", names)
	}
}

func TestToastAlignsWithCenteredComposer(t *testing.T) {
	var b bytes.Buffer
	m := Model{Notice: "Saved settings"}
	draw(&b, &m, 110, 28, true, "", 0, nil, nil, nil, 0, themes[0])
	rows := regexp.MustCompile(`\x1b\[\d+;1H`).Split(b.String(), -1)[1:]
	noticeCol, boxCol := -1, -1
	for _, r := range rows {
		plain := strip(r)
		if i := strings.Index(plain, "● Saved settings"); i >= 0 {
			noticeCol = utf8.RuneCountInString(plain[:i])
		}
		if i := strings.Index(plain, "┃"); i >= 0 && boxCol < 0 {
			boxCol = utf8.RuneCountInString(plain[:i])
		}
	}
	if noticeCol < 0 || boxCol < 0 || noticeCol != boxCol {
		t.Fatalf("toast column %d does not align with composer column %d", noticeCol, boxCol)
	}
}

func TestToolOutputSanitizesCarriageReturnsAndControlChars(t *testing.T) {
	m := Model{Items: []Item{{
		Kind:   itemTool,
		Name:   "bash",
		Args:   `{"command":"curl -s -D - http://localhost"}`,
		Output: "HTTP/1.1 307 Temporary Redirect\r\nlocation: /en\r\n\x1b[31mred\x1b[0m\r\n",
	}}}
	rows, _ := transcript(m, 60, 0, themes[0])
	joined := strings.Join(rows, "\n")
	if strings.Contains(joined, "\r") {
		t.Fatalf("tool card kept raw carriage return: %q", joined)
	}
	plain := strip(joined)
	if !strings.Contains(plain, "HTTP/1.1 307 Temporary Redirect") || !strings.Contains(plain, "location: /en") {
		t.Fatalf("sanitized tool output missing headers:\n%s", plain)
	}
}

func TestStatusStripShowsTodoContentField(t *testing.T) {
	m := Model{Todos: []Todo{
		{Content: "Step one", Status: "completed"},
		{Content: "Inspect routes", Status: "in_progress"},
		{Content: "Write report", Status: "pending"},
		{Content: "Ship fix", Status: "pending"},
	}}
	got := strip(statusStrip(m, 80, 2, themes[0]))
	if !strings.Contains(got, "[1/4]") || !strings.Contains(got, "Inspect routes") {
		t.Fatalf("statusStrip lost todo content: %q", got)
	}
}

func TestTurnFooterFormattingAndRelativeAge(t *testing.T) {
	now := time.Date(2026, time.January, 10, 12, 0, 0, 0, time.Local)
	if got := fmtRelativeAge(now.Add(-20*time.Second), now); got != "now" {
		t.Fatalf("20s ago = %q, want now", got)
	}
	if got := fmtRelativeAge(now.Add(-2*time.Minute), now); got != "2m" {
		t.Fatalf("2m ago = %q, want 2m", got)
	}
	if got := fmtRelativeAge(now.Add(-3*time.Hour), now); got != "3h" {
		t.Fatalf("3h ago = %q, want 3h", got)
	}
	older := time.Date(2026, time.January, 4, 5, 55, 0, 0, time.Local)
	if got := fmtRelativeAge(older, now); got != "Jan 4 5:55AM" {
		t.Fatalf("days ago = %q, want Jan 4 5:55AM", got)
	}
	if got := fmtDurationMs(89000); got != "1m 29s" {
		t.Fatalf("89000ms = %q, want 1m 29s", got)
	}
	line := strip(renderTurnFooter(TurnFooter{
		Mode:    "execute",
		Model:   "alpha-12b",
		Ms:      89000,
		TokPerS: 160.6,
		At:      now.Add(-10 * time.Second),
	}, now, themes[0]))
	want := "Execute · alpha-12b · 1m 29s · 160.6 tok/s · now"
	if line != want {
		t.Fatalf("turn footer = %q, want %q", line, want)
	}
}
