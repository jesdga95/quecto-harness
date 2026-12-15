package tui

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestExtractDroppedPathsHandlesSpacesQuotesAndPlainText(t *testing.T) {
	dir := t.TempDir()
	img := filepath.Join(dir, "my screen shot.png")
	txt := filepath.Join(dir, "notes.txt")
	if err := os.WriteFile(img, []byte("png"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(txt, []byte("hello"), 0o600); err != nil {
		t.Fatal(err)
	}

	// Shell-escaped space (standard macOS Terminal / Ghostty / iTerm drop).
	escaped := strings.ReplaceAll(img, " ", `\ `)
	got := extractDroppedPaths(escaped)
	if len(got) != 1 || got[0] != img {
		t.Fatalf("escaped drop gave %q, want [%q]", got, img)
	}

	// Quoted multi-file drop.
	multi := `"` + img + `" '` + txt + `'`
	got = extractDroppedPaths(multi)
	if len(got) != 2 || got[0] != img || got[1] != txt {
		t.Fatalf("multi drop gave %q", got)
	}

	// Ordinary pasted text must return nil.
	if got := extractDroppedPaths("hello world /not/a/real/file.png"); got != nil {
		t.Fatalf("ordinary text treated as drop: %q", got)
	}
}

func TestDroppedFileCreatesBadgeAndPrunesOnDelete(t *testing.T) {
	dir := t.TempDir()
	img := filepath.Join(dir, "demo.png")
	if err := os.WriteFile(img, []byte("png"), 0o600); err != nil {
		t.Fatal(err)
	}
	a := &app{editing: true}
	a.handle(key{Paste: img})
	if len(a.attachments) != 1 || a.attachments[0].Tag != "[Image 1]" || !a.attachments[0].IsImage {
		t.Fatalf("unexpected attachments: %+v", a.attachments)
	}
	if !strings.Contains(a.input, "[Image 1]") {
		t.Fatalf("input missing badge: %q", a.input)
	}

	// Clearing the composer prunes the attachment cleanly.
	a.handle(key{Name: "ctrl-u"})
	if len(a.attachments) != 0 {
		t.Fatalf("attachment survived clear: %+v", a.attachments)
	}
}

func TestUserCardRendersAttachmentChips(t *testing.T) {
	m := Model{Items: []Item{{
		Kind: itemUser,
		Text: "check [Image 1]",
		Attachments: []Attachment{
			{Path: "/tmp/space.png", Kind: "image"},
			{Path: "/tmp/notes.txt", Kind: "file"},
		},
	}}}
	rows, _ := transcript(m, 60, 0, themes[0])
	plain := strip(strings.Join(rows, "\n"))
	for _, want := range []string{"[Image 1]", "img", "space.png", "file", "notes.txt"} {
		if !strings.Contains(plain, want) {
			t.Fatalf("user card missing %q:\n%s", want, plain)
		}
	}
}
