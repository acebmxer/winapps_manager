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

// System is what the server needs from Windows. Tests use a fake.
type System interface {
	Metrics() (Metrics, error)
	// RDPConnected reports whether a Remote Desktop session is active.
	RDPConnected() (bool, error)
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
