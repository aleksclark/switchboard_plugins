package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"strings"
	"testing"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/api"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
)

// Exercise the actual guest ABI, with a scripted host import instead of a network
// client. There is no path to a live service even if a request URL is wrong.
func TestEbayWASM(t *testing.T) {
	wasm, err := os.ReadFile("../../target/wasm32-wasip1/release/ebay_wasm.wasm")
	if err != nil {
		t.Fatalf("build the eBay WASM artifact before this test: %v", err)
	}
	ctx := context.Background()
	runtime := wazero.NewRuntime(ctx)
	defer runtime.Close(ctx)
	wasi_snapshot_preview1.MustInstantiate(ctx, runtime)

	const config = `{"client_id":"fixture-app","client_secret":"fixture-secret","marketplace":"ebay_ca"}`
	const oauthURL = "https://api.ebay.com/identity/v1/oauth2/token"
	const browseURL = "https://api.ebay.com/buy/browse/v1"
	basic := base64.StdEncoding.EncodeToString([]byte("fixture-app:fixture-secret"))
	type exchange struct {
		url, site string
		status    int
		body      string
	}
	var pending []exchange
	var bearer string
	var authCalls, browseCalls int
	fakeHTTP := func(ctx context.Context, mod api.Module, packed uint64) uint64 {
		ptr, size := unpack(packed)
		data, ok := mod.Memory().Read(ptr, size)
		var req httpRequest
		if !ok || json.Unmarshal(data, &req) != nil || len(pending) == 0 {
			t.Fatal("invalid or unexpected host HTTP request")
		}
		want := pending[0]
		pending = pending[1:]
		if req.URL != want.url {
			t.Fatal("wrong endpoint, query, or encoding")
		}
		if req.URL == oauthURL {
			authCalls++
			form, err := url.ParseQuery(req.Body)
			if req.Method != "POST" || req.Headers["Authorization"] != "Basic "+basic ||
				req.Headers["Content-Type"] != "application/x-www-form-urlencoded" ||
				err != nil || len(form) != 2 || form.Get("grant_type") != "client_credentials" ||
				form.Get("scope") != "https://api.ebay.com/oauth/api_scope" {
				t.Fatal("incorrect application OAuth request")
			}
			if want.status == 200 && want.body == "" {
				bearer = fmt.Sprintf("fixture-token-%d", authCalls)
				want.body = fmt.Sprintf(`{"access_token":%q,"expires_in":7200,"token_type":"Application Access Token"}`, bearer)
			}
		} else {
			browseCalls++
			if req.Method != "GET" || req.Body != "" || bearer == "" ||
				req.Headers["Authorization"] != "Bearer "+bearer || req.Headers["X-EBAY-C-MARKETPLACE-ID"] != want.site {
				t.Fatal("incorrect Browse method, authorization, or marketplace")
			}
			if want.site == "EBAY_CA" && req.Headers["Accept-Language"] != "en-CA" {
				t.Fatal("missing Canadian locale")
			}
		}
		response, _ := json.Marshal(httpResponse{Status: want.status, Body: want.body, Headers: map[string]string{"Date": "Thu, 01 Jan 2026 00:00:00 GMT"}})
		return pack(writeGuest(ctx, mod, response))
	}
	_, err = runtime.NewHostModuleBuilder("env").
		NewFunctionBuilder().WithFunc(fakeHTTP).Export("host_http_request").Instantiate(ctx)
	if err != nil {
		t.Fatal(err)
	}
	clock := int64(1704067200) // 2024, deliberately behind the provider's Date
	module, err := runtime.InstantiateWithConfig(ctx, wasm, wazero.NewModuleConfig().WithStartFunctions().
		WithWalltime(func() (int64, int32) { return clock, 0 }, 1000))
	if err != nil {
		t.Fatal(err)
	}
	if init := module.ExportedFunction("_initialize"); init != nil {
		if _, err = init.Call(ctx); err != nil {
			t.Fatal(err)
		}
	}
	if callString(ctx, module, "name") != "ebay" {
		t.Fatal("plugin name")
	}
	var metadata struct {
		Keys  []string `json:"credential_keys"`
		Plain []string `json:"plain_text_keys"`
	}
	if err := json.Unmarshal([]byte(callString(ctx, module, "metadata")), &metadata); err != nil ||
		strings.Join(metadata.Keys, ",") != "client_id,client_secret,marketplace" || strings.Join(metadata.Plain, ",") != "marketplace" {
		t.Fatal("credential metadata")
	}
	var tools []struct {
		Name     string
		Required []string
	}
	if err := json.Unmarshal([]byte(callString(ctx, module, "tools")), &tools); err != nil || len(tools) != 2 ||
		tools[0].Name != "ebay_search" || strings.Join(tools[0].Required, ",") != "query" ||
		tools[1].Name != "ebay_get_listing" || strings.Join(tools[1].Required, ",") != "item_id" {
		t.Fatal("tool discovery")
	}
	checkHealth := func(want uint64) {
		t.Helper()
		got, err := module.ExportedFunction("healthy").Call(ctx)
		if err != nil || got[0] != want {
			t.Fatal("incorrect health")
		}
	}
	checkHealth(0)
	configure := func() {
		t.Helper()
		if callWithInput(ctx, module, "configure", []byte(config)) != "" {
			t.Fatal("configuration rejected")
		}
		checkHealth(1)
	}
	configure()
	run := func(name, args, wantError string, calls ...exchange) string {
		t.Helper()
		pending = calls
		input := fmt.Sprintf(`{"tool_name":%q,"args":%s}`, name, args)
		output := callWithInput(ctx, module, "execute", []byte(input))
		if len(pending) != 0 {
			t.Fatalf("%s missed %d HTTP exchanges", name, len(pending))
		}
		for _, secret := range []string{"fixture-", basic, "provider-private", "estimatedSoldQuantity"} {
			if strings.Contains(output, secret) {
				t.Fatal("private data escaped the guest")
			}
		}
		var result struct {
			Data    string
			IsError bool `json:"is_error"`
		}
		if err := json.Unmarshal([]byte(output), &result); err != nil || result.IsError != (wantError != "") || !strings.Contains(result.Data, wantError) {
			t.Fatalf("%s: want error %q, got %s", name, wantError, output)
		}
		return result.Data
	}
	const searchArgs = `{"query":"Books & maps","condition":"used","min_price":5,"max_price":"30.50","limit":"2","offset":2,"marketplace":"EBAY_GB"}`
	const getArgs = `{"item_id":"v1|123456789012|0"}`
	const item = `{
		"itemId":"v1|123456789012|0", "legacyItemId":"123456789012", "title":"Atlas",
		"itemWebUrl":"https://www.ebay.ca/itm/123456789012", "condition":"Used",
		"price":{"value":"15.90","currency":"GBP"}, "itemEndDate":"2027-01-01T12:00:00Z",
		"seller":{"username":"atlas-shop","feedbackScore":89,"private":"provider-private"},
		"shippingOptions":[{"shippingCost":{"value":"0.00","currency":"GBP"}}],
		"estimatedAvailabilities":[{"estimatedAvailabilityStatus":"IN_STOCK","estimatedAvailableQuantity":2,"estimatedSoldQuantity":12}]
	}`
	const ended = `{"itemId":"v1|123456789012|0","title":"Expired","itemEndDate":"2025-10-01T00:00:00Z"}`
	auth := exchange{url: oauthURL, status: 200}
	search := exchange{
		browseURL + "/item_summary/search?q=Books%20%26%20maps&limit=2&offset=2" +
			"&filter=conditions%3A%7BUSED%7D%2Cprice%3A%5B5.00..30.50%5D%2CpriceCurrency%3AGBP",
		"EBAY_GB", 200, `{"total":5,"itemSummaries":[` + item + `,` + ended + `]}`,
	}
	get := exchange{browseURL + "/item/v1%7C123456789012%7C0", "EBAY_CA", 200, item}
	run("ebay_search", `{"query":"book","offset":-4}`, "offset")
	run("ebay_get_listing", `{"item_id":"../"}`, "item_id")
	page := run("ebay_search", searchArgs, "", auth, search)
	for _, field := range []string{
		`"next_offset":4`, `"total":5`, `"marketplace":"EBAY_GB"`, `"itemId":"v1|123456789012|0"`,
		`"legacyItemId":"123456789012"`, `"condition":"Used"`, `"itemWebUrl":"https://www.ebay.ca/itm/123456789012"`,
		`"username":"atlas-shop"`, `"price":{"currency":"GBP","value":"15.90"}`, `"shippingCost":{"currency":"GBP","value":"0.00"}`,
	} {
		if !strings.Contains(page, field) || strings.Contains(page, "Expired") {
			t.Fatalf("active listing search: %s", page)
		}
	}
	last := search
	last.url = strings.Replace(search.url, "offset=2", "offset=4", 1)
	last.body = `{"total":4}` // the remaining listing disappeared between pages
	page = run("ebay_search", strings.Replace(searchArgs, `"offset":2`, `"offset":4`, 1), "", last)
	if !strings.Contains(page, `"items":[]`) || !strings.Contains(page, `"next_offset":null`) {
		t.Fatal("empty final page should terminate pagination")
	}
	detail := run("ebay_get_listing", getArgs, "", get) // cached token, configured marketplace
	if !strings.Contains(detail, `"estimatedAvailableQuantity":2`) || !strings.Contains(detail, `"estimatedAvailabilityStatus":"IN_STOCK"`) {
		t.Fatal("availability missing")
	}
	t.Log("discovered both tools; verified OAuth, filtered search, pagination, item lookup and token reuse")
	clock += 7201
	run("ebay_get_listing", getArgs, "", auth, get)
	private := `{"errors":[{"message":"provider-private fixture-app fixture-secret fixture-token-2 ` + basic + `"}]}`
	fail := func(status int, body string) exchange {
		return exchange{get.url, get.site, status, body}
	}
	unauthorized := fail(401, private)
	run("ebay_get_listing", getArgs, "", unauthorized, auth, get)
	run("ebay_get_listing", getArgs, "401", unauthorized, auth, unauthorized)
	run("ebay_get_listing", getArgs, "ended", auth, fail(200, ended))
	run("ebay_get_listing", getArgs, "out of stock", fail(200, strings.Replace(item, "IN_STOCK", "OUT_OF_STOCK", 1)))
	for _, code := range []int{0, 400, 403, 404, 429, 503} {
		run("ebay_get_listing", getArgs, fmt.Sprintf("HTTP %d", code), fail(code, private))
	}
	run("ebay_get_listing", getArgs, "invalid Browse JSON", fail(200, "fixture-secret"))
	run("ebay_get_listing", getArgs, "Browse returned an error", fail(200, private))
	run("ebay_get_listing", getArgs, "withheld", fail(200, strings.Replace(item, "Atlas", bearer, 1)))
	configure()
	run("ebay_search", searchArgs, "OAuth HTTP 400", exchange{url: oauthURL, status: 400, body: private})
	run("ebay_search", searchArgs, "invalid OAuth", exchange{url: oauthURL, status: 200, body: `{"access_token":"fixture-token","expires_in":0}`})
	if output := callWithInput(ctx, module, "configure", []byte(`{"client_secret":"fixture-secret"}`)); output == "" || strings.Contains(output, "fixture-") {
		t.Fatal("invalid configuration accepted or leaked")
	}
	checkHealth(0)
	run("ebay_get_listing", getArgs, "not configured")
	t.Logf("verified expiry, bounded 401 retry, inactive listings and redaction: %d mock OAuth + %d mock Browse requests, no sockets", authCalls, browseCalls)
}
