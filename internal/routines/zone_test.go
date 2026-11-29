package routines

import (
	"archive/zip"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"testing"
	"time"
)

func TestFileZone(t *testing.T) {
	etc := t.TempDir()
	root := filepath.Join(t.TempDir(), "zoneinfo")
	const city = "America/Bogota"
	archive, err := zip.OpenReader(filepath.Join(runtime.GOROOT(), "lib", "time", "zoneinfo.zip"))
	if err != nil {
		t.Fatal(err)
	}
	defer archive.Close()
	data, err := fs.ReadFile(&archive.Reader, city)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.MkdirAll(filepath.Join(root, "America"), 0755); err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(root, city), data, 0600); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(etc, "localtime")
	hint := filepath.Join(etc, "timezone")
	read := fileZone(etc, root)
	check := func(want string, offset int) {
		t.Helper()
		zone, name := read()
		_, seconds := time.Unix(1800000000, 0).In(zone).Zone()
		if displayZone(name) != want || seconds != offset {
			t.Fatalf("Got %s and %d seconds, want %s and %d", name, seconds, want, offset)
		}
	}
	write := func(path string, data []byte) {
		t.Helper()
		if err := os.WriteFile(path, data, 0600); err != nil {
			t.Fatal(err)
		}
	}
	check("UTC", 0)
	write(path, data)
	check("Server local time", -5*3600)
	write(hint, []byte(city+"\n"))
	check(city, -5*3600)
	write(hint, []byte("Asia/Tokyo\n"))
	check("Server local time", -5*3600)
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	check("UTC", 0)
	if err := os.Symlink(filepath.Join(root, city), path); err != nil {
		t.Fatal(err)
	}
	check(city, -5*3600)
}

func TestSystemZoneWithTZ(t *testing.T) {
	for _, name := range []string{"America/Bogota", "Asia/Tokyo", ""} {
		t.Setenv("TZ", name)
		zone, label := systemZone()()
		want := name
		if want == "" {
			want = "UTC"
		}
		if zone.String() != want || label != want {
			t.Fatalf("TZ=%q gave %s (%s)", name, zone, label)
		}
	}
}
