package main

import (
	"context"
	"errors"
	"io"
	"mime"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"regexp"
	"strings"
	"time"
)

const maxDownload = 10 << 20

var dnsName = regexp.MustCompile(`^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$`)

func validURL(raw string) bool {
	if len(raw) > 4096 || !strings.HasPrefix(raw, "https://") || strings.ContainsAny(raw, "#\\ \r\n\t") {
		return false
	}
	u, err := url.Parse(raw)
	if err != nil || u.User != nil || (u.Host != u.Hostname() && u.Host != u.Hostname()+":443") {
		return false
	}
	host := strings.ToLower(u.Hostname())
	if len(host) > 253 || !dnsName.MatchString(host) {
		return false
	}
	for _, suffix := range []string{".local", ".localhost", ".internal", ".lan", ".home", ".arpa", ".onion"} {
		if strings.HasSuffix(host, suffix) {
			return false
		}
	}
	return true
}

// Restrict resolution AND dialing to IPv4 to exclude translation/tunnel ranges.
// IsGlobalUnicast alone admits private, shared, documentation and reserved space.
var special = []netip.Prefix{
	netip.MustParsePrefix("0.0.0.0/8"), netip.MustParsePrefix("100.64.0.0/10"),
	netip.MustParsePrefix("168.63.129.16/32"), netip.MustParsePrefix("192.0.0.0/24"),
	netip.MustParsePrefix("192.0.2.0/24"), netip.MustParsePrefix("192.88.99.0/24"),
	netip.MustParsePrefix("198.18.0.0/15"), netip.MustParsePrefix("198.51.100.0/24"),
	netip.MustParsePrefix("203.0.113.0/24"), netip.MustParsePrefix("240.0.0.0/4"),
}

func publicIPv4(ip netip.Addr) bool {
	if !ip.Is4() || !ip.IsGlobalUnicast() || ip.IsPrivate() {
		return false
	}
	for _, block := range special {
		if block.Contains(ip) {
			return false
		}
	}
	return true
}

type lookupFunc func(context.Context, string, string) ([]netip.Addr, error)
type dialFunc func(context.Context, string, string) (net.Conn, error)

func publicDial(lookup lookupFunc, dial dialFunc) dialFunc {
	return func(ctx context.Context, _, addr string) (net.Conn, error) {
		host, port, err := net.SplitHostPort(addr)
		if err != nil || port != "443" {
			return nil, errors.New("invalid destination")
		}
		ctx, cancel := context.WithTimeout(ctx, 6*time.Second)
		defer cancel()
		ips, err := lookup(ctx, "ip4", host+".")
		if err != nil || len(ips) == 0 {
			return nil, errors.New("resolution failed")
		}
		for _, ip := range ips {
			if !publicIPv4(ip.Unmap()) {
				return nil, errors.New("non-public destination")
			}
		}
		// No second lookup; net/http still verifies TLS against the original name.
		return dial(ctx, "tcp4", net.JoinHostPort(ips[0].Unmap().String(), port))
	}
}

func transport() *http.Transport {
	return &http.Transport{
		DialContext:        publicDial((&net.Resolver{PreferGo: true}).LookupNetIP, (&net.Dialer{Timeout: 5 * time.Second}).DialContext),
		DisableCompression: true, DisableKeepAlives: true,
		TLSHandshakeTimeout: 5 * time.Second, MaxResponseHeaderBytes: 32 << 10,
	}
}

func fetch(ctx context.Context, rt http.RoundTripper, raw string) ([]byte, string, int) {
	if !validURL(raw) {
		return nil, "", 400
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, raw, nil)
	if err != nil {
		return nil, "", 400
	}
	req.Header.Set("Accept", "application/pdf, text/plain, text/markdown")
	req.Header.Set("Accept-Encoding", "identity")
	// RoundTrip deliberately makes exactly one request. No redirect, proxy or jar.
	resp, err := rt.RoundTrip(req)
	if err != nil {
		return nil, "", 502
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK || resp.Header.Get("Content-Range") != "" {
		return nil, "", 502
	}
	if enc := resp.Header.Get("Content-Encoding"); enc != "" && enc != "identity" {
		return nil, "", 415
	}
	if resp.ContentLength > maxDownload {
		return nil, "", 413
	}
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxDownload+1))
	if err != nil {
		return nil, "", 502
	}
	if len(data) > maxDownload {
		return nil, "", 413
	}
	kind, _, _ := mime.ParseMediaType(resp.Header.Get("Content-Type"))
	return data, kind, 0
}
