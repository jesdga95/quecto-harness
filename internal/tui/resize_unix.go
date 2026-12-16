//go:build unix

package tui

import (
	"os"
	"os/signal"
	"syscall"
)

// watchResize emits on the returned channel whenever the terminal window
// changes size. The caller invokes stop to release the signal subscription.
func watchResize() (<-chan struct{}, func()) {
	sig := make(chan os.Signal, 1)
	out := make(chan struct{}, 1)
	done := make(chan struct{})
	signal.Notify(sig, syscall.SIGWINCH)
	go func() {
		for {
			select {
			case <-done:
				return
			case <-sig:
				select {
				case out <- struct{}{}:
				default:
				}
			}
		}
	}()
	return out, func() {
		signal.Stop(sig)
		close(done)
	}
}
