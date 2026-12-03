package main

import (
	"crypto/subtle"
	"encoding/json"
	"net/http"
	"strings"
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
}

// Server answers the app on the host. Every route needs the token.
type Server struct {
	token   string
	version string
	system  System
}

func NewServer(token, version string, system System) *Server {
	return &Server{token: token, version: version, system: system}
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

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func (s *Server) health(w http.ResponseWriter, _ *http.Request) {
	writeJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) versionRoute(w http.ResponseWriter, _ *http.Request) {
	writeJSON(w, http.StatusOK, map[string]string{"version": s.version})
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
