package main

import (
	"crypto/sha256"
	"encoding/hex"
	"io"
	"net/http"
	"os"
	"strings"
	"time"
)

// maxUpdate is the largest program the update route takes. The guest service
// is a few megabytes.
const maxUpdate = 64 << 20

// fileHash is the SHA-256 of a file, as lower-case hex.
func fileHash(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

// updateRoute replaces this program with the one in the request body and
// starts the new one. The host sends the program's SHA-256 in X-Sha256; a body
// that does not match it, or is not a Windows program, is refused, so a
// half-sent file never replaces a working service.
func (s *Server) updateRoute(w http.ResponseWriter, r *http.Request) {
	want := strings.ToLower(r.Header.Get("X-Sha256"))
	if len(want) != 64 {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "send the program's SHA-256 in the X-Sha256 header"})
		return
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxUpdate))
	if err != nil {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "the program was not received whole, or is too large"})
		return
	}
	sum := sha256.Sum256(body)
	if hex.EncodeToString(sum[:]) != want {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "the program does not match its SHA-256"})
		return
	}
	if len(body) < 2 || body[0] != 'M' || body[1] != 'Z' {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "that is not a Windows program"})
		return
	}
	if err := s.system.ApplyUpdate(body); err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]bool{"updating": true})
	go s.exit()
}

// exitSoon ends the program a moment after the answer was sent, so the update
// that replaced it takes over.
func exitSoon() {
	time.Sleep(500 * time.Millisecond)
	os.Exit(0)
}
