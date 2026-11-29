package routines

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"time"
	_ "time/tzdata"
)

func localTime(t *time.Time, zone *time.Location) *time.Time {
	if t == nil {
		return nil
	}
	local := t.In(zone)
	return &local
}

func displayZone(name string) string {
	if strings.HasPrefix(name, "Local (") {
		return "Server local time"
	}
	return name
}

// A running service sees changes to the system zone file without a restart.
// TZ, when supplied at launch, selects the process zone instead.
func systemZone() func() (*time.Location, string) {
	if tz, ok := os.LookupEnv("TZ"); ok {
		tz = strings.TrimPrefix(tz, ":")
		if tz == "" {
			tz = "UTC"
		}
		if loc, err := time.LoadLocation(tz); err == nil {
			return func() (*time.Location, string) { return loc, tz }
		}
		return func() (*time.Location, string) { return time.Local, tz }
	}
	return fileZone("/etc", "/usr/share/zoneinfo")
}

func fileZone(etc, zoneinfo string) func() (*time.Location, string) {
	path := filepath.Join(etc, "localtime")
	hint := filepath.Join(etc, "timezone")
	zone, name := time.UTC, "UTC"
	var previous, previousHint os.FileInfo
	return func() (*time.Location, string) {
		info, err := os.Stat(path)
		if os.IsNotExist(err) {
			zone, name, previous = time.UTC, "UTC", nil
			return zone, name
		}
		if err != nil {
			return zone, name
		}
		hintInfo, _ := os.Stat(hint)
		if sameZoneFile(info, previous) && sameZoneFile(hintInfo, previousHint) {
			return zone, name
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return zone, name
		}
		target, _ := filepath.EvalSymlinks(path)
		_, label, linked := strings.Cut(target, "/zoneinfo/")
		if !linked {
			label = "Local"
			if raw, err := os.ReadFile(hint); err == nil {
				candidate := strings.TrimSpace(string(raw))
				if filepath.IsLocal(candidate) {
					want, err := os.ReadFile(filepath.Join(zoneinfo, candidate))
					if err == nil && bytes.Equal(data, want) {
						label = candidate
					}
				}
			}
		}
		if loc, err := time.LoadLocationFromTZData(label, data); err == nil {
			zone, name, previous, previousHint = loc, label, info, hintInfo
			if label == "Local" {
				name = label + " (" + info.ModTime().UTC().Format(time.RFC3339Nano) + ")"
			}
		}
		return zone, name
	}
}

func sameZoneFile(a, b os.FileInfo) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	return os.SameFile(a, b) && a.ModTime() == b.ModTime() && a.Size() == b.Size()
}

// A routine without a stored zone uses the host calendar.
func calendarLocation(userZone string, fallback *time.Location) (*time.Location, error) {
	if userZone == "" {
		return fallback, nil
	}
	return LoadZone(userZone)
}

// LoadZone accepts a named user calendar independent of the host.
func LoadZone(userZone string) (*time.Location, error) {
	if userZone == "" || userZone == "Local" {
		return nil, invalid("Unknown calendar time zone")
	}
	loc, err := time.LoadLocation(userZone)
	if err != nil {
		return nil, invalid("Unknown calendar time zone")
	}
	return loc, nil
}
