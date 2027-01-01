// Compiled alongside Berea's cmd/berea integration fixtures only in the
// disposable git archive. Give the WASM test a real queue and job worker.
package main

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"git.clark.team/aleksclark/berea/internal/acquire/publicweb"
)

func TestSwitchboardJATS(t *testing.T) {
	if os.Getenv("BEREA_TEST_DATABASE_URL") == "" {
		t.Fatal("missing disposable database")
	}
	ctx, cancel := context.WithTimeout(t.Context(), time.Minute)
	defer cancel()
	publisher, requests := publicweb.SyntheticJATSPublisher()
	addr, stop := startAssetService(t, ctx, publisher)
	defer stop()
	cmd := exec.CommandContext(ctx, filepath.Join(os.Getenv("WORK"), "wasm-debug.test"), "-test.run=^TestBereaWASMLocalJATS$", "-test.v")
	cmd.Dir = filepath.Join(os.Getenv("REPO"), "tools/wasm-debug")
	cmd.Env = []string{"BEREA_JATS_ADDR=" + addr, "BEREA_JATS_KEY=" + unifiedKey}
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	if err := cmd.Run(); err != nil {
		t.Fatal(err)
	}
	if n := requests(); n != 2 {
		t.Fatalf("expected one strict and one profiled request, got %d", n)
	}
}
