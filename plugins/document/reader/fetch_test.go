package main

import (
	"bytes"
	"context"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"strings"
	"testing"
)

type fakeTransport func(*http.Request) *http.Response

func (f fakeTransport) RoundTrip(req *http.Request) (*http.Response, error) { return f(req), nil }

func TestURLPolicy(t *testing.T) {
	for _, url := range []string{
		"https://docs.example:443/book.pdf?id=1", "https://a.b.example/hello%20world",
	} {
		if !validURL(url) {
			t.Errorf("rejected %s", url)
		}
	}
	for _, url := range []string{
		"file:///tmp/local", "http://docs.example", "https://name:pw@docs.example/", "https://docs.example:80/x", "https://docs.example#fragment", "https://docs.example\\@internal", "https://localhost/", "https://app.local/", "https://app.internal", "https://127.0.0.1/", "https://[::1]/", "https://169.254.169.254/", "https://0x7f000001/", "https://127.1/", "https://2130706433", "https://docs.example/" + strings.Repeat("x", 4096),
	} {
		if validURL(url) {
			t.Error("accepted invalid URL")
		}
	}
}

func TestPublicDial(t *testing.T) {
	const public = "93.184.216.34"
	for _, bad := range []string{"0.1.2.3", "127.0.0.1", "100.64.1.2", "169.254.169.254", "168.63.129.16", "10.0.0.1", "172.16.0.1", "192.168.0.1", "192.0.2.1", "198.18.0.1", "198.51.100.1", "203.0.113.1", "224.0.0.1", "255.255.255.255", "::1", "::ffff:127.0.0.1", "64:ff9b::7f00:1", ""} {
		calls, dials := 0, 0
		lookup := func(_ context.Context, network, name string) ([]netip.Addr, error) {
			calls++
			if network != "ip4" || name != "docs.example." {
				t.Error("unexpected lookup")
			}
			ips := []netip.Addr{netip.MustParseAddr("::ffff:" + public)}
			if bad != "" {
				ips = append(ips, netip.MustParseAddr(bad))
			}
			return ips, nil
		}
		dial := func(_ context.Context, network, addr string) (net.Conn, error) {
			dials++
			if network != "tcp4" || addr != public+":443" {
				t.Error("destination not pinned")
			}
			return nil, nil
		}
		_, err := publicDial(lookup, dial)(t.Context(), "tcp", "docs.example:443")
		if calls != 1 || (bad != "" && (dials != 0 || err == nil)) || (bad == "" && (dials != 1 || err != nil)) {
			t.Errorf("%q lookups=%d dials=%d err=%v", bad, calls, dials, err)
		}
	}
	rt := transport()
	if rt.Proxy != nil || rt.DialContext == nil || !rt.DisableCompression || !rt.DisableKeepAlives {
		t.Fatal("unsafe HTTP defaults")
	}
}

func TestFetchLimits(t *testing.T) {
	for _, tc := range []struct {
		status, length int
		encoding       string
		want           int
	}{
		{302, 0, "", 502}, {206, 0, "", 502}, {200, 0, "gzip", 415}, {200, maxDownload + 1, "", 413}, {200, -1, "", 413},
	} {
		calls := 0
		rt := fakeTransport(func(req *http.Request) *http.Response {
			calls++
			var data []byte
			if tc.length < 0 {
				data = make([]byte, maxDownload+1)
			}
			return &http.Response{StatusCode: tc.status, ContentLength: int64(tc.length), Header: http.Header{"Location": {"https://localhost/"}, "Content-Encoding": {tc.encoding}}, Body: io.NopCloser(bytes.NewReader(data))}
		})
		if _, _, status := fetch(t.Context(), rt, "https://docs.example/"); status != tc.want || calls != 1 {
			t.Errorf("%+v status=%d calls=%d", tc, status, calls)
		}
	}
}

func TestReaderRejectsInvalidRequests(t *testing.T) {
	h := handler("fixture", fakeTransport(func(*http.Request) *http.Response { t.Fatal("unexpected fetch"); return nil }))
	for _, tc := range []struct {
		auth, body string
		want       int
	}{
		{"", `{"url":"https://docs.example/","max_chars":20}`, 401},
		{"Bearer fixture", `{"url":"https://docs.example/","max_chars":20,"path":"local"}`, 400},
		{"Bearer fixture", `{"url":"https://docs.example/","max_chars":30001}`, 400},
		{"Bearer fixture", `{"url":"https://docs.example/","max_chars":10,"pages":[0]}`, 400},
		{"Bearer fixture", `{"url":"https://docs.example/","max_chars":10,"pages":[]}`, 400},
		{"Bearer fixture", `{"url":"https://docs.example/","max_chars":10,"pages":[2,1]}`, 400},
		{"Bearer fixture", `{"url":"https://docs.example/","max_chars":10} {}`, 400},
		{"Bearer fixture", `{"url":"https://127.0.0.1/","max_chars":10}`, 400},
	} {
		r := httptest.NewRequest("POST", "/v1/read", strings.NewReader(tc.body))
		r.Header.Set("Content-Type", "application/json")
		r.Header.Set("Authorization", tc.auth)
		w := httptest.NewRecorder()
		h.ServeHTTP(w, r)
		if w.Code != tc.want || w.Body.Len() != 0 {
			t.Errorf("%s: %d %q", tc.body, w.Code, w.Body.String())
		}
	}
}
