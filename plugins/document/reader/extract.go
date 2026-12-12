package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"regexp"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"
)

type request struct {
	URL      string `json:"url"`
	Pages    []int  `json:"pages"`
	MaxChars int    `json:"max_chars"`
}

func (r request) valid() bool {
	if r.MaxChars < 1 || r.MaxChars > 30000 || len(r.Pages) > 10 || (r.Pages != nil && len(r.Pages) == 0) {
		return false
	}
	prev := 0
	for _, n := range r.Pages {
		if n <= prev || n > 10000 {
			return false
		}
		prev = n
	}
	return true
}

type page struct {
	Page      int    `json:"page"`
	Text      string `json:"text"`
	Status    string `json:"status"`
	Truncated bool   `json:"truncated"`
}

type document struct {
	SourceURL    string `json:"source_url"`
	SHA256       string `json:"sha256"`
	ContentTrust string `json:"content_trust"`
	Format       string `json:"format"`
	PageCount    int    `json:"page_count"`
	Pages        []page `json:"pages"`
	Status       string `json:"status"`
	Truncated    bool   `json:"truncated"`
	NextPage     int    `json:"next_page,omitempty"`
}

// Both commands take bytes from stdin only. No shell, caller paths, inherited
// environment, network, home, workspace, or writable host mounts in the sandbox.
func poppler(ctx context.Context, pdf []byte, program string, options ...string) ([]byte, error) {
	args := []string{
		"--as=402653184", "--cpu=3", "--core=0", "--fsize=0", "--", "/usr/bin/bwrap",
		"--unshare-all", "--unshare-user", "--new-session", "--die-with-parent", "--disable-userns",
		"--ro-bind", "/usr/lib", "/usr/lib", "--ro-bind-try", "/usr/lib64", "/usr/lib64",
		"--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
		"--ro-bind-try", "/usr/share/poppler", "/usr/share/poppler",
		"--ro-bind", "/usr/bin/" + program, "/parser", "--remount-ro", "/", "--", "/parser",
	}
	cmd := exec.CommandContext(ctx, "/usr/bin/prlimit", append(args, options...)...)
	cmd.Dir = "/"
	cmd.Env = []string{"LC_ALL=C"}
	cmd.WaitDelay = time.Second
	cmd.Stdin = bytes.NewReader(pdf)
	var output boundedOutput
	cmd.Stdout = &output
	// Fail closed even on recoverable syntax diagnostics rather than mislabel
	// broken streams as scans. Never send diagnostics to the caller or logs.
	var diagnostics boundedOutput
	cmd.Stderr = &diagnostics
	if cmd.Run() != nil || diagnostics.buf.Len() != 0 {
		return nil, errors.New("parser failed")
	}
	return output.buf.Bytes(), nil
}

type boundedOutput struct{ buf bytes.Buffer }

func (o *boundedOutput) Write(b []byte) (int, error) {
	if o.buf.Len()+len(b) > 512<<10 {
		return 0, io.ErrShortBuffer
	}
	return o.buf.Write(b)
}

var countLine = regexp.MustCompile(`(?m)^Pages:[ \t]+([0-9]+)[ \t]*$`)
var encryptionLine = regexp.MustCompile(`(?m)^Encrypted:[ \t]+(\S+)`)

func pdfPages(ctx context.Context, pdf []byte) int {
	info, err := poppler(ctx, pdf, "pdfinfo", "-")
	if err != nil {
		return 0
	}
	// Metadata may contain newlines. Reject duplicate fields rather than
	// trusting a page count or encryption flag injected by the document.
	encryption := encryptionLine.FindAllSubmatch(info, 2)
	counts := countLine.FindAllSubmatch(info, 2)
	if len(encryption) != 1 || string(encryption[0][1]) != "no" || len(counts) != 1 {
		return 0
	}
	n, err := strconv.Atoi(string(counts[0][1]))
	if err != nil || n > 10000 {
		return 0
	}
	return n
}

func extract(ctx context.Context, req request, data []byte, kind string) (document, int) {
	doc := document{Format: "text", PageCount: 1, Status: "ok", ContentTrust: "UNTRUSTED_DOCUMENT_CONTENT"}
	doc.SourceURL, _, _ = strings.Cut(req.URL, "?")
	doc.SHA256 = fmt.Sprintf("%x", sha256.Sum256(data))
	if bytes.HasPrefix(data, []byte("%PDF-")) {
		doc.Format = "pdf"
		doc.PageCount = pdfPages(ctx, data)
		if doc.PageCount == 0 {
			return document{}, 422
		}
	} else if kind == "application/pdf" {
		return document{}, 422
	} else if (kind != "text/plain" && kind != "text/markdown") || !utf8.Valid(data) || bytes.IndexByte(data, 0) >= 0 {
		return document{}, 415
	} else if len(bytes.TrimSpace(data)) == 0 {
		return document{}, 415
	}

	selection := req.Pages
	if selection == nil {
		for i := 1; i <= min(doc.PageCount, 5); i++ {
			selection = append(selection, i)
		}
		if doc.PageCount > 5 {
			doc.NextPage = 6
		}
	}
	if len(selection) == 0 || selection[len(selection)-1] > doc.PageCount {
		return document{}, 416
	}
	remaining, empty := req.MaxChars, 0
	for _, number := range selection {
		raw := data
		if doc.Format == "pdf" {
			n := strconv.Itoa(number)
			var err error
			raw, err = poppler(ctx, data, "pdftotext", "-enc", "UTF-8", "-nopgbrk", "-f", n, "-l", n, "-", "-")
			if err != nil || !utf8.Valid(raw) {
				return document{}, 422
			}
			raw = bytes.TrimSpace(raw)
		}
		p := page{Page: number, Status: "ok"}
		if len(raw) == 0 {
			p.Status = "ocr_needed"
			empty++
		}
		// Limit by Unicode scalar value without allocating a rune per input byte.
		for i := range string(raw) {
			if remaining == 0 {
				p.Truncated = true
				doc.Truncated = true
				raw = raw[:i]
				break
			}
			remaining--
		}
		p.Text = string(raw)
		doc.Pages = append(doc.Pages, p)
	}
	if empty == len(selection) {
		doc.Status = "ocr_needed"
	} else if empty > 0 {
		doc.Status = "partial_ocr_needed"
	}
	return doc, 0
}
