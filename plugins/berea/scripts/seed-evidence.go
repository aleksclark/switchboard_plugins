// Built only in local-berea.sh's disposable Berea source tree. Feed generated
// markup to Berea's isolated readers and seed a CSV larger than the gateway
// limit. All policy rules are in memory; no publisher is contacted.
package main

import (
	"context"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"strings"

	"git.clark.team/aleksclark/berea/internal/acquire"
	"git.clark.team/aleksclark/berea/internal/acquire/archive"
	"git.clark.team/aleksclark/berea/internal/acquire/publicweb"
	"git.clark.team/aleksclark/berea/internal/acquire/supplement"
	"git.clark.team/aleksclark/berea/internal/acquire/weburl"
	"github.com/jackc/pgx/v5/pgxpool"
)

func main() {
	ctx := context.Background()
	// Never use an installation's database or object-store configuration.
	work, err := os.Getwd()
	check(err)
	if !strings.HasPrefix(filepath.Base(work), "berea-local.") {
		log.Fatal("expected the disposable local-berea.sh directory")
	}
	pool, err := pgxpool.New(ctx, "host="+work+"/sock user=berea dbname=berea sslmode=disable")
	check(err)
	defer pool.Close()
	store, err := archive.New(pool, filepath.Join(work, "objects"))
	check(err)
	defer store.Close()
	tx, err := pool.Begin(ctx)
	check(err)
	defer tx.Rollback(ctx)
	publish := func(m acquire.Material) string {
		prepared, err := store.Prepare(ctx, m)
		check(err)
		rev, err := prepared.Publish(ctx, tx)
		check(err)
		return rev
	}

	const host = "reports.example.gov"
	rules := []weburl.Rule{
		{Host: host, Path: "/report.html", Kind: acquire.HTML},
		{Host: host, Path: "/report.xml", Kind: acquire.XML},
	}
	for path, markup := range map[string]string{
		"/report.html": `<html><head><meta name="citation_doi" content="10.9999/report.1">
		<meta name="DC.identifier" content="doi:10.9999/report.2"><meta name="DC.creator" content="Field Office"></head>
		<body><main><h1>Field report</h1><figure id="station"><img src="https://assets.example.org/images/hidden-name.png?token=hidden-query" alt="Station">
		<figcaption>Station readings</figcaption></figure><a href="/report.xml">Structured report</a></main></body></html>`,
		"/report.xml": `<article><front><article-meta><article-id pub-id-type="doi">10.9999/report.1</article-id>
		<title-group><article-title>Field observations</article-title></title-group></article-meta></front>
		<body><sec id="observations"><title>Measurements</title><p>Temperature readings</p></sec></body></article>`,
	} {
		target, err := weburl.Identity("https://" + host + path)
		check(err)
		doc, err := publicweb.Parse(ctx, target, rules, []byte(markup))
		check(err)
		publish(acquire.Material{Target: target, Document: doc})
	}
	target, err := weburl.IdentityAs("https://www.example.gov/fixture.csv", acquire.Supplement)
	check(err)
	rev := publish(acquire.Material{
		Target: target, MIME: supplement.CSV, Original: []byte("x,y\n" + strings.Repeat("1,2\n", 20000)),
		Document: acquire.Document{Kind: acquire.Supplement, Metadata: acquire.Metadata{Title: "fixture.csv"}},
	})
	check(tx.Commit(ctx))
	fmt.Println(rev)
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}
