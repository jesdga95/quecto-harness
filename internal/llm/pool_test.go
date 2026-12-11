package llm

import "testing"

func TestPoolReusesAClient(t *testing.T) {
	p := NewPool()
	a := p.Get("http://one.example", "k", Protocol("one"))
	b := p.Get("http://one.example", "k", Protocol("one"))
	if a != b {
		t.Fatal("the same address, key and protocol gave two clients")
	}
	if c := p.Get("http://one.example/", "k", Protocol("one")); c != a {
		t.Error("a trailing slash gave a different client")
	}
}

func TestPoolSeparatesAddressesAndKeys(t *testing.T) {
	p := NewPool()
	base := p.Get("http://one.example", "k", Protocol("one"))
	if p.Get("http://two.example", "k", Protocol("one")) == base {
		t.Error("two addresses shared a client")
	}
	if p.Get("http://one.example", "other", Protocol("one")) == base {
		t.Error("two keys shared a client")
	}
	if p.Get("http://one.example", "k", Protocol("two")) == base {
		t.Error("two protocols shared a client, so one address could only be spoken to one way")
	}
}

func TestPoolRetainDrops(t *testing.T) {
	p := NewPool()
	kept := p.Get("http://one.example", "", Protocol("one"))
	p.Get("http://two.example", "", Protocol("one"))
	p.Retain([]string{Key("http://one.example", "", Protocol("one"))})

	p.mu.Lock()
	n := len(p.clients)
	p.mu.Unlock()
	if n != 1 {
		t.Fatalf("clients = %d, want 1", n)
	}
	if p.Get("http://one.example", "", Protocol("one")) != kept {
		t.Error("Retain dropped the client it was told to keep")
	}
}
