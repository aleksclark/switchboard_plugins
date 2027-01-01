// Compiled only into local-berea.sh's disposable Go test binary. Keep the real
// client, including admission and isolated parsing; replace only HTTPS delivery.
package publicweb

import (
	"errors"
	"io"
	"net/http"
	"strings"
	"sync/atomic"

	"git.clark.team/aleksclark/berea/internal/acquire"
	"git.clark.team/aleksclark/berea/internal/acquire/weburl"
)

func SyntheticJATSPublisher(profile string, modern bool) (*Client, func() int32) {
	rules := []weburl.Rule{{Host: "reports.example.gov", Path: "/survey/render", Kind: acquire.XML, Endpoint: true, XMLProfile: profile}}
	client := New(weburl.StaticSource(weburl.MustPolicy(rules)), nil, nil)
	fixture := jatsFixture{modern: modern}
	client.transport = &fixture
	return client, fixture.requests.Load
}

type jatsFixture struct {
	modern   bool
	requests atomic.Int32
}

func (f *jatsFixture) RoundTrip(req *http.Request) (*http.Response, error) {
	f.requests.Add(1)
	if req.Method != http.MethodGet || req.URL.String() != "https://reports.example.gov/survey/render" {
		return nil, errors.New("unexpected publisher request")
	}
	declaration := `<?xml version="1.0" encoding="UTF-8"?>`
	if f.modern {
		// Same input for both profile generations. Neither may follow the PI
		// or carry its private text into any tool result.
		declaration = `<?xml version='1.0' encoding='uTf-8' standalone='no'?><?xml-stylesheet href='never-fetch-private-marker'?>`
	}
	body := declaration + `
<!DOCTYPE article PUBLIC "-//NLM//DTD JATS (Z39.96) Journal Publishing DTD v1.3 20210610//EN" "JATS-journalpublishing1-3.dtd">
<article><front><article-meta><title-group><article-title>Synthetic measurements</article-title></title-group></article-meta></front><body><p>Values</p></body></article>`
	return &http.Response{StatusCode: http.StatusOK, Header: http.Header{"Content-Type": {"application/jats+xml"}},
		ContentLength: int64(len(body)), Body: io.NopCloser(strings.NewReader(body))}, nil
}
