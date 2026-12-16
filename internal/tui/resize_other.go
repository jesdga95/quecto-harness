//go:build !unix

package tui

import "time"

// watchResize polls terminal dimensions on platforms without SIGWINCH.
func watchResize() (<-chan struct{}, func()) {
	out := make(chan struct{}, 1)
	done := make(chan struct{})
	go func() {
		lastW, lastH := termSize(80, 24)
		t := time.NewTicker(300 * time.Millisecond)
		defer t.Stop()
		for {
			select {
			case <-done:
				return
			case <-t.C:
				w, h := termSize(lastW, lastH)
				if w != lastW || h != lastH {
					lastW, lastH = w, h
					select {
					case out <- struct{}{}:
					default:
					}
				}
			}
		}
	}()
	return out, func() { close(done) }
}
