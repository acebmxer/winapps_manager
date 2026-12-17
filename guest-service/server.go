package main

import (
	"crypto/subtle"
	"encoding/json"
	"net/http"
	"strconv"
	"strings"
	"sync"
)

// Metrics is what /metrics returns: how busy the Windows machine is.
type Metrics struct {
	CPUPercent  float64 `json:"cpu_percent"`
	CPUMHz      int     `json:"cpu_mhz"`
	RAMUsedMB   uint64  `json:"ram_used_mb"`
	RAMTotalMB  uint64  `json:"ram_total_mb"`
	DiskUsedGB  float64 `json:"disk_used_gb"`
	DiskTotalGB float64 `json:"disk_total_gb"`
}

// WindowsInfo is what /windows returns: which Windows this is.
type WindowsInfo struct {
	Product string `json:"product"`
	Version string `json:"version"`
	Build   string `json:"build"`
}

// System is what the server needs from Windows. Tests use a fake.
type System interface {
	Metrics() (Metrics, error)
	// RDPConnected reports whether a Remote Desktop session is active.
	RDPConnected() (bool, error)
	WindowsInfo() (WindowsInfo, error)
	// SyncClock sets Windows' clock to the given moment (seconds since 1970, UTC).
	SyncClock(unix int64) error
	// ScanApps lists the programs in the Start menu and the Store apps, with their icons.
	ScanApps() ([]RawApp, error)
	// FileIcon draws the icon of the program at a path (a PNG), or returns
	// nothing when the file has none.
	FileIcon(path string) ([]byte, error)
	// ApplyUpdate puts a new copy of this program (a Windows executable) in
	// place of the running one and arranges for it to be started once this one
	// has exited.
	ApplyUpdate(exe []byte) error
}

// Server answers the app on the host. Every route needs the token.
type Server struct {
	token   string
	version string
	system  System
	// exeHash is the SHA-256 of the running program, reported by /version so
	// the host can tell whether it is the copy the app carries.
	exeHash string
	// exit ends the program after an update was put in place.
	exit func()

	// The last scan of the Start menu. Scanning takes seconds, so it is done
	// when the host asks for a fresh one, and the answer is kept.
	appsMu  sync.Mutex
	scanned bool
	apps    []App
	icons   map[string][]byte

	// Drawing an icon starts PowerShell: one at a time.
	fileIconMu sync.Mutex
}

func NewServer(token, version string, system System) *Server {
	return &Server{token: token, version: version, system: system, exit: exitSoon}
}

// WithExecutableHash records the hash of the running program for /version.
func (s *Server) WithExecutableHash(hash string) *Server {
	s.exeHash = hash
	return s
}

// Handler returns the routes, each behind the token check.
func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /health", s.health)
	mux.HandleFunc("GET /version", s.versionRoute)
	mux.HandleFunc("GET /metrics", s.metrics)
	mux.HandleFunc("GET /rdp/status", s.rdpStatus)
	mux.HandleFunc("GET /windows", s.windows)
	mux.HandleFunc("POST /time/sync", s.timeSync)
	mux.HandleFunc("GET /apps", s.appsRoute)
	mux.HandleFunc("GET /icon", s.icon)
	mux.HandleFunc("GET /icon/file", s.fileIcon)
	mux.HandleFunc("POST /update", s.updateRoute)
	return s.authenticated(mux)
}

// authenticated lets a request through only with "Authorization: Bearer <token>".
// The comparison takes the same time whatever the guess, and an empty token
// configured on the server never matches anything.
func (s *Server) authenticated(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		if !ok || s.token == "" || subtle.ConstantTimeCompare([]byte(got), []byte(s.token)) != 1 {
			writeJSON(w, http.StatusUnauthorized, map[string]string{"error": "unauthorized"})
			return
		}
		next.ServeHTTP(w, r)
	})
}

// writeBody sends a whole answer with its length stated up front, so the host
// never has to read a chunked body.
func writeBody(w http.ResponseWriter, status int, contentType string, body []byte) {
	w.Header().Set("Content-Type", contentType)
	w.Header().Set("Content-Length", strconv.Itoa(len(body)))
	w.WriteHeader(status)
	_, _ = w.Write(body)
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	body, err := json.Marshal(v)
	if err != nil {
		body, status = []byte(`{"error":"could not encode the answer"}`), http.StatusInternalServerError
	}
	writeBody(w, status, "application/json", append(body, '\n'))
}

func (s *Server) health(w http.ResponseWriter, _ *http.Request) {
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) versionRoute(w http.ResponseWriter, _ *http.Request) {
	answer := map[string]string{"version": s.version}
	if s.exeHash != "" {
		answer["sha256"] = s.exeHash
	}
	writeJSON(w, http.StatusOK, answer)
}

func (s *Server) metrics(w http.ResponseWriter, _ *http.Request) {
	m, err := s.system.Metrics()
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, m)
}

func (s *Server) rdpStatus(w http.ResponseWriter, _ *http.Request) {
	connected, err := s.system.RDPConnected()
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]bool{"connected": connected})
}

func (s *Server) windows(w http.ResponseWriter, _ *http.Request) {
	info, err := s.system.WindowsInfo()
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, info)
}

// Moments outside these are not a real clock reading from the host.
const (
	earliestUnix = 1577836800 // 2020-01-01
	latestUnix   = 4102444800 // 2100-01-01
)

// timeSync sets the clock to the moment the host sends: {"unix": 1767225600}.
// The host's own clock is the source, so it works without any time server.
func (s *Server) timeSync(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Unix int64 `json:"unix"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1024)).Decode(&body); err != nil || body.Unix < earliestUnix || body.Unix > latestUnix {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": `send {"unix": <seconds since 1970>} with a current date`})
		return
	}
	if err := s.system.SyncClock(body.Unix); err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	writeJSON(w, http.StatusOK, map[string]bool{"synced": true})
}

// scan reads the Start menu again and keeps the result.
func (s *Server) scan() error {
	found, err := s.system.ScanApps()
	if err != nil {
		return err
	}
	s.apps, s.icons = cleanApps(found)
	s.scanned = true
	return nil
}

// appsRoute lists the apps. The first call (and any call with ?refresh=1)
// scans the Start menu; the others answer from the last scan.
func (s *Server) appsRoute(w http.ResponseWriter, r *http.Request) {
	s.appsMu.Lock()
	defer s.appsMu.Unlock()
	if !s.scanned || r.URL.Query().Get("refresh") == "1" {
		if err := s.scan(); err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
			return
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{"apps": s.apps})
}

// icon sends the picture (PNG) of the app named by ?id=, from the last scan.
func (s *Server) icon(w http.ResponseWriter, r *http.Request) {
	s.appsMu.Lock()
	png := s.icons[r.URL.Query().Get("id")]
	s.appsMu.Unlock()
	if len(png) == 0 {
		writeJSON(w, http.StatusNotFound, map[string]string{"error": "no icon for that app"})
		return
	}
	writeBody(w, http.StatusOK, "image/png", png)
}

// maxPathLength is far above any path Windows accepts.
const maxPathLength = 1024

// fileIcon sends the icon (PNG) of the program at ?path=, for a custom app the
// host wants to show with the program's own icon.
func (s *Server) fileIcon(w http.ResponseWriter, r *http.Request) {
	path := r.URL.Query().Get("path")
	if path == "" || len(path) > maxPathLength || strings.ContainsAny(path, "\x00\r\n") {
		writeJSON(w, http.StatusBadRequest, map[string]string{"error": "send ?path= with the path of a program"})
		return
	}
	s.fileIconMu.Lock()
	png, err := s.system.FileIcon(path)
	s.fileIconMu.Unlock()
	if err != nil {
		writeJSON(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	if len(png) == 0 {
		writeJSON(w, http.StatusNotFound, map[string]string{"error": "no icon for that file"})
		return
	}
	writeBody(w, http.StatusOK, "image/png", png)
}
