package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"slices"
	"sort"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
)

// Original bytes still travel outside the gateway, not as embedded resources.
var bereaExcluded = []string{"read_original", "export_original"}

type bereaTool struct {
	Name        string
	Description string
	Parameters  map[string]string
	Required    []string
}

type bereaOutput struct {
	Data  string
	Media []struct {
		Data     string
		MIMEType string `json:"mime_type"`
	}
	IsError bool `json:"is_error"`
}

// bereaPlugin is the built berea artifact instantiated through its real
// exports with the wasm-debug host functions.
type bereaPlugin struct {
	t   *testing.T
	ctx context.Context
	mod api.Module
	// secrets must never appear in any guest output.
	secrets []string
}

func loadBerea(t *testing.T, secrets ...string) *bereaPlugin {
	t.Helper()
	wasm, err := os.ReadFile("../../target/wasm32-wasip1/release/berea_wasm.wasm")
	if err != nil {
		t.Fatalf("build berea WASM first: %v", err)
	}
	ctx := context.Background()
	rt := wazero.NewRuntime(ctx)
	t.Cleanup(func() { rt.Close(ctx) })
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
	return &bereaPlugin{t: t, ctx: ctx, mod: mod, secrets: secrets}
}

func (p *bereaPlugin) tools() map[string]bereaTool {
	p.t.Helper()
	raw := callString(p.ctx, p.mod, "tools")
	if len(raw) > 50*1024 {
		p.t.Fatalf("tool definitions exceed gateway budget: %d bytes", len(raw))
	}
	p.t.Logf("plugin tool definitions: %d bytes", len(raw))
	var list []bereaTool
	if err := json.Unmarshal([]byte(raw), &list); err != nil {
		p.t.Fatalf("tools: %v", err)
	}
	tools := make(map[string]bereaTool, len(list))
	for _, tool := range list {
		if !strings.HasPrefix(tool.Name, "berea_") {
			p.t.Errorf("unprefixed tool %q", tool.Name)
		}
		tools[tool.Name] = tool
	}
	return tools
}

func (p *bereaPlugin) configure(baseURL, key string) string {
	creds, _ := json.Marshal(map[string]string{"base_url": baseURL, "api_key": key})
	return callWithInput(p.ctx, p.mod, "configure", creds)
}

func (p *bereaPlugin) healthy() uint64 {
	p.t.Helper()
	v, err := p.mod.ExportedFunction("healthy").Call(p.ctx)
	if err != nil {
		p.t.Fatal(err)
	}
	return v[0]
}

func (p *bereaPlugin) execute(tool string, args map[string]any) bereaOutput {
	p.t.Helper()
	input, _ := json.Marshal(map[string]any{"tool_name": tool, "args": args})
	raw := callWithInput(p.ctx, p.mod, "execute", input)
	for _, secret := range p.secrets {
		if strings.Contains(raw, secret) {
			p.t.Fatalf("%s: secret escaped the guest", tool)
		}
	}
	var out bereaOutput
	if err := json.Unmarshal([]byte(raw), &out); err != nil {
		p.t.Fatalf("%s: bad output: %v", tool, err)
	}
	if len(out.Data) > 50*1024 {
		p.t.Fatalf("%s exceeds gateway data budget: %d bytes", tool, len(out.Data))
	}
	switch tool {
	case "berea_create_download_url", "berea_search_evidence", "berea_inspect_evidence", "berea_list_links", "berea_list_providers":
		p.t.Logf("%s: %d data bytes", tool, len(out.Data))
	}
	return out
}

// object decodes a successful result's data as a JSON object.
func (p *bereaPlugin) object(tool string, args map[string]any) map[string]any {
	p.t.Helper()
	out := p.execute(tool, args)
	if out.IsError {
		p.t.Fatalf("%s: %s", tool, out.Data)
	}
	var data map[string]any
	if err := json.Unmarshal([]byte(out.Data), &data); err != nil {
		p.t.Fatalf("%s: data is not a JSON object: %s", tool, out.Data)
	}
	return data
}

func checkBereaCatalog(t *testing.T, tools map[string]bereaTool) {
	t.Helper()
	if len(tools) < 36 {
		t.Fatalf("wrong discovery: %d tools", len(tools))
	}
	for _, op := range bereaExcluded {
		if _, ok := tools["berea_"+op]; ok {
			t.Errorf("berea_%s exposed", op)
		}
	}
	download := tools["berea_create_download_url"]
	if !slices.Equal(download.Required, []string{"revision_id", "digest", "rendition"}) ||
		!strings.Contains(download.Parameters["rendition"], "exact-original") ||
		!strings.Contains(download.Parameters["digest"], "original_digest") ||
		!strings.Contains(download.Description, "Switchboard history") {
		t.Error("missing or incorrect signed download tool")
	}
	for _, tool := range tools {
		for _, op := range bereaExcluded {
			if strings.Contains(tool.Description, op) {
				t.Errorf("%s description points at excluded %s", tool.Name, op)
			}
		}
	}
	create := tools["berea_create_web_domain"]
	for _, want := range []string{"query?: boolean", "endpoint?: boolean", "kind: html|pdf|image|supplement|xml"} {
		if !strings.Contains(create.Parameters["rules"], want) {
			t.Errorf("create_web_domain rules lack %q: %s", want, create.Parameters["rules"])
		}
	}
	if assets := create.Parameters["asset_rules"]; !strings.Contains(assets, "via: link|redirect|any") || !strings.Contains(assets, "kind: image|supplement") {
		t.Errorf("create_web_domain asset_rules: %q", assets)
	}
	if _, ok := tools["berea_update_web_domain"].Parameters["asset_rules"]; !ok {
		t.Error("update_web_domain lacks asset_rules")
	}
	for _, name := range []string{"berea_create_web_domain", "berea_update_web_domain"} {
		rules := tools[name].Parameters["rules"]
		if !strings.Contains(rules, "xml_profile?: jats-inert-v1|jats-inert-v2") || !strings.Contains(rules, "Exact, query-free XML rules only") ||
			strings.Contains(tools[name].Parameters["asset_rules"], "xml_profile") {
			t.Errorf("%s lacks exact XML-only profile guidance", name)
		}
	}
	submit := tools["berea_submit_import"]
	if !strings.Contains(submit.Parameters["xml_profile"], "jats-inert-v1|jats-inert-v2") ||
		!strings.Contains(submit.Parameters["xml_profile"], "xml_profile_source_id") || slices.Contains(submit.Required, "xml_profile") {
		t.Error("expected optional, separately bound JATS submission")
	}
	if !strings.Contains(tools["berea_discover"].Parameters["form"], "supplement") ||
		!strings.Contains(tools["berea_search_evidence"].Parameters["kind"], "supplement") {
		t.Error("supplement filters missing")
	}
	search := tools["berea_search_evidence"]
	if !strings.Contains(search.Parameters["document_identifier"], "{scheme: doi, value: string}") ||
		!strings.Contains(search.Parameters["kind"], "xml") ||
		!strings.Contains(tools["berea_inspect_evidence"].Description, "blocked_assets") ||
		!strings.Contains(tools["berea_list_links"].Description, "XML") {
		t.Error("structured evidence discovery missing")
	}
	for _, name := range []string{"berea_submit_import", "berea_inspect_web"} {
		if !strings.Contains(tools[name].Description, "must not contain a query string") {
			t.Errorf("%s lacks the query-address warning", name)
		}
	}
	quota := tools["berea_set_acquisition_quota"]
	for _, param := range []string{"provider", "bucket", "limit", "expected_limit"} {
		if _, ok := quota.Parameters[param]; !ok {
			t.Errorf("set_acquisition_quota lacks %s", param)
		}
	}
}

// checkBereaRefusals runs calls that must fail inside the guest without any
// request: excluded operations and query-bearing source addresses. The
// address itself must not be echoed back.
func checkBereaRefusals(t *testing.T, p *bereaPlugin, requests func() int32) {
	t.Helper()
	before := requests()
	for _, c := range []struct {
		tool string
		args map[string]any
		want string
	}{
		{"berea_export_original", map[string]any{"revision_id": "rev_x", "digest": "sha256:x", "rendition": "exact-original"}, "unknown tool"},
		{"berea_read_original", map[string]any{"revision_id": "rev_x"}, "unknown tool"},
		{"berea_submit_import", map[string]any{"mode": "reference", "urls": "https://www.example.gov/data/file.csv?token=secret-q"}, "query-bearing addresses are not accepted"},
		{"berea_submit_import", map[string]any{"mode": "ingest", "urls": []any{"https://www.example.gov/a.csv", "https://www.example.gov/b.csv?x=secret-q"}}, "native /mcp"},
		{"berea_inspect_web", map[string]any{"url": "https://www.example.gov/list?page=secret-q"}, "query-bearing addresses are not accepted"},
	} {
		out := p.execute(c.tool, c.args)
		if !out.IsError || !strings.Contains(out.Data, c.want) || strings.Contains(out.Data, "secret-q") {
			t.Errorf("%s: %+v", c.tool, out)
		}
	}
	if requests() != before {
		t.Error("a refused call reached Berea")
	}
}

// TestBereaWASM drives the built berea artifact's real exports against a
// loopback fixture that speaks Berea's stateless MCP Streamable HTTP dialect
// (SSE responses to a single POST, bearer key, no initialize). Result shapes
// cover the core operations; TestBereaWASMLocalJATS exercises profile selection.
func TestBereaWASM(t *testing.T) {
	const key = "fixture-berea-key"
	const link = "https://berea.example.test/fixture?expires=1&signature=synthetic"
	rev, digest := "rev_"+strings.Repeat("a", 64), "sha256:"+strings.Repeat("b", 64)
	var calls atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls.Add(1)
		body, _ := io.ReadAll(r.Body)
		if strings.Contains(r.RequestURI+string(body), key) {
			t.Error("credential outside the Authorization header")
		}
		if strings.Contains(string(body), "secret-q") {
			t.Error("query-bearing address forwarded")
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
		args := req.Params.Arguments
		want := func(expected string) {
			t.Helper()
			var exp map[string]any
			json.Unmarshal([]byte(expected), &exp)
			got, _ := json.Marshal(args)
			norm, _ := json.Marshal(exp)
			if !bytes.Equal(got, norm) {
				t.Errorf("%s arguments\n got %s\nwant %s", req.Params.Name, got, norm)
			}
		}
		structured := func(v any) any {
			text, _ := json.Marshal(v)
			return map[string]any{"content": []any{map[string]any{"type": "text", "text": string(text)}}, "structuredContent": v}
		}
		decode := func(s string) any {
			var v any
			if err := json.Unmarshal([]byte(s), &v); err != nil {
				t.Fatal(err)
			}
			return v
		}
		var result any
		switch req.Params.Name {
		case "discover":
			if args["form"] == "supplement" {
				want(`{"query":"enrollment","form":"supplement","limit":5}`)
				result = structured(decode(`{"items":[{"item_id":"managed:source:src-sup","corpus":"evidence","source_id":"src-sup","revision_id":"rev-sup","kind":"unknown","form":"supplement","provider":"web","origin":"web","storage":"managed","availability":"available","format":"xlsx","title":"Enrollment table","capabilities":["inspect"],"provenance":{"url":"https://www.example.gov/data/file#query-sha256=ab12","url_sanitized":"https://www.example.gov/data/file","query_digest":"sha256:ab12"}}],"total":1,"coverage":[],"vector_ready":false,"next":[]}`))
				break
			}
			want(`{"query":"nile","limit":3}`)
			result = structured(map[string]any{"items": []any{map[string]any{"revision_id": "rev-1", "title": "The Nile"}}})
		case "create_download_url":
			want(fmt.Sprintf(`{"revision_id":%q,"digest":%q,"rendition":"exact-original"}`, rev, digest))
			result = structured(map[string]any{"url": link, "revision_id": rev, "digest": digest, "ttl_seconds": 3600, "content_type": "image/png"})
		case "preview":
			result = map[string]any{"content": []any{
				map[string]any{"type": "image", "data": "/9j/AAAA", "mimeType": "image/jpeg"},
				map[string]any{"type": "text", "text": `{"citation":{"revision_id":"img"}}`},
			}, "structuredContent": map[string]any{"citation": map[string]any{"revision_id": "img"}}}
		case "resolve":
			result = map[string]any{"isError": true, "content": []any{map[string]any{"type": "text", "text": `{"error":{"code":"not_found","message":"unknown revision"}}`}}}
		case "list_providers":
			want(`{"limit":5}`)
			result = structured(decode(`{"items":[{"id":"web","name":"Approved public web","enabled":true,"ready":true,"state":"ready","kinds":["html","image","supplement"],"configuration":{"approval":"registry","query_identities":{"supported":true,"version":"berea-web-query/1","any_parameters":true,"requires_rule":"query","identity":"source_id","raw_query_public":false},"endpoint_kinds":{"supported":true,"requires_rule":"endpoint"},"supplements":{"supported":true,"kind":"supplement","max_bytes":25165824,"parsed":false,"executable":false,"export":"export_original","selection":"explicit (urls or directory link_positions); never automatic"},"asset_hosts":{"supported":true,"kinds":["image","supplement"],"via":["link","redirect","any"],"max_rules":16,"max_redirects":3}},"quotas":{"web:example.gov":{"maximum":60,"limit":10,"remaining":10},"web:example.net":{"maximum":60,"limit":60,"remaining":60}},"actions":[{"id":"configure_quota","operation":"set_acquisition_quota","surfaces":["http","mcp"],"enabled":true,"writes":true}]}],"total":1}`))
		case "set_acquisition_quota":
			want(`{"provider":"web","bucket":"web:example.gov","limit":5,"expected_limit":10}`)
			result = structured(args)
		case "create_web_domain":
			want(`{"domain":"example.gov","hosts":["www.example.gov"],"rate_limit":10,"rules":[{"url":"https://www.example.gov/data/","kind":"supplement","prefix":true,"query":true,"endpoint":true}],"asset_rules":[{"url":"https://cdn.example.net/files/","kind":"supplement","via":"link","prefix":true}]}`)
			result = structured(decode(`{"domain":"example.gov","hosts":["www.example.gov"],"rules":[{"url":"https://www.example.gov/data/","prefix":true,"kind":"supplement","query":true,"endpoint":true}],"default_rules":false,"asset_rules":[{"url":"https://cdn.example.net/files/","prefix":true,"kind":"supplement","via":"link"}],"rate_limit":10,"max_rate_limit":60,"quota_key":"web:example.gov","quota":{"maximum":60,"limit":10,"remaining":10},"version":3}`))
		case "list_links":
			want(`{"revision_id":"rev-dir","limit":2}`)
			result = structured(decode(`{"revision_id":"rev-dir","items":[{"position":4,"label":"Enrollment (XLSX)","source_id":"src-sup","url":"https://www.example.gov/data/file#query-sha256=ab12","class":"web","kind":"supplement"}],"total":1}`))
		case "submit_import":
			want(`{"mode":"ingest","directory_revision_id":"rev-dir","link_positions":[4]}`)
			result = structured(decode(`{"items":[{"source_id":"src-sup","url":"https://www.example.gov/data/file#query-sha256=ab12","class":"web","kind":"supplement","job_id":"job-1","state":"queued","attempts":0}]}`))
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

	p := loadBerea(t, key)
	if callString(p.ctx, p.mod, "name") != "berea" {
		t.Fatal("wrong name")
	}
	checkBereaCatalog(t, p.tools())
	var metadata struct {
		Credentials []string `json:"credential_keys"`
		Plain       []string `json:"plain_text_keys"`
	}
	if json.Unmarshal([]byte(callString(p.ctx, p.mod, "metadata")), &metadata) != nil ||
		strings.Join(metadata.Credentials, ",") != "base_url,api_key" || strings.Join(metadata.Plain, ",") != "base_url" {
		t.Fatalf("wrong credential metadata: %+v", metadata)
	}

	if p.healthy() != 0 {
		t.Fatal("healthy before configure")
	}
	if out := p.execute("berea_discover", nil); !out.IsError || calls.Load() != 0 {
		t.Fatal("unconfigured plugin sent a request")
	}
	if msg := p.configure("https://berea.example.test/", key); msg != "" {
		t.Fatalf("configure: %s", msg)
	}
	if p.healthy() != 1 || calls.Load() != 0 {
		t.Fatal("discovery, configure or health spent a request")
	}

	manifest := p.object("berea_create_download_url", map[string]any{"revision_id": rev, "digest": digest, "rendition": "exact-original"})
	if manifest["url"] != link || manifest["ttl_seconds"] != float64(3600) || manifest["digest"] != digest || calls.Load() != 1 {
		t.Fatal("signed download manifest not forwarded intact in one call")
	}
	if out := p.execute("berea_discover", map[string]any{"query": "nile", "limit": "3"}); out.IsError || !strings.Contains(out.Data, `"revision_id":"rev-1"`) {
		t.Fatalf("discover: %+v", out)
	}
	if out := p.execute("berea_preview", map[string]any{"revision_id": "img"}); out.IsError || len(out.Media) != 1 ||
		out.Media[0].MIMEType != "image/jpeg" || out.Media[0].Data != "/9j/AAAA" || !strings.Contains(out.Data, "citation") {
		t.Fatalf("preview: %+v", out)
	}
	if out := p.execute("berea_resolve", map[string]any{"revision_id": "missing"}); !out.IsError || !strings.Contains(out.Data, "not_found") {
		t.Fatalf("resolve: %+v", out)
	}

	// Provider capabilities and quotas pass through unchanged.
	providers := p.object("berea_list_providers", map[string]any{"limit": "5"})
	web := providers["items"].([]any)[0].(map[string]any)
	config := web["configuration"].(map[string]any)
	if config["query_identities"].(map[string]any)["version"] != "berea-web-query/1" ||
		config["supplements"].(map[string]any)["parsed"] != false ||
		config["asset_hosts"].(map[string]any)["max_redirects"] != float64(3) ||
		web["quotas"].(map[string]any)["web:example.net"] == nil {
		t.Fatalf("list_providers: %v", web)
	}
	if change := p.object("berea_set_acquisition_quota", map[string]any{"provider": "web", "bucket": "web:example.gov", "limit": "5", "expected_limit": "10"}); change["limit"] != float64(5) {
		t.Fatalf("set_acquisition_quota: %v", change)
	}

	// Query, endpoint and asset-host rules are coerced to Berea's types.
	domain := p.object("berea_create_web_domain", map[string]any{
		"domain":      "example.gov",
		"hosts":       "www.example.gov",
		"rate_limit":  "10",
		"rules":       `[{"url":"https://www.example.gov/data/","kind":"supplement","prefix":"true","query":"true","endpoint":true}]`,
		"asset_rules": []any{map[string]any{"url": "https://cdn.example.net/files/", "kind": "supplement", "via": "link", "prefix": "true"}},
	})
	if domain["quota_key"] != "web:example.gov" || len(domain["asset_rules"].([]any)) != 1 {
		t.Fatalf("create_web_domain: %v", domain)
	}

	// Supplement discovery and explicit selection without any raw query.
	found := p.object("berea_discover", map[string]any{"query": "enrollment", "form": "supplement", "limit": 5})
	if item := found["items"].([]any)[0].(map[string]any); item["form"] != "supplement" || item["source_id"] != "src-sup" {
		t.Fatalf("discover supplements: %v", found)
	}
	links := p.object("berea_list_links", map[string]any{"revision_id": "rev-dir", "limit": "2"})
	position := links["items"].([]any)[0].(map[string]any)["position"]
	jobs := p.object("berea_submit_import", map[string]any{"mode": "ingest", "directory_revision_id": "rev-dir", "link_positions": fmt.Sprint(position)})
	if job := jobs["items"].([]any)[0].(map[string]any); job["kind"] != "supplement" || job["state"] != "queued" {
		t.Fatalf("submit_import: %v", jobs)
	}

	checkBereaRefusals(t, p, calls.Load)

	if msg := p.configure("https://berea.example.test", "wrong-key"); msg != "" {
		t.Fatalf("configure: %s", msg)
	}
	if out := p.execute("berea_discover", map[string]any{}); !out.IsError || !strings.Contains(out.Data, "unauthorized") {
		t.Fatalf("wrong key: %+v", out)
	}
	if msg := callWithInput(p.ctx, p.mod, "configure", []byte(`{"base_url":"ftp://x"}`)); msg == "" {
		t.Fatal("invalid configuration accepted")
	}
	if p.healthy() != 0 {
		t.Fatal("healthy after failed configure")
	}
}

// Only the mint goes through the authenticated plugin. Never print the returned
// manifest, request URL, or a transport error containing it, even on failure.
func checkBereaDownload(t *testing.T, p *bereaPlugin, base, rev string) {
	t.Helper()
	want := []byte("x,y\n" + strings.Repeat("1,2\n", 20000))
	hash := fmt.Sprintf("%x", sha256.Sum256(want))
	args := map[string]any{"revision_id": rev, "digest": "sha256:" + hash, "rendition": "exact-original"}
	out := p.execute("berea_create_download_url", args)
	var m struct {
		URL, Method, SHA256, Digest, Rendition string
		Revision                               string    `json:"revision_id"`
		Issued                                 time.Time `json:"issued_at"`
		Expires                                time.Time `json:"expires_at"`
		TTL                                    int       `json:"ttl_seconds"`
		Bytes                                  int
	}
	if out.IsError || len(out.Media) != 0 || json.Unmarshal([]byte(out.Data), &m) != nil ||
		m.Method != "GET" || m.Revision != rev || m.Digest != args["digest"] || m.SHA256 != hash || m.Bytes != len(want) ||
		m.Rendition != "exact-original" || m.TTL != 3600 || m.Expires.Sub(m.Issued) != time.Hour ||
		!strings.HasPrefix(m.URL, base+"/download/v1/exact-original/"+rev+"/"+hash+"/") {
		t.Fatal("invalid signed download manifest for the seeded supplement")
	}
	client := http.Client{Timeout: 10 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	resp, err := client.Get(m.URL)
	if err != nil {
		t.Fatal("unauthenticated download failed")
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, int64(len(want)+1)))
	if err != nil || resp.StatusCode != http.StatusOK || !bytes.Equal(data, want) || fmt.Sprintf("%x", sha256.Sum256(data)) != m.SHA256 {
		t.Fatal("downloaded bytes or SHA-256 differ from the seeded supplement")
	}
	args["digest"] = "sha256:" + strings.Repeat("0", 64)
	if stale := p.execute("berea_create_download_url", args); !stale.IsError || !strings.Contains(stale.Data, "revision_changed") {
		t.Fatal("Berea did not reject the stale original digest")
	}
}

// Resolve both parser-produced revisions by the same own-work DOI. The printed
// node identifier is an independent filter, not a synonym for the DOI.
func checkBereaDocuments(t *testing.T, p *bereaPlugin) {
	t.Helper()
	const doi = `{"scheme":"doi","value":"https://doi.org/10.9999/REPORT.1"}`
	search := func(filters map[string]any) map[string]any {
		filters["document_identifier"] = doi
		return p.object("berea_search_evidence", filters)
	}
	all := search(map[string]any{"limit": "1"})
	coverage := all["document_identifier_coverage"].(map[string]any)
	if all["total"] != float64(2) || len(all["items"].([]any)) != 1 || coverage["indexed"] != float64(2) ||
		coverage["legacy"] != float64(0) || coverage["unindexed"] != float64(0) {
		t.Fatal("expected two indexed DOI matches with a one-item page")
	}
	for _, kind := range []string{"html", "xml"} {
		filters := map[string]any{"kind": kind}
		if kind == "html" {
			filters["identifier"] = "station"
		}
		page := search(filters)
		if page["total"] != float64(1) {
			t.Fatalf("expected a single %s match", kind)
		}
		hit := page["items"].([]any)[0].(map[string]any)
		match := hit["matched_document_identifier"].(map[string]any)
		wantConflict := kind == "html"
		if match["scheme"] != "doi" || match["value"] != "10.9999/report.1" || len(match["sources"].([]any)) == 0 || (match["conflict"] == true) != wantConflict {
			t.Fatalf("missing DOI provenance or incorrect conflict for %s", kind)
		}
		args := map[string]any{"revision_id": hit["revision_id"]}
		doc := p.object("berea_inspect_evidence", args)
		claims := doc["claims"].([]any)
		if doc["kind"] != kind || doc["revision_id"] != hit["revision_id"] || !slices.ContainsFunc(claims, func(v any) bool {
			c := v.(map[string]any)
			return c["field"] == "doi" && c["scope"] == "document" && c["value"] == match["value"]
		}) {
			t.Fatalf("missing scoped %s claims", kind)
		}
		if kind == "html" {
			asset := doc["blocked_assets"].([]any)[0].(map[string]any)
			if asset["host"] != "assets.example.org" || asset["count"] != float64(1) || asset["reason"] == nil || doc["creator"] != "Field Office" {
				t.Fatal("missing static asset observation or author")
			}
			links := p.object("berea_list_links", args)
			if links["total"] != float64(1) || links["items"].([]any)[0].(map[string]any)["kind"] != "xml" {
				t.Fatal("expected only the approved XML link")
			}
		}
	}
}

// TestBereaWASMLocalBerea drives the built artifact against a real Berea
// started by plugins/berea/scripts/local-berea.sh: a private offline
// instance with a fresh database, a synthetic key and loopback-only
// networking. It is skipped unless that script provides BEREA_LOCAL_URL and
// BEREA_LOCAL_KEY, and refuses anything but a loopback address.
func TestBereaWASMLocalBerea(t *testing.T) {
	base, key := os.Getenv("BEREA_LOCAL_URL"), os.Getenv("BEREA_LOCAL_KEY")
	if base == "" || key == "" {
		t.Skip("run plugins/berea/scripts/local-berea.sh <berea-checkout> <rev> test")
	}
	u, err := url.Parse(base)
	if err != nil || u.Scheme != "http" || net.ParseIP(u.Hostname()) == nil || !net.ParseIP(u.Hostname()).IsLoopback() {
		t.Fatalf("BEREA_LOCAL_URL must be a loopback http://IP:port, got %q", base)
	}

	// The embedded catalog must match the server's full-mode tools/list.
	served := bereaServedTools(t, base, key)
	p := loadBerea(t, key, "hidden-query", "hidden-name", "https://assets.example.org")
	tools := p.tools()
	checkBereaCatalog(t, tools)
	var stale []string
	for name, schema := range served {
		tool, listed := tools["berea_"+name]
		if slices.Contains(bereaExcluded, name) {
			continue
		}
		if !listed {
			stale = append(stale, "missing "+name)
			continue
		}
		for param := range schema {
			if _, ok := tool.Parameters[param]; !ok {
				stale = append(stale, name+"."+param)
			}
		}
		if len(schema) != len(tool.Parameters) {
			stale = append(stale, name+" parameter count")
		}
	}
	if len(tools)+len(bereaExcluded) != len(served) {
		stale = append(stale, fmt.Sprintf("%d plugin tools vs %d served", len(tools), len(served)))
	}
	sort.Strings(stale)
	if len(stale) > 0 {
		t.Fatalf("catalog.json is stale; regenerate with local-berea.sh catalog: %v", stale)
	}

	if msg := p.configure(base, key); msg != "" {
		t.Fatalf("configure: %s", msg)
	}
	var requests atomic.Int32
	previous := httpClient
	httpClient = &http.Client{Transport: countingTransport{&requests, http.DefaultTransport}, Timeout: 30 * time.Second}
	defer func() { httpClient = previous }()

	checkBereaDownload(t, p, base, os.Getenv("BEREA_LOCAL_REVISION"))
	checkBereaDocuments(t, p)

	// Provider metadata: versioned capabilities and the registry's quotas.
	webProvider := func() map[string]any {
		t.Helper()
		page := p.object("berea_list_providers", map[string]any{"limit": "50"})
		for _, item := range page["items"].([]any) {
			if provider := item.(map[string]any); provider["id"] == "web" {
				return provider
			}
		}
		t.Fatalf("no web provider: %v", page)
		return nil
	}
	web := webProvider()
	config := web["configuration"].(map[string]any)
	query := config["query_identities"].(map[string]any)
	supplements := config["supplements"].(map[string]any)
	assets := config["asset_hosts"].(map[string]any)
	if query["version"] != "berea-web-query/1" || query["raw_query_public"] != false || query["requires_rule"] != "query" ||
		supplements["supported"] != true || supplements["parsed"] != false || supplements["executable"] != false ||
		assets["supported"] != true || !slices.Contains(assets["via"].([]any), any("redirect")) ||
		config["endpoint_kinds"].(map[string]any)["requires_rule"] != "endpoint" {
		t.Fatalf("web capabilities: %v", config)
	}
	docs := config["structured_documents"].(map[string]any)
	if docs["xml_requires_rule"] != true || docs["xml_fetches_assets"] != false || docs["claims"] != true || docs["blocked_assets"] != true ||
		!slices.Contains(docs["document_identifier_schemes"].([]any), any("doi")) || !slices.Contains(web["kinds"].([]any), any("xml")) {
		t.Fatal("missing structured document capabilities")
	}
	if !slices.Contains(web["kinds"].([]any), any("supplement")) {
		t.Fatalf("web kinds: %v", web["kinds"])
	}

	// Domain query/endpoint/asset rules through Berea's real registry, with
	// loosely typed arguments coerced by the plugin.
	domain := p.object("berea_create_web_domain", map[string]any{
		"domain":     "example.gov",
		"hosts":      "www.example.gov",
		"rate_limit": "10",
		"rules": `[{"url":"https://www.example.gov/data/","kind":"supplement","prefix":"true","query":"true","endpoint":"true"},` +
			`{"url":"https://www.example.gov/reports/","kind":"html","prefix":true,"query":true}]`,
		"asset_rules": []any{map[string]any{"url": "https://cdn.example.net/files/", "kind": "supplement", "via": "link", "prefix": "true", "query": "true"}},
	})
	rules, _ := domain["rules"].([]any)
	assetRules, _ := domain["asset_rules"].([]any)
	if domain["quota_key"] != "web:example.gov" || domain["rate_limit"] != float64(10) || len(rules) != 2 || len(assetRules) != 1 {
		t.Fatalf("create_web_domain: %v", domain)
	}
	if rule := rules[0].(map[string]any); rule["query"] != true || rule["endpoint"] != true || rule["kind"] != "supplement" {
		t.Fatalf("rule: %v", rule)
	}
	if asset := assetRules[0].(map[string]any); asset["via"] != "link" || asset["query"] != true {
		t.Fatalf("asset rule: %v", asset)
	}
	quotas := webProvider()["quotas"].(map[string]any)
	entry, _ := quotas["web:example.gov"].(map[string]any)
	if entry["limit"] != float64(10) || quotas["web:example.net"] == nil {
		t.Fatalf("quotas after create (entry and asset-host bucket): %v", quotas)
	}

	// Quota forwarding: a write, a stale write and the version bump it causes.
	change := p.object("berea_set_acquisition_quota", map[string]any{"provider": "web", "bucket": "web:example.gov", "limit": "5", "expected_limit": "10"})
	if change["limit"] != float64(5) || change["bucket"] != "web:example.gov" {
		t.Fatalf("set_acquisition_quota: %v", change)
	}
	if out := p.execute("berea_set_acquisition_quota", map[string]any{"provider": "web", "bucket": "web:example.gov", "limit": 6, "expected_limit": 10}); !out.IsError {
		t.Fatalf("stale quota edit accepted: %+v", out)
	}
	if entry := webProvider()["quotas"].(map[string]any)["web:example.gov"].(map[string]any); entry["limit"] != float64(5) {
		t.Fatalf("quota after edit: %v", entry)
	}
	current := p.object("berea_get_web_domain", map[string]any{"domain": "example.gov"})
	if current["rate_limit"] != float64(5) || current["version"].(float64) <= domain["version"].(float64) {
		t.Fatalf("get_web_domain after quota edit: %v", current)
	}
	if out := p.execute("berea_update_web_domain", map[string]any{"domain": "example.gov", "expected_version": domain["version"], "asset_rules": "[]"}); !out.IsError {
		t.Fatalf("stale update accepted: %+v", out)
	}
	updated := p.object("berea_update_web_domain", map[string]any{"domain": "example.gov", "expected_version": fmt.Sprint(current["version"]), "asset_rules": "[]"})
	if len(updated["asset_rules"].([]any)) != 0 || len(updated["rules"].([]any)) != 2 {
		t.Fatalf("update_web_domain: %v", updated)
	}
	if out := p.execute("berea_create_web_domain", map[string]any{"hosts": "www.example.org", "asset_rules": `[{"url":"https://cdn.example.net/","kind":"supplement","via":"link","prefix":true}]`}); !out.IsError {
		t.Fatalf("whole-host asset rule accepted: %+v", out)
	}

	// Supplement discovery filters are accepted by the real validators.
	if found := p.object("berea_discover", map[string]any{"query": "enrollment", "form": "supplement", "limit": "5"}); found["items"] == nil {
		t.Fatalf("discover: %v", found)
	}
	if found := p.object("berea_search_evidence", map[string]any{"query": "enrollment", "kind": "supplement"}); found["items"] == nil {
		t.Fatalf("search_evidence: %v", found)
	}
	// Explicit selection by address, reference mode (records, never fetches).
	jobs := p.object("berea_submit_import", map[string]any{"mode": "reference", "urls": "https://www.example.gov/data/enrollment.xlsx", "include_figures": "false"})
	items, _ := jobs["items"].([]any)
	if len(items) != 1 || items[0].(map[string]any)["kind"] != "supplement" || items[0].(map[string]any)["state"] != "reference" {
		t.Fatalf("submit_import reference: %v", jobs)
	}

	checkBereaRefusals(t, p, requests.Load)

	deleted := p.object("berea_delete_web_domain", map[string]any{"domain": "example.gov", "expected_version": fmt.Sprint(updated["version"])})
	if deleted["deleted"] != true {
		t.Fatalf("delete_web_domain: %v", deleted)
	}
	t.Logf("%d served tools (%d via plugin); web:example.gov limit 10→5; domain versions %v→%v→%v→deleted; job %v; %d plugin requests",
		len(served), len(tools), domain["version"], current["version"], updated["version"], items[0].(map[string]any)["job_id"], requests.Load())

	if msg := p.configure(base, "wrong-"+key[:8]); msg != "" {
		t.Fatalf("configure: %s", msg)
	}
	if out := p.execute("berea_discover", map[string]any{"query": "x"}); !out.IsError || !strings.Contains(out.Data, "unauthorized") {
		t.Fatalf("wrong key: %+v", out)
	}
}

type countingTransport struct {
	n    *atomic.Int32
	next http.RoundTripper
}

func (c countingTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	c.n.Add(1)
	return c.next.RoundTrip(req)
}

// bereaServedTools reads the server's paginated full-mode tools/list and
// returns each tool's input property names.
func bereaServedTools(t *testing.T, base, key string) map[string]map[string]bool {
	t.Helper()
	tools := map[string]map[string]bool{}
	cursor := ""
	for page := 0; page < 50; page++ {
		params := map[string]any{}
		if cursor != "" {
			params["cursor"] = cursor
		}
		body, _ := json.Marshal(map[string]any{"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": params})
		req, _ := http.NewRequest(http.MethodPost, strings.TrimSuffix(base, "/")+"/mcp", bytes.NewReader(body))
		req.Header.Set("Authorization", "Bearer "+key)
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Accept", "application/json, text/event-stream")
		req.Header.Set("MCP-Protocol-Version", "2025-06-18")
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		raw, _ := io.ReadAll(resp.Body)
		resp.Body.Close()
		text := string(raw)
		if !strings.HasPrefix(strings.TrimSpace(text), "{") {
			var data []string
			for _, line := range strings.Split(text, "\n") {
				if rest, ok := strings.CutPrefix(line, "data:"); ok {
					data = append(data, strings.TrimSpace(rest))
				}
			}
			text = strings.Join(data, "\n")
		}
		var msg struct {
			Result struct {
				Tools []struct {
					Name        string `json:"name"`
					InputSchema struct {
						Properties map[string]any `json:"properties"`
					} `json:"inputSchema"`
				} `json:"tools"`
				NextCursor string `json:"nextCursor"`
			} `json:"result"`
		}
		if err := json.Unmarshal([]byte(text), &msg); err != nil {
			t.Fatalf("tools/list: %v: %.200s", err, text)
		}
		for _, tool := range msg.Result.Tools {
			props := map[string]bool{}
			for name := range tool.InputSchema.Properties {
				props[name] = true
			}
			tools[tool.Name] = props
		}
		if cursor = msg.Result.NextCursor; cursor == "" {
			return tools
		}
	}
	t.Fatal("tools/list did not finish")
	return nil
}
