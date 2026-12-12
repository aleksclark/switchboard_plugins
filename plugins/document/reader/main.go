// The document companion deliberately exposes only one authenticated operation.
package main

import (
	"context"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"time"
)

func handler(token string, rt http.RoundTripper) http.Handler {
	busy := make(chan struct{}, 1)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Cache-Control", "no-store")
		if r.Method != "POST" || r.RequestURI != "/v1/read" || r.Header.Get("Origin") != "" || r.Header.Get("Content-Type") != "application/json" {
			w.WriteHeader(400)
			return
		}
		if subtle.ConstantTimeCompare([]byte("Bearer "+token), []byte(r.Header.Get("Authorization"))) != 1 {
			w.WriteHeader(401)
			return
		}
		var req request
		decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 16<<10))
		decoder.DisallowUnknownFields()
		if decoder.Decode(&req) != nil || decoder.Decode(new(any)) != io.EOF || !req.valid() {
			w.WriteHeader(400)
			return
		}
		select {
		case busy <- struct{}{}:
			defer func() { <-busy }()
		default:
			w.WriteHeader(429)
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), 20*time.Second)
		defer cancel()
		data, kind, status := fetch(ctx, rt, req.URL)
		var result document
		if status == 0 {
			result, status = extract(ctx, req, data, kind)
		}
		if ctx.Err() != nil {
			status = 504
		}
		if status != 0 {
			w.WriteHeader(status)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(result)
	})
}

func main() {
	port := flag.Int("port", 0, "loopback port (0 chooses a free port)")
	flag.Parse()
	if *port != 0 && (*port < 1024 || *port > 65535) {
		log.Fatal("invalid port")
	}
	token := os.Getenv("DOCUMENT_TOKEN")
	if _, err := hex.DecodeString(token); len(token) != 64 || err != nil {
		log.Fatal("set DOCUMENT_TOKEN to 64 random hex digits")
	}
	listener, err := net.Listen("tcp4", fmt.Sprintf("127.0.0.1:%d", *port))
	if err != nil {
		log.Fatal(err)
	}
	log.Printf("document reader listening on %s", listener.Addr())
	server := &http.Server{
		Handler: handler(token, transport()), MaxHeaderBytes: 8192,
		ReadTimeout: 3 * time.Second, WriteTimeout: 25 * time.Second, IdleTimeout: 5 * time.Second,
	}
	log.Fatal(server.Serve(listener))
}
