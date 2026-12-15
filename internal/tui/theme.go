package tui

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
)

// Theme is one colour set. BgCode, BgThink, BgUser, BgCard and BgModal separate
// distinct regions from the base page surface.
type Theme struct {
	Name     string
	Desc     string
	Edge     string
	Teal     string
	Vivid    string
	Mid      string
	Muted    string
	Warn     string
	Red      string
	Ok       string
	Accent   string
	Text     string
	Subtle   string
	Page     string
	BgCode   string
	BgThink  string
	BgUser   string
	BgCard   string
	BgModal  string
	BgSelect string
	// Raw keeps hex values so a theme can be exported as a JSON template.
	Raw map[string]string
}

func fgRGB(r, g, b int) string {
	return fmt.Sprintf("\x1b[38;2;%d;%d;%dm", r, g, b)
}

func bgRGB(r, g, b int) string {
	return fmt.Sprintf("\x1b[48;2;%d;%d;%dm", r, g, b)
}

func parseHex(s string) (int, int, int, bool) {
	s = strings.TrimPrefix(strings.TrimSpace(s), "#")
	if len(s) != 6 {
		return 0, 0, 0, false
	}
	r, err1 := strconv.ParseInt(s[0:2], 16, 32)
	g, err2 := strconv.ParseInt(s[2:4], 16, 32)
	b, err3 := strconv.ParseInt(s[4:6], 16, 32)
	if err1 != nil || err2 != nil || err3 != nil {
		return 0, 0, 0, false
	}
	return int(r), int(g), int(b), true
}

func hexFG(s string) string {
	if r, g, b, ok := parseHex(s); ok {
		return fgRGB(r, g, b)
	}
	return ""
}

func hexBG(s string) string {
	if r, g, b, ok := parseHex(s); ok {
		return bgRGB(r, g, b)
	}
	return ""
}

func makeTheme(name, desc string, c map[string]string) Theme {
	return Theme{
		Name:     name,
		Desc:     desc,
		Edge:     hexFG(c["edge"]),
		Teal:     hexFG(c["teal"]),
		Vivid:    hexFG(c["vivid"]),
		Mid:      hexFG(c["mid"]),
		Muted:    hexFG(c["muted"]),
		Warn:     hexFG(c["warn"]),
		Red:      hexFG(c["red"]),
		Ok:       hexFG(c["ok"]),
		Accent:   hexFG(c["accent"]),
		Text:     hexFG(c["text"]),
		Subtle:   hexFG(c["subtle"]),
		Page:     hexBG(c["page"]),
		BgCode:   hexBG(c["bg_code"]),
		BgThink:  hexBG(c["bg_think"]),
		BgUser:   hexBG(c["bg_user"]),
		BgCard:   hexBG(c["bg_card"]),
		BgModal:  hexBG(c["bg_modal"]),
		BgSelect: hexBG(c["bg_select"]),
		Raw:      c,
	}
}

var builtinThemes = []Theme{
	makeTheme("quecto", "Official Quecto dark slate, brand teal and operator gold", map[string]string{
		"edge": "#2dd4bf", "teal": "#0d9488", "vivid": "#5eead4",
		"mid": "#14b8a6", "muted": "#2e3b50", "warn": "#fcd34d",
		"red": "#f87171", "ok": "#48b878", "accent": "#2dd4bf",
		"text": "#f1f5f9", "subtle": "#94a3b8",
		"page": "#0b1120", "bg_code": "#121c22", "bg_think": "#11192b",
		"bg_user": "#103033", "bg_card": "#172235", "bg_modal": "#141d2e",
		"bg_select": "#10403c",
	}),
	makeTheme("basalt", "Warm obsidian charcoal and volcanic sand", map[string]string{
		"edge": "#d7ba8a", "teal": "#b5b083", "vivid": "#f5c542",
		"mid": "#d4a64a", "muted": "#7d6856", "warn": "#f59e0b",
		"red": "#e06c75", "ok": "#98c379", "accent": "#d7ba8a",
		"text": "#e6e1d6", "subtle": "#8a8275",
		"page": "#0a0a0a", "bg_code": "#151514", "bg_think": "#111110",
		"bg_user": "#1b1a18", "bg_card": "#191816", "bg_modal": "#161514",
		"bg_select": "#2a2620",
	}),
	makeTheme("cyberdeck", "Deep midnight navy, electric cyan and phosphor amber", map[string]string{
		"edge": "#38bdf8", "teal": "#22d3ee", "vivid": "#7dd3fc",
		"mid": "#0ea5e9", "muted": "#475569", "warn": "#f59e0b",
		"red": "#f43f5e", "ok": "#34d399", "accent": "#38bdf8",
		"text": "#e2e8f0", "subtle": "#64748b",
		"page": "#080c14", "bg_code": "#0e1523", "bg_think": "#0b111d",
		"bg_user": "#121c2e", "bg_card": "#111a2b", "bg_modal": "#0f172a",
		"bg_select": "#1e293b",
	}),
	makeTheme("ghost", "OLED stealth black with bone white and emerald", map[string]string{
		"edge": "#4ade80", "teal": "#22c55e", "vivid": "#86efac",
		"mid": "#16a34a", "muted": "#3f4f46", "warn": "#facc15",
		"red": "#f87171", "ok": "#4ade80", "accent": "#34d399",
		"text": "#e8ece9", "subtle": "#6e7a73",
		"page": "#050607", "bg_code": "#0e1112", "bg_think": "#0a0c0d",
		"bg_user": "#121716", "bg_card": "#111615", "bg_modal": "#0d1110",
		"bg_select": "#18261f",
	}),
	makeTheme("amber-crt", "Vintage phosphor P3 amber workstation", map[string]string{
		"edge": "#ffb000", "teal": "#e59400", "vivid": "#ffd166",
		"mid": "#cc7a00", "muted": "#6e4b1f", "warn": "#ffbe0b",
		"red": "#ff595e", "ok": "#c7d44e", "accent": "#ffa600",
		"text": "#f5deb3", "subtle": "#8c6d46",
		"page": "#0b0804", "bg_code": "#171108", "bg_think": "#120d06",
		"bg_user": "#1e160a", "bg_card": "#1b1409", "bg_modal": "#161007",
		"bg_select": "#2e210d",
	}),
	makeTheme("tokyo-night", "Deep indigo dusk with cobalt blue and violet", map[string]string{
		"edge": "#7aa2f7", "teal": "#73daca", "vivid": "#bb9af7",
		"mid": "#7dcfff", "muted": "#565f89", "warn": "#e0af68",
		"red": "#f7768e", "ok": "#9ece6a", "accent": "#7aa2f7",
		"text": "#c0caf5", "subtle": "#6c749c",
		"page": "#10131d", "bg_code": "#181d2c", "bg_think": "#141825",
		"bg_user": "#1d2336", "bg_card": "#1b2030", "bg_modal": "#161b29",
		"bg_select": "#28304a",
	}),
	makeTheme("synth-slate", "Dark plum slate with laser magenta and sky", map[string]string{
		"edge": "#e879f9", "teal": "#38bdf8", "vivid": "#f0abfc",
		"mid": "#c084fc", "muted": "#5b4d6e", "warn": "#fbbf24",
		"red": "#fb7185", "ok": "#4ade80", "accent": "#e879f9",
		"text": "#ede9fe", "subtle": "#8b7da1",
		"page": "#0d0a14", "bg_code": "#171224", "bg_think": "#130f1e",
		"bg_user": "#1e172e", "bg_card": "#1c162b", "bg_modal": "#161122",
		"bg_select": "#2c2042",
	}),
	makeTheme("catppuccin", "Catppuccin Mocha dark surface with pastel accents", map[string]string{
		"edge": "#89b4fa", "teal": "#94e2d5", "vivid": "#cba6f7",
		"mid": "#74c7ec", "muted": "#585b70", "warn": "#f9e2af",
		"red": "#f38ba8", "ok": "#a6e3a1", "accent": "#cba6f7",
		"text": "#cdd6f4", "subtle": "#7f849c",
		"page": "#11111b", "bg_code": "#181825", "bg_think": "#141420",
		"bg_user": "#1e1e2e", "bg_card": "#1d1d2c", "bg_modal": "#181825",
		"bg_select": "#313244",
	}),
}

// themes is the active theme list, starting with built-ins and extended by
// any custom JSON files discovered in ~/.quecto-harness/themes.
var themes = append([]Theme(nil), builtinThemes...)

func themeByName(name string) Theme {
	for _, t := range themes {
		if t.Name == name {
			return t
		}
	}
	return themes[0]
}

// themeFileJSON is the community-editable JSON format stored under
// ~/.quecto-harness/themes/<name>.json. Missing fields inherit from basalt.
type themeFileJSON struct {
	Name     string `json:"name"`
	Desc     string `json:"description,omitempty"`
	Edge     string `json:"edge"`
	Teal     string `json:"teal"`
	Vivid    string `json:"vivid"`
	Mid      string `json:"mid"`
	Muted    string `json:"muted"`
	Warn     string `json:"warn"`
	Red      string `json:"red"`
	Ok       string `json:"ok"`
	Accent   string `json:"accent"`
	Text     string `json:"text"`
	Subtle   string `json:"subtle"`
	Page     string `json:"page"`
	BgCode   string `json:"bg_code"`
	BgThink  string `json:"bg_think"`
	BgUser   string `json:"bg_user"`
	BgCard   string `json:"bg_card"`
	BgModal  string `json:"bg_modal"`
	BgSelect string `json:"bg_select"`
}

// loadUserThemes scans dir for *.json theme files and appends valid ones
// after the built-in themes. A custom theme with the same name overrides it.
func loadUserThemes(dir string) []Theme {
	out := append([]Theme(nil), builtinThemes...)
	if dir == "" {
		return out
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return out
	}
	sort.Slice(entries, func(i, j int) bool { return entries[i].Name() < entries[j].Name() })
	for _, e := range entries {
		if e.IsDir() || !strings.HasSuffix(e.Name(), ".json") {
			continue
		}
		raw, err := os.ReadFile(filepath.Join(dir, e.Name()))
		if err != nil {
			continue
		}
		th, ok := parseThemeJSON(raw, strings.TrimSuffix(e.Name(), ".json"))
		if !ok {
			continue
		}
		replaced := false
		for i := range out {
			if out[i].Name == th.Name {
				out[i] = th
				replaced = true
				break
			}
		}
		if !replaced {
			out = append(out, th)
		}
	}
	return out
}

func parseThemeJSON(raw []byte, fallbackName string) (Theme, bool) {
	var f themeFileJSON
	if err := json.Unmarshal(raw, &f); err != nil {
		return Theme{}, false
	}
	name := strings.TrimSpace(f.Name)
	if name == "" {
		name = fallbackName
	}
	if name == "" {
		return Theme{}, false
	}
	merged := map[string]string{}
	for k, v := range builtinThemes[0].Raw {
		merged[k] = v
	}
	apply := func(k, v string) {
		if _, _, _, ok := parseHex(v); ok {
			merged[k] = v
		}
	}
	apply("edge", f.Edge)
	apply("teal", f.Teal)
	apply("vivid", f.Vivid)
	apply("mid", f.Mid)
	apply("muted", f.Muted)
	apply("warn", f.Warn)
	apply("red", f.Red)
	apply("ok", f.Ok)
	apply("accent", f.Accent)
	apply("text", f.Text)
	apply("subtle", f.Subtle)
	apply("page", f.Page)
	apply("bg_code", f.BgCode)
	apply("bg_think", f.BgThink)
	apply("bg_user", f.BgUser)
	apply("bg_card", f.BgCard)
	apply("bg_modal", f.BgModal)
	apply("bg_select", f.BgSelect)
	desc := strings.TrimSpace(f.Desc)
	if desc == "" {
		desc = "Custom theme"
	}
	return makeTheme(name, desc, merged), true
}

// exportThemeTemplate writes a ready-to-edit JSON theme file in dir.
func exportThemeTemplate(dir string, th Theme) (string, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return "", err
	}
	name := "custom-" + th.Name
	path := filepath.Join(dir, name+".json")
	c := th.Raw
	if c == nil {
		c = builtinThemes[0].Raw
	}
	doc := themeFileJSON{
		Name: name, Desc: "Custom theme based on " + th.Name,
		Edge: c["edge"], Teal: c["teal"], Vivid: c["vivid"], Mid: c["mid"],
		Muted: c["muted"], Warn: c["warn"], Red: c["red"], Ok: c["ok"],
		Accent: c["accent"], Text: c["text"], Subtle: c["subtle"],
		Page: c["page"], BgCode: c["bg_code"], BgThink: c["bg_think"],
		BgUser: c["bg_user"], BgCard: c["bg_card"], BgModal: c["bg_modal"],
		BgSelect: c["bg_select"],
	}
	raw, err := json.MarshalIndent(doc, "", "  ")
	if err != nil {
		return "", err
	}
	if err := os.WriteFile(path, append(raw, '\n'), 0o600); err != nil {
		return "", err
	}
	return path, nil
}

// quectoLogoPixels is the 16x14 pixel grid of the official Quecto { } squircle
// icon rendered with half-block cells (2 vertical pixels per terminal row).
var quectoLogoPixels = []string{
	"..LLLLLLLLLLLL..",
	".LTTTTTTTTTTTTL.",
	"TTTTHHHTTHHHTTTT",
	"TTTHGGTTTTGGHTTT",
	"TTTGGTTTTTTGGTTT",
	"TTTGGTTTTTTGGTTT",
	"TTGGTTTTTTTTGGTT",
	"TTGGTTTTTTTTGGTT",
	"TTTGGTTTTTTGGTTT",
	"TTTGGTTTTTTGGTTT",
	"TTTGGGTTTTGGGTTT",
	"TTTTGGGTTGGGTTTT",
	".DTTTTTTTTTTTTD.",
	"..DDDDDDDDDDDD..",
}

// renderQuectoLogo paints the official { } squircle emblem using Unicode
// upper half-blocks so each terminal row holds two vertical pixels.
func renderQuectoLogo(th Theme) []string {
	pageHex := "#0b1120"
	if th.Raw != nil && th.Raw["page"] != "" {
		pageHex = th.Raw["page"]
	}
	// Use the authentic brand teal & gold palette on the default quecto theme,
	// and adapt harmoniously to each theme's accents elsewhere.
	plate := "#0d9488"
	plateHi := "#17bba9"
	plateLo := "#0b7268"
	brace := "#fcd34d"
	braceHi := "#fee9a0"
	if th.Name != "quecto" && th.Raw != nil {
		if v := th.Raw["bg_select"]; v != "" {
			plate = v
		}
		if v := th.Raw["teal"]; v != "" {
			plateHi = v
		}
		if v := th.Raw["bg_card"]; v != "" {
			plateLo = v
		}
		if v := th.Raw["warn"]; v != "" {
			brace = v
		}
		if v := th.Raw["vivid"]; v != "" {
			braceHi = v
		}
	}
	colorFor := func(ch byte) (fg, bg string) {
		switch ch {
		case 'T':
			return hexFG(plate), hexBG(plate)
		case 'L':
			return hexFG(plateHi), hexBG(plateHi)
		case 'D':
			return hexFG(plateLo), hexBG(plateLo)
		case 'G':
			return hexFG(brace), hexBG(brace)
		case 'H':
			return hexFG(braceHi), hexBG(braceHi)
		default:
			return hexFG(pageHex), th.Page
		}
	}
	rows := make([]string, 0, len(quectoLogoPixels)/2)
	for y := 0; y+1 < len(quectoLogoPixels); y += 2 {
		top := quectoLogoPixels[y]
		bot := quectoLogoPixels[y+1]
		var b strings.Builder
		for x := 0; x < len(top) && x < len(bot); x++ {
			if top[x] == '.' && bot[x] == '.' {
				b.WriteString(th.Page + " ")
				continue
			}
			tfg, _ := colorFor(top[x])
			_, bbg := colorFor(bot[x])
			b.WriteString(tfg + bbg + "▀")
		}
		b.WriteString(reset)
		rows = append(rows, b.String())
	}
	return rows
}

// loadBanner reads a custom ASCII art banner from ~/.quecto-harness/tui-banner.txt
// when present. Empty return tells heroBlock to render the official { } emblem.
func loadBanner(home string) []string {
	if home == "" {
		return nil
	}
	raw, err := os.ReadFile(filepath.Join(home, "tui-banner.txt"))
	if err != nil {
		return nil
	}
	text := strings.TrimRight(strings.ReplaceAll(string(raw), "\r\n", "\n"), "\n")
	if strings.TrimSpace(text) == "" {
		return nil
	}
	rows := strings.Split(text, "\n")
	if len(rows) > 12 {
		rows = rows[:12]
	}
	return rows
}

// styleBanner paints custom ASCII art from tui-banner.txt using theme tones.
func styleBanner(rows []string, th Theme) []string {
	out := make([]string, len(rows))
	for i, r := range rows {
		var b strings.Builder
		for _, ch := range r {
			switch ch {
			case '█':
				b.WriteString(th.Text + bold + string(ch) + reset)
			case '▀', '▄', '▌', '▐', '▓', '▒', '░':
				b.WriteString(th.Edge + string(ch) + reset)
			default:
				b.WriteString(th.Teal + string(ch) + reset)
			}
		}
		out[i] = b.String()
	}
	return out
}
