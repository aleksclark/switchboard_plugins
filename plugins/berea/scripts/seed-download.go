// Built only in local-berea.sh's disposable Berea source tree. Publish a
// synthetic original larger than the gateway limit, without fetching a URL.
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
	target, err := weburl.IdentityAs("https://www.example.gov/fixture.csv", acquire.Supplement)
	check(err)
	prepared, err := store.Prepare(ctx, acquire.Material{
		Target: target, MIME: supplement.CSV, Original: []byte("x,y\n" + strings.Repeat("1,2\n", 20000)),
		Document: acquire.Document{Kind: acquire.Supplement, Metadata: acquire.Metadata{Title: "fixture.csv"}},
	})
	check(err)
	tx, err := pool.Begin(ctx)
	check(err)
	defer tx.Rollback(ctx)
	rev, err := prepared.Publish(ctx, tx)
	check(err)
	check(tx.Commit(ctx))
	fmt.Println(rev)
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}
