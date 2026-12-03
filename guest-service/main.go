// The WinApps-Manager guest service: a small program that runs inside the
// Windows machine and tells the app on the host how the machine is doing.
// It listens on one port, answers only requests that carry the token the app
// wrote at install time, and uses nothing outside Go's standard library.
package main

import (
	"errors"
	"flag"
	"fmt"
	"log"
	"net/http"
	"os"
	"strings"
	"time"
)

// version is set at build time: go build -ldflags "-X main.version=1.2.3".
var version = "0.0.0"

// readToken returns the token in the file, without the line break after it.
func readToken(path string) (string, error) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	token := strings.TrimSpace(string(raw))
	if len(token) < 16 {
		return "", errors.New("the token file holds no token, or one that is too short")
	}
	return token, nil
}

func main() {
	listen := flag.String("listen", ":7148", "address to listen on")
	tokenFile := flag.String("token-file", `C:\ProgramData\WinApps-Manager\token.txt`, "file holding the token")
	showVersion := flag.Bool("version", false, "print the version and exit")
	flag.Parse()
	if *showVersion {
		fmt.Println(version)
		return
	}

	token, err := readToken(*tokenFile)
	if err != nil {
		log.Fatalf("cannot start: %v", err)
	}
	cleanUpAfterUpdate()
	server := NewServer(token, version, newSystem())
	if self, err := os.Executable(); err == nil {
		if hash, err := fileHash(self); err == nil {
			server.WithExecutableHash(hash)
		}
	}
	srv := &http.Server{
		Addr:              *listen,
		Handler:           server.Handler(),
		ReadHeaderTimeout: 5 * time.Second,
		// An update sends the whole program in one request.
		ReadTimeout: 60 * time.Second,
		// Listing the apps takes a few seconds on a machine with many.
		WriteTimeout: 120 * time.Second,
	}
	log.Printf("guest service %s listening on %s", version, *listen)
	log.Fatal(srv.ListenAndServe())
}
