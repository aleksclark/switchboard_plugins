package main

import (
	"bytes"
	"compress/zlib"
	"fmt"
	"strings"
	"testing"
)

// A real, self-contained PDF: two compressed text pages and one raster-only
// page. Build its xref from the actual stream offsets, not a mocked parser.
func fixturePDF() []byte {
	var pdf bytes.Buffer
	pdf.WriteString("%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
	var offsets []int
	object := func(body string) {
		offsets = append(offsets, pdf.Len())
		fmt.Fprintf(&pdf, "%d 0 obj\n%s\nendobj\n", len(offsets), body)
	}
	stream := func(dict, data string) {
		var buf bytes.Buffer
		z := zlib.NewWriter(&buf)
		_, _ = z.Write([]byte(data))
		_ = z.Close()
		object(fmt.Sprintf("<< %s /Filter /FlateDecode /Length %d >>\nstream\n%s\nendstream", dict, buf.Len(), buf.Bytes()))
	}
	object("<< /Type /Catalog /Pages 2 0 R >>")
	object("<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] >>")
	for i := 6; i <= 8; i++ {
		object(fmt.Sprintf("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 240] /Resources << /Font << /F1 9 0 R >> /XObject << /Im 10 0 R >> >> /Contents %d 0 R >>", i))
	}
	stream("", "BT /F1 12 Tf 20 180 Td (First reference) Tj ET")
	stream("", "BT /F1 12 Tf 20 180 Td (Second reference) Tj ET")
	stream("", "q 120 0 0 120 30 30 cm /Im Do Q")
	object("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
	stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", "\x00\xff\xff\x00")
	start := pdf.Len()
	fmt.Fprintf(&pdf, "xref\n0 %d\n0000000000 65535 f \n", len(offsets)+1)
	for _, offset := range offsets {
		fmt.Fprintf(&pdf, "%010d 00000 n \n", offset)
	}
	fmt.Fprintf(&pdf, "trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n", len(offsets)+1, start)
	return pdf.Bytes()
}

func TestPDF(t *testing.T) {
	data := fixturePDF()
	req := request{URL: "https://docs.example/paper?private=hidden", MaxChars: 15}
	doc, status := extract(t.Context(), req, data, "application/octet-stream")
	if status != 0 || doc.Format != "pdf" || doc.PageCount != 3 || len(doc.Pages) != 3 || doc.Status != "partial_ocr_needed" || !doc.Truncated || strings.Contains(doc.SourceURL, "hidden") || len(doc.SHA256) != 64 {
		t.Fatalf("unexpected document (check sandbox prerequisites): status=%d %+v", status, doc)
	}
	if doc.Pages[0].Text != "First reference" || doc.Pages[0].Truncated || !doc.Pages[1].Truncated || doc.Pages[1].Status != "ok" || doc.Pages[1].Text != "" || doc.Pages[2].Status != "ocr_needed" {
		t.Fatalf("wrong provenance or truncation %+v", doc.Pages)
	}
	req.Pages = []int{1, 3}
	doc, status = extract(t.Context(), req, data, "application/pdf")
	if status != 0 || len(doc.Pages) != 2 || doc.Pages[1].Page != 3 || doc.Truncated {
		t.Fatalf("noncontiguous pages %+v", doc)
	}
	req.Pages = []int{4}
	if _, status = extract(t.Context(), req, data, "application/pdf"); status != 416 {
		t.Errorf("page out of range: %d", status)
	}
	// An intact page tree with an unreadable content stream is not a scan.
	req.Pages = []int{1}
	broken := bytes.Replace(data, []byte("stream\nx"), []byte("stream\n!"), 1)
	for _, invalid := range [][]byte{broken, []byte("%PDF-1.7\ncorrupt"), data[:len(data)/2], []byte("not a PDF")} {
		if _, status = extract(t.Context(), req, invalid, "application/pdf"); status != 422 {
			t.Errorf("bad PDF: %d", status)
		}
	}
}

func TestText(t *testing.T) {
	req := request{MaxChars: 3}
	for _, kind := range []string{"text/markdown", "text/plain"} {
		doc, code := extract(t.Context(), req, []byte("😊好éabc"), kind)
		if code != 0 || doc.Pages[0].Text != "😊好é" || !doc.Truncated || doc.Status != "ok" {
			t.Fatalf("%d %+v", code, doc)
		}
	}
	for _, data := range [][]byte{{0}, {255}, {}, []byte("  ")} {
		if _, code := extract(t.Context(), req, data, "text/plain"); code != 415 {
			t.Errorf("accepted binary: %d", code)
		}
	}
	if _, code := extract(t.Context(), req, []byte("html"), "text/html"); code != 415 {
		t.Errorf("accepted html: %d", code)
	}
}
