package main

import (
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

type fakeSystem struct {
	metrics Metrics
	rdp     bool
	err     error
	synced  *[]int64
}

func (f fakeSystem) Metrics() (Metrics, error)   { return f.metrics, f.err }
func (f fakeSystem) RDPConnected() (bool, error) { return f.rdp, f.err }
func (f fakeSystem) WindowsInfo() (WindowsInfo, error) {
	return WindowsInfo{Product: "Windows 11 Pro", Version: "24H2", Build: "26100"}, f.err
}
func (f fakeSystem) SyncClock(unix int64) error {
	if f.synced != nil {
		*f.synced = append(*f.synced, unix)
	}
	return f.err
}

const token = "0123456789abcdef0123456789abcdef"

func get(t *testing.T, s *Server, path, auth string) *httptest.ResponseRecorder {
	t.Helper()
	req := httptest.NewRequest(http.MethodGet, path, nil)
	if auth != "" {
		req.Header.Set("Authorization", auth)
	}
	rec := httptest.NewRecorder()
	s.Handler().ServeHTTP(rec, req)
	return rec
}

func TestEveryRouteNeedsTheToken(t *testing.T) {
	s := NewServer(token, "1.2.3", fakeSystem{})
	for _, path := range []string{"/health", "/version", "/metrics", "/rdp/status", "/windows"} {
		for _, auth := range []string{"", "Bearer ", "Bearer wrong", token, "Basic " + token, "Bearer " + token + "x"} {
			if rec := get(t, s, path, auth); rec.Code != http.StatusUnauthorized {
				t.Errorf("%s with %q: got %d, want 401", path, auth, rec.Code)
			}
		}
		if rec := get(t, s, path, "Bearer "+token); rec.Code != http.StatusOK {
			t.Errorf("%s with the token: got %d, want 200", path, rec.Code)
		}
	}
}

func TestAnEmptyServerTokenNeverMatches(t *testing.T) {
	s := NewServer("", "1", fakeSystem{})
	for _, auth := range []string{"", "Bearer ", "Bearer x"} {
		if rec := get(t, s, "/health", auth); rec.Code != http.StatusUnauthorized {
			t.Errorf("%q: got %d, want 401", auth, rec.Code)
		}
	}
}

func TestHealthAndVersion(t *testing.T) {
	s := NewServer(token, "1.2.3", fakeSystem{})
	if body := get(t, s, "/health", "Bearer "+token).Body.String(); !strings.Contains(body, `"status":"ok"`) {
		t.Errorf("health: %s", body)
	}
	if body := get(t, s, "/version", "Bearer "+token).Body.String(); !strings.Contains(body, `"version":"1.2.3"`) {
		t.Errorf("version: %s", body)
	}
}

func TestMetricsAreReturnedAsJSON(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{metrics: Metrics{CPUPercent: 12.5, CPUMHz: 3600, RAMUsedMB: 2048, RAMTotalMB: 4096, DiskUsedGB: 20, DiskTotalGB: 64}})
	body := get(t, s, "/metrics", "Bearer "+token).Body.String()
	for _, want := range []string{`"cpu_percent":12.5`, `"cpu_mhz":3600`, `"ram_used_mb":2048`, `"ram_total_mb":4096`, `"disk_used_gb":20`, `"disk_total_gb":64`} {
		if !strings.Contains(body, want) {
			t.Errorf("metrics missing %s in %s", want, body)
		}
	}
}

func TestRDPStatus(t *testing.T) {
	for _, connected := range []bool{true, false} {
		s := NewServer(token, "1", fakeSystem{rdp: connected})
		want := `"connected":false`
		if connected {
			want = `"connected":true`
		}
		if body := get(t, s, "/rdp/status", "Bearer "+token).Body.String(); !strings.Contains(body, want) {
			t.Errorf("got %s, want %s", body, want)
		}
	}
}

func TestSystemErrorsAre500(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{err: errors.New("boom")})
	for _, path := range []string{"/metrics", "/rdp/status"} {
		rec := get(t, s, path, "Bearer "+token)
		if rec.Code != http.StatusInternalServerError || !strings.Contains(rec.Body.String(), "boom") {
			t.Errorf("%s: %d %s", path, rec.Code, rec.Body.String())
		}
	}
}

func TestWindowsInfo(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{})
	body := get(t, s, "/windows", "Bearer "+token).Body.String()
	for _, want := range []string{`"product":"Windows 11 Pro"`, `"version":"24H2"`, `"build":"26100"`} {
		if !strings.Contains(body, want) {
			t.Errorf("windows missing %s in %s", want, body)
		}
	}
}

func post(t *testing.T, s *Server, path, auth, body string) *httptest.ResponseRecorder {
	t.Helper()
	req := httptest.NewRequest(http.MethodPost, path, strings.NewReader(body))
	if auth != "" {
		req.Header.Set("Authorization", auth)
	}
	rec := httptest.NewRecorder()
	s.Handler().ServeHTTP(rec, req)
	return rec
}

const nowJSON = `{"unix": 1796267972}`

func TestClockSyncNeedsTheTokenAndPOST(t *testing.T) {
	var set []int64
	s := NewServer(token, "1", fakeSystem{synced: &set})
	if rec := post(t, s, "/time/sync", "", nowJSON); rec.Code != http.StatusUnauthorized || len(set) != 0 {
		t.Errorf("without the token: %d, set %v", rec.Code, set)
	}
	if rec := get(t, s, "/time/sync", "Bearer "+token); rec.Code != http.StatusMethodNotAllowed || len(set) != 0 {
		t.Errorf("GET: %d, set %v", rec.Code, set)
	}
	if rec := post(t, s, "/time/sync", "Bearer "+token, nowJSON); rec.Code != http.StatusOK || len(set) != 1 || set[0] != 1796267972 || !strings.Contains(rec.Body.String(), `"synced":true`) {
		t.Errorf("POST: %d %s, set %v", rec.Code, rec.Body.String(), set)
	}
}

func TestClockSyncRefusesAnythingButARealDate(t *testing.T) {
	var set []int64
	s := NewServer(token, "1", fakeSystem{synced: &set})
	for _, body := range []string{"", "nonsense", `{}`, `{"unix": 0}`, `{"unix": 12}`, `{"unix": 9999999999}`, `{"unix": "1796267972"}`, `{"unix": -5}`} {
		if rec := post(t, s, "/time/sync", "Bearer "+token, body); rec.Code != http.StatusBadRequest {
			t.Errorf("%q: got %d, want 400", body, rec.Code)
		}
	}
	if len(set) != 0 {
		t.Errorf("the clock was set to %v", set)
	}
}

func TestClockSyncFailureIs500(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{err: errors.New("no privilege")})
	if rec := post(t, s, "/time/sync", "Bearer "+token, nowJSON); rec.Code != http.StatusInternalServerError || !strings.Contains(rec.Body.String(), "no privilege") {
		t.Errorf("%d %s", rec.Code, rec.Body.String())
	}
}

func TestProductNameFixesWindows11(t *testing.T) {
	for _, c := range []struct {
		name  string
		build int
		want  string
	}{
		{"Windows 10 Pro", 26100, "Windows 11 Pro"},
		{"Windows 10 Enterprise LTSC", 22631, "Windows 11 Enterprise LTSC"},
		{"Windows 10 Pro", 19045, "Windows 10 Pro"},
		{"Windows 11 Pro", 26100, "Windows 11 Pro"},
		{"", 0, ""},
	} {
		if got := productName(c.name, c.build); got != c.want {
			t.Errorf("%q build %d: got %q, want %q", c.name, c.build, got, c.want)
		}
	}
}

func TestOtherMethodsAndPathsAreRefused(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{})
	req := httptest.NewRequest(http.MethodPost, "/health", nil)
	req.Header.Set("Authorization", "Bearer "+token)
	rec := httptest.NewRecorder()
	s.Handler().ServeHTTP(rec, req)
	if rec.Code != http.StatusMethodNotAllowed {
		t.Errorf("POST /health: %d", rec.Code)
	}
	if rec := get(t, s, "/nothing", "Bearer "+token); rec.Code != http.StatusNotFound {
		t.Errorf("/nothing: %d", rec.Code)
	}
}

func TestReadToken(t *testing.T) {
	dir := t.TempDir()
	write := func(name, text string) string {
		p := filepath.Join(dir, name)
		if err := os.WriteFile(p, []byte(text), 0o600); err != nil {
			t.Fatal(err)
		}
		return p
	}
	if got, err := readToken(write("ok", token+"\r\n")); err != nil || got != token {
		t.Errorf("got %q, %v", got, err)
	}
	if _, err := readToken(write("empty", "\n")); err == nil {
		t.Error("an empty token file must be refused")
	}
	if _, err := readToken(write("short", "abc")); err == nil {
		t.Error("a short token must be refused")
	}
	if _, err := readToken(filepath.Join(dir, "missing")); err == nil {
		t.Error("a missing token file must be refused")
	}
}

func TestIsRDPStation(t *testing.T) {
	for name, want := range map[string]bool{"RDP-Tcp#12": true, "rdp-tcp#0": true, "RDP-Tcp": false, "Console": false, "Services": false, "": false} {
		if got := isRDPStation(name); got != want {
			t.Errorf("%q: got %v, want %v", name, got, want)
		}
	}
}
