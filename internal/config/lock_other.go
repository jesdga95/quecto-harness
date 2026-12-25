//go:build !(darwin || dragonfly || freebsd || linux || netbsd || openbsd || windows)

package config

func lockDirectoryEntry(dir, name string) (release func(), err error) { return func() {}, nil }
