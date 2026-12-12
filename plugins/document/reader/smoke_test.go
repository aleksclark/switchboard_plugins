//go:build smoke

package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
)

// Exercise the repository's unmodified WASM host, including its actual HTTP
// import. Only the companion's outbound RoundTripper is replaced. No external
// network, test-only URL bypass, persistent config, or live Switchboard.
func TestDocumentWASM(t *testing.T) {
	dir := t.TempDir()
	host := filepath.Join(dir, "wasm-debug")
	build := exec.CommandContext(t.Context(), "go", "-C", "../../../tools/wasm-debug", "build", "-o", host, ".")
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("build host: %v %s", err, out)
	}
	run := func(args ...string) string {
		t.Helper()
		args = append([]string{"../../../target/wasm32-wasip1/release/document_wasm.wasm"}, args...)
		cmd := exec.CommandContext(t.Context(), host, args...)
		cmd.Env = []string{"HOME=" + dir, "TMPDIR=" + dir, "XDG_CONFIG_HOME=" + dir, "XDG_STATE_HOME=" + dir}
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("host: %v %s", err, out)
		}
		return strings.TrimSpace(string(out))
	}
	if run("name") != "document" || !strings.Contains(run("tools"), `"name":"document_read"`) || !strings.Contains(run("metadata"), `"reader_token"`) {
		t.Fatal("missing plugin discovery")
	}
	token := strings.Repeat("a1", 32)
	pdf := fixturePDF()
	var calls atomic.Int32
	server := httptest.NewServer(handler(token, fakeTransport(func(r *http.Request) *http.Response {
		calls.Add(1)
		if r.URL.Scheme != "https" || r.URL.Host != "docs.example" || r.Method != "GET" || r.Header.Get("Authorization") != "" || r.Header.Get("Cookie") != "" {
			t.Error("unexpected destination or forwarded credentials")
		}
		data, kind, code := pdf, "application/pdf", 200
		switch r.URL.Path {
		case "/reference.pdf":
		case "/note":
			data, kind = []byte("Déjà vu"), "text/plain; charset=utf-8"
		case "/broken":
			data = []byte("%PDF-1.4 broken")
		default:
			data, code = []byte("private-error"), 403
		}
		return &http.Response{StatusCode: code, Header: http.Header{"Content-Type": {kind}}, Body: io.NopCloser(bytes.NewReader(data))}
	})))
	defer server.Close()
	config := fmt.Sprintf(`{"reader_port":%q,"reader_token":%q}`, strings.TrimPrefix(server.URL, "http://127.0.0.1:"), token)
	read := func(args string, wantErr bool) document {
		t.Helper()
		out := run("run", config, "document_read", args)
		var result struct {
			Data    string
			IsError bool `json:"is_error"`
		}
		if json.Unmarshal([]byte(out), &result) != nil || result.IsError != wantErr || strings.Contains(out, token) || strings.Contains(out, "private-") {
			t.Fatalf("unexpected tool result: %s", out)
		}
		t.Log(result.Data)
		var doc document
		if !wantErr && json.Unmarshal([]byte(result.Data), &doc) != nil {
			t.Fatal("invalid document JSON")
		}
		return doc
	}
	doc := read(`{"url":"https://docs.example/reference.pdf?private-query","pages":"2-3","max_chars":"6"}`, false)
	if doc.SourceURL != "https://docs.example/reference.pdf" || doc.PageCount != 3 || len(doc.Pages) != 2 || doc.Pages[0].Page != 2 || doc.Pages[0].Text != "Second" || !doc.Truncated || doc.Pages[1].Status != "ocr_needed" || doc.Status != "partial_ocr_needed" {
		t.Fatal("lost provenance, limit, or scan status")
	}
	scan := read(`{"url":"https://docs.example/reference.pdf","pages":"3"}`, false)
	if scan.Status != "ocr_needed" || scan.SHA256 != doc.SHA256 {
		t.Fatal("image-only page must be a successful OCR hint")
	}
	note := read(`{"url":"https://docs.example/note","max_chars":4}`, false)
	if note.Pages[0].Text != "Déjà" || !note.Truncated {
		t.Fatal("bad UTF-8 truncation")
	}
	read(`{"url":"https://docs.example/broken"}`, true)
	read(`{"url":"https://docs.example/denied"}`, true)
	read(`{"url":"https://127.0.0.1/"}`, true)
	read(`{"url":"file:///tmp/not-allowed"}`, true)
	if calls.Load() != 5 {
		t.Fatalf("outbound requests: %d", calls.Load())
	}
}
