//go:build !(darwin || dragonfly || freebsd || linux || netbsd || openbsd)

package config

const DirectoryLocksSupported = false

func lockDirectoryEntry(dir, name string) (release func(), err error) { return func() {}, nil }
