package main

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
)

// TestBereaWASM drives the built berea artifact's real exports against a
// loopback fixture that speaks Berea's stateless MCP Streamable HTTP dialect
// (SSE responses to a single POST, bearer key, no initialize).
func TestBereaWASM(t *testing.T) {
	wasm, err := os.ReadFile("../../target/wasm32-wasip1/release/berea_wasm.wasm")
	if err != nil {
		t.Fatalf("build berea WASM first: %v", err)
	}
	const key = "fixture-berea-key"
	var calls atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		body, _ := io.ReadAll(r.Body)
		if strings.Contains(r.RequestURI+string(body), key) {
			t.Error("credential outside the Authorization header")
		}
		if r.Method != http.MethodPost || r.Host != "berea.example.test" || r.URL.Path != "/mcp" || r.URL.RawQuery != "" {
			t.Errorf("unexpected request %s %s%s", r.Method, r.Host, r.RequestURI)
		}
		if r.Header.Get("Authorization") != "Bearer "+key {
			w.Header().Set("WWW-Authenticate", "Bearer")
			http.Error(w, "unauthorized", http.StatusUnauthorized)
			return
		}
		if r.Header.Get("MCP-Protocol-Version") != "2025-06-18" || !strings.Contains(r.Header.Get("Accept"), "text/event-stream") {
			t.Error("missing MCP transport headers")
		}
		var req struct {
			ID     int    `json:"id"`
			Method string `json:"method"`
			Params struct {
				Name      string         `json:"name"`
				Arguments map[string]any `json:"arguments"`
			} `json:"params"`
		}
		if err := json.Unmarshal(body, &req); err != nil || req.Method != "tools/call" {
			t.Errorf("bad JSON-RPC body: %s", body)
		}
		var result any
		switch req.Params.Name {
		case "discover":
			if req.Params.Arguments["limit"] != float64(3) || req.Params.Arguments["query"] != "nile" {
				t.Errorf("arguments not coerced: %v", req.Params.Arguments)
			}
			structured := map[string]any{"items": []any{map[string]any{"revision_id": "rev-1", "title": "The Nile"}}}
			text, _ := json.Marshal(structured)
			result = map[string]any{"content": []any{map[string]any{"type": "text", "text": string(text)}}, "structuredContent": structured}
		case "preview":
			result = map[string]any{"content": []any{
				map[string]any{"type": "image", "data": "/9j/AAAA", "mimeType": "image/jpeg"},
				map[string]any{"type": "text", "text": `{"citation":{"revision_id":"img"}}`},
			}, "structuredContent": map[string]any{"citation": map[string]any{"revision_id": "img"}}}
		case "resolve":
			result = map[string]any{"isError": true, "content": []any{map[string]any{"type": "text", "text": `{"error":{"code":"not_found","message":"unknown revision"}}`}}}
		default:
			t.Errorf("unexpected tool %q", req.Params.Name)
		}
		msg, _ := json.Marshal(map[string]any{"jsonrpc": "2.0", "id": req.ID, "result": result})
		w.Header().Set("Content-Type", "text/event-stream")
		fmt.Fprintf(w, "event: message\ndata: %s\n\n", msg)
	}))
	defer server.Close()
	previous := httpClient
	httpClient = &http.Client{Transport: searchLoopback{server.Listener.Addr().String(), server.Client().Transport}, Timeout: 2 * time.Second}
	defer func() { httpClient = previous }()

	ctx := context.Background()
	rt := wazero.NewRuntime(ctx)
	defer rt.Close(ctx)
	wasi_snapshot_preview1.MustInstantiate(ctx, rt)
	if _, err := rt.NewHostModuleBuilder("env").
		NewFunctionBuilder().WithFunc(hostHTTPRequest).Export("host_http_request").
		NewFunctionBuilder().WithFunc(hostLog).Export("host_log").Instantiate(ctx); err != nil {
		t.Fatal(err)
	}
	mod, err := rt.InstantiateWithConfig(ctx, wasm, wazero.NewModuleConfig().WithStartFunctions())
	if err != nil {
		t.Fatal(err)
	}
	if init := mod.ExportedFunction("_initialize"); init != nil {
		if _, err := init.Call(ctx); err != nil {
			t.Fatal(err)
		}
	}

	var tools []struct {
		Name        string
		Description string
		Parameters  map[string]string
	}
	if callString(ctx, mod, "name") != "berea" || json.Unmarshal([]byte(callString(ctx, mod, "tools")), &tools) != nil || len(tools) < 36 {
		t.Fatalf("wrong discovery: %d tools", len(tools))
	}
	for _, tool := range tools {
		if !strings.HasPrefix(tool.Name, "berea_") {
			t.Errorf("unprefixed tool %q", tool.Name)
		}
	}
	var metadata struct {
		Credentials []string `json:"credential_keys"`
		Plain       []string `json:"plain_text_keys"`
	}
	if json.Unmarshal([]byte(callString(ctx, mod, "metadata")), &metadata) != nil ||
		strings.Join(metadata.Credentials, ",") != "base_url,api_key" || strings.Join(metadata.Plain, ",") != "base_url" {
		t.Fatalf("wrong credential metadata: %+v", metadata)
	}

	health := func(want uint64) {
		t.Helper()
		v, err := mod.ExportedFunction("healthy").Call(ctx)
		if err != nil || v[0] != want {
			t.Fatalf("healthy: %v, %v", v, err)
		}
	}
	type output struct {
		Data  string
		Media []struct {
			Data     string
			MIMEType string `json:"mime_type"`
		}
		IsError bool `json:"is_error"`
	}
	execute := func(tool string, args map[string]any) output {
		t.Helper()
		input, _ := json.Marshal(map[string]any{"tool_name": tool, "args": args})
		raw := callWithInput(ctx, mod, "execute", input)
		if strings.Contains(raw, key) {
			t.Fatal("credential escaped the guest")
		}
		var out output
		if err := json.Unmarshal([]byte(raw), &out); err != nil {
			t.Fatalf("bad output %s: %v", raw, err)
		}
		return out
	}

	health(0)
	if out := execute("berea_discover", nil); !out.IsError || calls.Load() != 0 {
		t.Fatal("unconfigured plugin sent a request")
	}
	if msg := callWithInput(ctx, mod, "configure", []byte(`{"base_url":"https://berea.example.test/","api_key":"`+key+`"}`)); msg != "" {
		t.Fatalf("configure: %s", msg)
	}
	health(1)
	if calls.Load() != 0 {
		t.Fatal("discovery, configure or health spent a request")
	}

	if out := execute("berea_discover", map[string]any{"query": "nile", "limit": "3"}); out.IsError || !strings.Contains(out.Data, `"revision_id":"rev-1"`) {
		t.Fatalf("discover: %+v", out)
	}
	if out := execute("berea_preview", map[string]any{"revision_id": "img"}); out.IsError || len(out.Media) != 1 ||
		out.Media[0].MIMEType != "image/jpeg" || out.Media[0].Data != "/9j/AAAA" || !strings.Contains(out.Data, "citation") {
		t.Fatalf("preview: %+v", out)
	}
	if out := execute("berea_resolve", map[string]any{"revision_id": "missing"}); !out.IsError || !strings.Contains(out.Data, "not_found") {
		t.Fatalf("resolve: %+v", out)
	}

	if msg := callWithInput(ctx, mod, "configure", []byte(`{"base_url":"https://berea.example.test","api_key":"wrong-key"}`)); msg != "" {
		t.Fatalf("configure: %s", msg)
	}
	if out := execute("berea_discover", map[string]any{}); !out.IsError || !strings.Contains(out.Data, "unauthorized") {
		t.Fatalf("wrong key: %+v", out)
	}
	if msg := callWithInput(ctx, mod, "configure", []byte(`{"base_url":"ftp://x"}`)); msg == "" {
		t.Fatal("invalid configuration accepted")
	}
	health(0)
}
