// Package routines owns the local calendar and its execution history.
package routines

import (
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"
)

type schedule struct {
	once                              time.Time
	interval                          time.Duration
	minute, hour, day, month, weekday field
}

type field struct {
	bits         uint64
	unrestricted bool
}

func (f field) has(n int) bool { return f.bits&(1<<n) != 0 }

func parseSchedule(s string) (schedule, error) {
	switch s {
	case "@hourly":
		s = "0 * * * *"
	case "@daily":
		s = "0 0 * * *"
	}
	parts := strings.Fields(s)
	if len(parts) == 2 && parts[0] == "@once" {
		at, err := time.Parse("2006-01-02T15:04", parts[1])
		if err != nil || at.IsZero() || at.Year() < 1 || at.Format("2006-01-02T15:04") != parts[1] {
			return schedule{}, errors.New("Enter a local date and time after @once")
		}
		return schedule{once: at}, nil
	}
	if len(parts) == 2 && parts[0] == "@every" {
		d, err := time.ParseDuration(parts[1])
		if err != nil || d < time.Minute || d%time.Minute != 0 {
			return schedule{}, errors.New("Use a whole number of minutes after @every")
		}
		return schedule{interval: d}, nil
	}
	if len(parts) != 5 {
		return schedule{}, errors.New("Enter five cron fields or use @once, @hourly, @daily or @every")
	}
	var spec schedule
	for i, v := range []struct {
		f         *field
		low, high int
		name      string
	}{
		{&spec.minute, 0, 59, "minute"},
		{&spec.hour, 0, 23, "hour"},
		{&spec.day, 1, 31, "day"},
		{&spec.month, 1, 12, "month"},
		{&spec.weekday, 0, 7, "weekday"},
	} {
		f, err := parseField(parts[i], v.low, v.high)
		if err != nil {
			return schedule{}, fmt.Errorf("Invalid %s field: %w", v.name, err)
		}
		*v.f = f
	}
	if spec.weekday.has(7) {
		spec.weekday.bits |= 1
	}
	spec.weekday.unrestricted = spec.weekday.bits&127 == 127
	return spec, nil
}

func number(s string) (int, error) {
	if s == "" || strings.Trim(s, "0123456789") != "" {
		return 0, errors.New("expected a number")
	}
	return strconv.Atoi(s)
}

func parseField(s string, low, high int) (field, error) {
	var f field
	for _, piece := range strings.Split(s, ",") {
		span, by, stepped := strings.Cut(piece, "/")
		step := 1
		if stepped {
			n, err := number(by)
			if err != nil || n < 1 || n > high-low+1 {
				return field{}, errors.New("step is outside the field range")
			}
			step = n
		}
		a, b := low, high
		if span != "*" {
			left, right, ranged := strings.Cut(span, "-")
			var err error
			a, err = number(left)
			if err != nil {
				return field{}, err
			}
			if ranged {
				b, err = number(right)
				if err != nil {
					return field{}, err
				}
			} else if !stepped {
				b = a
			}
		}
		if a < low || b > high || a > b {
			return field{}, fmt.Errorf("expected values from %d to %d", low, high)
		}
		for n := a; n <= b; n += step {
			f.bits |= 1 << n
		}
	}
	mask := (uint64(1)<<(high+1) - 1) &^ (uint64(1)<<low - 1)
	f.unrestricted = f.bits == mask
	return f, nil
}

func (s schedule) matchesDate(t time.Time) bool {
	if !s.month.has(int(t.Month())) {
		return false
	}
	dom, dow := s.day.has(t.Day()), s.weekday.has(int(t.Weekday()))
	if s.day.unrestricted || s.weekday.unrestricted {
		return dom && dow
	}
	return dom || dow
}

// civil picks the first occurrence of a repeated minute and omits a missing one.
func civil(date time.Time, h, m int, zone *time.Location, offsets [3]int) (time.Time, bool) {
	wall := time.Date(date.Year(), date.Month(), date.Day(), h, m, 0, 0, time.UTC)
	var first time.Time
	for i, off := range offsets {
		if i > 0 && off == offsets[i-1] {
			continue
		}
		t := wall.Add(-time.Duration(off) * time.Second).In(zone)
		if t.Day() == date.Day() && t.Month() == date.Month() && t.Hour() == h && t.Minute() == m && (first.IsZero() || t.Before(first)) {
			first = t
		}
	}
	return first, !first.IsZero()
}

func zoneOffsets(date time.Time, zone *time.Location) [3]int {
	var offsets [3]int
	for i := range offsets {
		_, offsets[i] = date.AddDate(0, 0, i-1).In(zone).Zone()
	}
	return offsets
}

// scheduledTime also resolves a past one-time date for explicit confirmation.
func (s schedule) scheduledTime(now, anchor time.Time, zone *time.Location) (time.Time, error) {
	if !s.once.IsZero() {
		at, ok := civil(s.once, s.once.Hour(), s.once.Minute(), zone, zoneOffsets(s.once, zone))
		if !ok {
			return time.Time{}, invalid("This local time does not exist in the calendar time zone")
		}
		return at, nil
	}
	at := s.next(now, anchor, zone)
	if at.IsZero() {
		return at, invalid("The schedule has no possible date")
	}
	return at, nil
}

// occurrence searches civil dates. A Gregorian cycle includes every weekday
// and leap-year combination. The backwards search includes its bound.
func (s schedule) occurrence(bound time.Time, zone *time.Location, forward bool) time.Time {
	local := bound.In(zone)
	date := time.Date(local.Year(), local.Month(), local.Day(), 12, 0, 0, 0, time.UTC)
	delta := 1
	if !forward {
		delta = -1
	}
	limit := date.AddDate(400*delta, 0, 0)
	for firstDay := true; !date.Equal(limit); date = date.AddDate(0, 0, delta) {
		if s.matchesDate(date) {
			offsets := zoneOffsets(date, zone)
			hour := 0
			if !forward {
				hour = 23
			}
			if firstDay && offsets[0] == offsets[2] {
				hour = local.Hour()
			}
			for ; hour >= 0 && hour < 24; hour += delta {
				if !s.hour.has(hour) {
					continue
				}
				minute := 0
				if !forward {
					minute = 59
				}
				for ; minute >= 0 && minute < 60; minute += delta {
					if !s.minute.has(minute) {
						continue
					}
					t, ok := civil(date, hour, minute, zone, offsets)
					if ok && ((forward && t.After(bound)) || (!forward && !t.After(bound))) {
						return t
					}
				}
			}
		}
		firstDay = false
	}
	return time.Time{}
}

func (s schedule) next(after, anchor time.Time, zone *time.Location) time.Time {
	if s.interval == 0 {
		return s.occurrence(after, zone, true)
	}
	if after.Before(anchor) {
		return anchor
	}
	return after.Add(s.interval - after.Sub(anchor)%s.interval)
}

func (s schedule) latest(at, anchor time.Time, zone *time.Location) time.Time {
	if s.interval == 0 {
		return s.occurrence(at, zone, false)
	}
	return at.Add(-(at.Sub(anchor) % s.interval))
}

// label describes the schedule shown at confirmation and returned after creation.
func (s schedule) label(expression string) string {
	if !s.once.IsZero() {
		return "Once on " + s.once.Format("2006-01-02 at 15:04")
	}
	if s.interval > 0 {
		hours := int(s.interval / time.Hour)
		minutes := int(s.interval % time.Hour / time.Minute)
		var parts []string
		if hours > 0 {
			parts = append(parts, countedUnit(hours, "hour"))
		}
		if minutes > 0 {
			parts = append(parts, countedUnit(minutes, "minute"))
		}
		if len(parts) == 1 && strings.HasPrefix(parts[0], "1 ") {
			return "Every " + parts[0][2:]
		}
		return "Every " + strings.Join(parts, " ")
	}
	cron := strings.Fields(expression)
	switch expression {
	case "@hourly":
		return "Every hour"
	case "@daily":
		return "Daily at 00:00"
	}
	minute, mErr := number(cron[0])
	hour, hErr := number(cron[1])
	if cron[2] == "*" && cron[3] == "*" && cron[4] == "*" {
		if cron[1] == "*" {
			if step := uniformStep(cron[0], 60); step > 0 {
				return "Every " + quantity(step, "minute")
			}
		}
		if step := uniformStep(cron[1], 24); mErr == nil && step > 0 {
			label := "Every " + quantity(step, "hour")
			if minute != 0 {
				label += fmt.Sprintf(" at :%02d", minute)
			}
			return label
		}
	}
	if mErr == nil && hErr == nil {
		at := fmt.Sprintf(" at %02d:%02d", hour, minute)
		day, dayErr := number(cron[2])
		month, monthErr := number(cron[3])
		if cron[4] == "*" && dayErr == nil {
			if monthErr == nil {
				return fmt.Sprintf("Every year on %.3s %d%s", time.Month(month).String(), day, at)
			}
			if cron[3] == "*" {
				return fmt.Sprintf("Monthly on day %d%s", day, at)
			}
		}
		if cron[2] == "*" && cron[3] == "*" {
			switch cron[4] {
			case "*":
				return "Daily" + at
			case "1-5", "1,2,3,4,5":
				return "Weekdays" + at
			}
			if day, err := number(cron[4]); err == nil {
				return "Every " + time.Weekday(day%7).String() + at
			}
		}
	}
	return "Custom cron: " + expression
}

func uniformStep(field string, period int) int {
	if field == "*" {
		return 1
	}
	value, ok := strings.CutPrefix(field, "*/")
	n, err := number(value)
	if ok && err == nil && n > 0 && period%n == 0 {
		return n
	}
	return 0
}

func quantity(n int, unit string) string {
	if n == 1 {
		return unit
	}
	return fmt.Sprintf("%d %ss", n, unit)
}

func countedUnit(n int, unit string) string {
	if n == 1 {
		return "1 " + unit
	}
	return quantity(n, unit)
}
