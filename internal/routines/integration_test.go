package routines

import (
	"context"
	"sync/atomic"
	"testing"
	"time"
)

func TestCalendarObservesClockChangesWhileServing(t *testing.T) {
	r := newRig(t)
	var clock atomic.Int64
	start := instant("2026-01-01T09:59:59.900Z")
	clock.Store(start.UnixNano())
	observed := make(chan time.Time, 32)
	r.now = func() time.Time {
		at := time.Unix(0, clock.Load()).UTC()
		select {
		case observed <- at:
		default:
		}
		return at
	}
	r.add(t, "Hourly", "@hourly", "/project")
	<-r.wake
	for len(observed) > 0 {
		<-observed
	}

	ctx, cancel := context.WithCancel(context.Background())
	r.ctx = ctx
	stopped := make(chan struct{})
	go func() {
		defer close(stopped)
		r.Serve()
	}()
	t.Cleanup(func() {
		cancel()
		<-stopped
	})
	awaitRead := func(want time.Time) {
		t.Helper()
		deadline := time.NewTimer(4 * time.Second)
		defer deadline.Stop()
		for {
			select {
			case at := <-observed:
				if at.Equal(want) {
					// The timer must finish reconciling this reading before the clock moves again.
					r.Snapshot()
					return
				}
			case <-deadline.C:
				t.Fatalf("Calendar did not observe %s", want)
			}
		}
	}
	awaitRead(start)
	forward := instant("2026-01-01T12:04:00Z")
	clock.Store(forward.UnixNano())
	awaitRead(forward)

	backward := instant("2026-01-01T08:00:00Z")
	clock.Store(backward.UnixNano())
	awaitRead(backward)
	clock.Store(forward.UnixNano())
	awaitRead(forward)
	snapshot := r.Snapshot()
	var admitted []Run
	for _, run := range snapshot.Runs {
		if run.Status != "skipped" {
			admitted = append(admitted, run)
		}
	}
	if len(admitted) != 1 || admitted[0].Trigger != "recovered" ||
		!admitted[0].ScheduledAt.Equal(instant("2026-01-01T12:00:00Z")) {
		t.Fatalf("Unexpected admissions after clock changes: %+v", snapshot.Runs)
	}
	if next := snapshot.Routines[0].Next; next == nil || !next.Equal(instant("2026-01-01T13:00:00Z")) {
		t.Fatalf("Unexpected next occurrence: %v", next)
	}
}
