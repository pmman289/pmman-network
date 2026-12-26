package main

import (
	"context"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"

	"pmmandns/internal/server"
)

func TestBindFailureClosesPartialSet(t *testing.T) {
	l, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	addr := l.Addr().String()
	if _, err := bind([]string{addr}); err == nil {
		t.Fatal("failed TCP bind reported ready")
	}
	p, err := net.ListenPacket("udp4", addr)
	if err != nil {
		t.Fatalf("left partial UDP listener open: %v", err)
	}
	p.Close()
}

func TestReadinessAndShutdown(t *testing.T) {
	ready := filepath.Join(t.TempDir(), "ready")
	done := make(chan error, 1)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go func() { done <- serve(ctx, []string{"127.0.0.1:0"}, &server.Server{}, ready) }()
	deadline := time.Now().Add(3 * time.Second)
	for {
		if _, err := os.Stat(ready); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("no readiness marker")
		}
		time.Sleep(time.Millisecond)
	}
	cancel()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("shutdown timed out")
	}
	if _, err := os.Stat(ready); !os.IsNotExist(err) {
		t.Fatal("readiness marker remained")
	}
}
