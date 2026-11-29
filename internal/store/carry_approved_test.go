package store

import (
	"os"
	"path/filepath"
	"testing"
)

func TestApprovedCopyLeavesNewFilesInScratch(t *testing.T) {
	for _, name := range []string{"empty", "one"} {
		t.Run(name, func(t *testing.T) {
			from, err := os.OpenRoot(t.TempDir())
			if err != nil {
				t.Fatal(err)
			}
			defer from.Close()
			to, err := os.OpenRoot(t.TempDir())
			if err != nil {
				t.Fatal(err)
			}
			defer to.Close()
			if name == "one" {
				if err := from.WriteFile("notes", []byte("notes"), 0600); err != nil {
					t.Fatal(err)
				}
			}
			files, err := FilesToCarry(from, to)
			if err != nil {
				t.Fatal(err)
			}
			if err := from.WriteFile("later", []byte("later"), 0600); err != nil {
				t.Fatal(err)
			}
			c, err := CarryApproved(from, to, filepath.Join(t.TempDir(), "copy"), files)
			if err != nil || c.Held != 1 || c.Copied != len(files) || c.Complete() {
				t.Fatalf("Copy = %+v, %v", c, err)
			}
			if _, err := to.Stat("later"); !os.IsNotExist(err) {
				t.Fatalf("Unapproved destination = %v", err)
			}
		})
	}
}
