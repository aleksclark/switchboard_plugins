package main

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
)

// Redirect every request to an ephemeral loopback fixture before any DNS or
// network activity. Preserve Host so the fixture can check the intended origin.
type searchLoopback struct {
	addr      string
	transport http.RoundTripper
}

func (s searchLoopback) RoundTrip(req *http.Request) (*http.Response, error) {
	local := req.Clone(req.Context())
	local.Host = req.URL.Host
	local.URL.Scheme, local.URL.Host = "http", s.addr
	return s.transport.RoundTrip(local)
}

func TestSearchWASM(t *testing.T) {
	wasm, err := os.ReadFile("../../target/wasm32-wasip1/release/search_wasm.wasm")
	if err != nil {
		t.Fatalf("build search WASM first: %v", err)
	}
	var calls atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		body, _ := io.ReadAll(r.Body)
		if strings.Contains(r.RequestURI+string(body), "fixture-") {
			t.Error("credential outside headers")
		}
		brave, tavily, exa := r.Header.Get("X-Subscription-Token"), r.Header.Get("Authorization"), r.Header.Get("x-api-key")
		switch r.Method + " " + r.Host + r.URL.Path {
		case "GET api.search.brave.com/res/v1/web/search":
			if brave != "fixture-brave" || tavily != "" || exa != "" {
				t.Error("wrong Brave authentication")
			}
			switch r.URL.Query().Get("q") {
			case "timeout":
				<-r.Context().Done()
			case "empty":
				io.WriteString(w, `{"web":{"results":[]}}`)
			default:
				http.Error(w, "fixture-brave", http.StatusTooManyRequests)
			}
		case "POST api.tavily.com/search":
			if brave != "" || tavily != "Bearer fixture-tavily" || exa != "" {
				t.Error("wrong Tavily authentication")
			}
			io.WriteString(w, `{"results":[{"title":"First","url":"https://example.org/a","content":"one"}]}`)
		case "POST api.exa.ai/search":
			if brave != "" || tavily != "" || exa != "fixture-exa" {
				t.Error("wrong Exa authentication")
			}
			io.WriteString(w, `{"results":[{"url":"https://example.org/a/#dup"},{"url":"https://example.org/b","highlights":["two"]}]}`)
		default:
			t.Error("unexpected search origin or route")
			w.WriteHeader(http.StatusBadRequest)
		}
	}))
	defer server.Close()
	previous := httpClient
	httpClient = &http.Client{Transport: searchLoopback{server.Listener.Addr().String(), server.Client().Transport}, Timeout: 500 * time.Millisecond}
	defer func() { httpClient = previous }()

	ctx := context.Background()
	rt := wazero.NewRuntime(ctx)
	defer rt.Close(ctx)
	wasi_snapshot_preview1.MustInstantiate(ctx, rt)
	noLogs := func(context.Context, api.Module, uint32, uint32) { t.Error("unexpected guest logging") }
	_, err = rt.NewHostModuleBuilder("env").
		NewFunctionBuilder().WithFunc(hostHTTPRequest).Export("host_http_request").
		NewFunctionBuilder().WithFunc(noLogs).Export("host_log").Instantiate(ctx)
	if err != nil {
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
		Name     string
		Required []string
	}
	var metadata struct {
		Plain []string `json:"plain_text_keys"`
	}
	if callString(ctx, mod, "name") != "search" ||
		json.Unmarshal([]byte(callString(ctx, mod, "tools")), &tools) != nil ||
		len(tools) != 1 || tools[0].Name != "search_web" || !reflect.DeepEqual(tools[0].Required, []string{"query"}) {
		t.Fatal("wrong search discovery")
	}
	if json.Unmarshal([]byte(callString(ctx, mod, "metadata")), &metadata) != nil ||
		!reflect.DeepEqual(metadata.Plain, []string{"provider_order", "max_calls"}) {
		t.Fatal("incorrect secret metadata")
	}
	health := func(want uint64) {
		t.Helper()
		v, err := mod.ExportedFunction("healthy").Call(ctx)
		if err != nil || v[0] != want {
			t.Fatalf("healthy: %v, %v", v, err)
		}
	}
	health(0)
	cfg := `{"brave_api_key":"fixture-brave","tavily_api_key":"fixture-tavily","exa_api_key":"fixture-exa"}`
	if callWithInput(ctx, mod, "configure", []byte(cfg)) != "" {
		t.Fatal("rejected fixture configuration")
	}
	health(1)
	if calls.Load() != 0 {
		t.Fatal("discovery or health spent a request")
	}

	check := func(query string, minimum int, status string, sources []string, attempts int32) {
		t.Helper()
		input, _ := json.Marshal(map[string]any{"tool_name": "search_web", "args": map[string]any{"query": query, "min_results": minimum}})
		calls.Store(0)
		out := callWithInput(ctx, mod, "execute", input)
		if strings.Contains(out, "fixture-") {
			t.Fatal("credential escaped the guest")
		}
		var result struct {
			Data    string
			IsError bool `json:"is_error"`
		}
		var data struct {
			Status   string
			Results  []struct{ Source string }
			Attempts []struct{ Status string }
		}
		if json.Unmarshal([]byte(out), &result) != nil || json.Unmarshal([]byte(result.Data), &data) != nil ||
			result.IsError != (status == "error") || data.Status != status ||
			len(data.Attempts) != int(attempts) || calls.Load() != attempts {
			t.Fatalf("unexpected result or call count: %s (%d calls)", out, calls.Load())
		}
		var got []string
		for _, item := range data.Results {
			got = append(got, item.Source)
		}
		if !reflect.DeepEqual(got, sources) {
			t.Fatalf("sources: %v, want %v", got, sources)
		}
		if query == "timeout" && data.Attempts[0].Status != "transport_error" {
			t.Fatal("host timeout was not classified")
		}
	}
	check("test", 2, "partial", []string{"tavily", "exa"}, 3)
	check("timeout", 1, "partial", []string{"tavily"}, 2)
	reordered := `{"brave_api_key":"fixture-brave","exa_api_key":"fixture-exa","provider_order":"exa,brave"}`
	if callWithInput(ctx, mod, "configure", []byte(reordered)) != "" {
		t.Fatal("custom order rejected")
	}
	check("test", 1, "ok", []string{"exa", "exa"}, 1)
	if callWithInput(ctx, mod, "configure", []byte(`{"brave_api_key":"fixture-brave"}`)) != "" {
		t.Fatal("single-provider config rejected")
	}
	check("empty", 1, "no_results", nil, 1)
	check("test", 1, "error", nil, 1)
	if msg := callWithInput(ctx, mod, "configure", []byte(`{"provider_order":"fixture-brave"}`)); msg == "" || strings.Contains(msg, "fixture-") {
		t.Fatal("unsafe configuration error")
	}
	health(0)
	out := callWithInput(ctx, mod, "execute", []byte(`{"tool_name":"search_web","args":{"query":"test"}}`))
	if !strings.Contains(out, `"is_error":true`) || calls.Load() != 1 {
		t.Fatal("failed reconfiguration retained old key")
	}
}
