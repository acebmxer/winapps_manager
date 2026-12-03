package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

type fakeSystem struct {
	metrics Metrics
	rdp     bool
	err     error
	synced  *[]int64
	// found is what a scan of the Start menu returns; scans counts the scans.
	found []RawApp
	scans *int
	// icon is what drawing a file's icon returns; iconPaths records the paths asked for.
	icon      []byte
	iconPaths *[]string
	// updates records the programs ApplyUpdate was given.
	updates *[][]byte
}

func (f fakeSystem) ApplyUpdate(exe []byte) error {
	if f.updates != nil {
		*f.updates = append(*f.updates, exe)
	}
	return f.err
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

func (f fakeSystem) FileIcon(path string) ([]byte, error) {
	if f.iconPaths != nil {
		*f.iconPaths = append(*f.iconPaths, path)
	}
	return f.icon, f.err
}

func (f fakeSystem) ScanApps() ([]RawApp, error) {
	if f.scans != nil {
		*f.scans++
	}
	return f.found, f.err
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
	for _, path := range []string{"/health", "/version", "/metrics", "/rdp/status", "/windows", "/apps", "/icon?id=x", `/icon/file?path=C:%5Cx.exe`} {
		for _, auth := range []string{"", "Bearer ", "Bearer wrong", token, "Basic " + token, "Bearer " + token + "x"} {
			if rec := get(t, s, path, auth); rec.Code != http.StatusUnauthorized {
				t.Errorf("%s with %q: got %d, want 401", path, auth, rec.Code)
			}
		}
		// An icon that does not exist is a 404, but still answered.
		if rec := get(t, s, path, "Bearer "+token); rec.Code != http.StatusOK && !strings.HasPrefix(path, "/icon") {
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

var png = []byte("\x89PNG\r\n\x1a\nfake")

func sampleScan() []RawApp {
	return []RawApp{
		{Name: "Notepad", Path: `C:\Windows\notepad.exe`, Icon: png},
		{Name: "Calculator", Path: `C:\Windows\System32\calc.exe`},
		{Name: "Uninstall Tool", Path: `C:\Tool\remove.exe`},
		{Name: "Tool", Path: `C:\Tool\unins000.exe`},
		{Name: "notepad", Path: `D:\Other\notepad.exe`},
		{Name: "  ", Path: `C:\x.exe`},
		{Name: "No target", Path: ""},
	}
}

func TestAppsAreCleanedSortedAndGiveAnID(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{found: sampleScan()})
	rec := get(t, s, "/apps", "Bearer "+token)
	var got struct{ Apps []App }
	if err := json.Unmarshal(rec.Body.Bytes(), &got); err != nil || rec.Code != http.StatusOK {
		t.Fatalf("%d %v %s", rec.Code, err, rec.Body.String())
	}
	var names []string
	for _, a := range got.Apps {
		names = append(names, a.Name)
		if len(a.ID) != 16 || a.Source != "windows" {
			t.Errorf("%+v", a)
		}
	}
	// Uninstallers, nameless and target-less shortcuts are gone; the two
	// Notepads are one app (the first, by path).
	if strings.Join(names, ",") != "Calculator,Notepad" {
		t.Errorf("got %v", names)
	}
	if got.Apps[1].Path != `C:\Windows\notepad.exe` {
		t.Errorf("the wrong Notepad was kept: %+v", got.Apps[1])
	}
	if strings.Contains(rec.Body.String(), "icon") || strings.Contains(rec.Body.String(), "PNG") {
		t.Errorf("the list carries icons: %s", rec.Body.String())
	}
}

func TestAppIDsStayTheSameWhenAProgramMoves(t *testing.T) {
	a := appID("Discord")
	if a != appID("discord") || a == appID("Discord 2") || len(a) != 16 {
		t.Errorf("unexpected ids %s %s", a, appID("Discord 2"))
	}
}

func TestAnswersCarryTheirLength(t *testing.T) {
	// Without a length Go sends big answers in chunks, which the host does not read.
	s := NewServer(token, "1", fakeSystem{found: sampleScan()})
	list := get(t, s, "/apps", "Bearer "+token)
	if list.Header().Get("Content-Length") != strconv.Itoa(list.Body.Len()) {
		t.Errorf("list length %q for %d bytes", list.Header().Get("Content-Length"), list.Body.Len())
	}
	id := appID("Notepad")
	icon := get(t, s, "/icon?id="+id, "Bearer "+token)
	if icon.Code != http.StatusOK || icon.Header().Get("Content-Type") != "image/png" || !bytes.Equal(icon.Body.Bytes(), png) || icon.Header().Get("Content-Length") != strconv.Itoa(len(png)) {
		t.Errorf("icon: %d %q %q", icon.Code, icon.Header().Get("Content-Type"), icon.Body.String())
	}
}

func TestIconsOfUnknownAppsAndAppsWithoutOneAre404(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{found: sampleScan()})
	get(t, s, "/apps", "Bearer "+token)
	for _, id := range []string{"", "nothing", appID("Calculator")} {
		if rec := get(t, s, "/icon?id="+id, "Bearer "+token); rec.Code != http.StatusNotFound {
			t.Errorf("id %q: %d", id, rec.Code)
		}
	}
}

func TestTheStartMenuIsScannedOnceUntilRefreshIsAsked(t *testing.T) {
	scans := 0
	s := NewServer(token, "1", fakeSystem{found: sampleScan(), scans: &scans})
	get(t, s, "/apps", "Bearer "+token)
	get(t, s, "/apps", "Bearer "+token)
	get(t, s, "/apps?refresh=0", "Bearer "+token)
	if scans != 1 {
		t.Errorf("scanned %d times, want 1", scans)
	}
	get(t, s, "/apps?refresh=1", "Bearer "+token)
	if scans != 2 {
		t.Errorf("scanned %d times, want 2", scans)
	}
}

func TestAFailedScanIsAnErrorAndKeepsTheOldList(t *testing.T) {
	fake := fakeSystem{found: sampleScan()}
	s := NewServer(token, "1", fake)
	get(t, s, "/apps", "Bearer "+token)
	s.system = fakeSystem{err: errors.New("powershell is gone")}
	rec := get(t, s, "/apps?refresh=1", "Bearer "+token)
	if rec.Code != http.StatusInternalServerError || !strings.Contains(rec.Body.String(), "powershell is gone") {
		t.Errorf("%d %s", rec.Code, rec.Body.String())
	}
	if rec := get(t, s, "/apps", "Bearer "+token); rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), "Notepad") {
		t.Errorf("the old list is gone: %d %s", rec.Code, rec.Body.String())
	}
}

func TestParseScanReadsBase64JSONWithIconsAndNonASCIINames(t *testing.T) {
	json := `[{"name":"Größe ändern","path":"C:\\a.exe","args":"-x","workdir":"C:\\","icon":"` + base64.StdEncoding.EncodeToString(png) + `"}]`
	got, err := parseScan([]byte(base64.StdEncoding.EncodeToString([]byte(json)) + "\r\n"))
	if err != nil || len(got) != 1 || got[0].Name != "Größe ändern" || !bytes.Equal(got[0].Icon, png) || got[0].Args != "-x" {
		t.Errorf("%+v %v", got, err)
	}
	if got, err := parseScan([]byte(base64.StdEncoding.EncodeToString([]byte("[]")))); err != nil || len(got) != 0 {
		t.Errorf("an empty list: %v %v", got, err)
	}
	for _, bad := range []string{"", "!!!", base64.StdEncoding.EncodeToString([]byte("not json"))} {
		if _, err := parseScan([]byte(bad)); err == nil {
			t.Errorf("%q should be refused", bad)
		}
	}
}

func TestStoreAppsAreListedWithTheirSourceAndAStartMenuShortcutWinsOnTheSameName(t *testing.T) {
	found := []RawApp{
		{Name: "Calculator", Path: `C:\Windows\explorer.exe`, Args: `shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`, Source: "store", Icon: png},
		{Name: "Photos", Path: `C:\Windows\explorer.exe`, Args: `shell:AppsFolder\Microsoft.Windows.Photos_8wekyb3d8bbwe!App`, Source: "store"},
		{Name: "Photos", Path: `C:\Tools\photos.exe`, Source: "windows"},
		{Name: "Notepad", Path: `C:\Windows\notepad.exe`},
	}
	apps, icons := cleanApps(found)
	var got []string
	for _, a := range apps {
		got = append(got, a.Name+"|"+a.Source+"|"+a.Path)
	}
	want := `Calculator|store|C:\Windows\explorer.exe,Notepad|windows|C:\Windows\notepad.exe,Photos|windows|C:\Tools\photos.exe`
	if strings.Join(got, ",") != want {
		t.Errorf("got %v", got)
	}
	if apps[0].Args != `shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App` || !bytes.Equal(icons[apps[0].ID], png) {
		t.Errorf("the Store app lost its way to open or its icon: %+v", apps[0])
	}
	// An unknown source is a Start menu shortcut, never something the host treats specially.
	if apps, _ := cleanApps([]RawApp{{Name: "X", Path: `C:\x.exe`, Source: "custom"}}); apps[0].Source != "windows" {
		t.Errorf("source %q", apps[0].Source)
	}
}

func TestParseScanKeepsTheSource(t *testing.T) {
	json := `[{"name":"Calculator","path":"C:\\Windows\\explorer.exe","args":"shell:AppsFolder\\X!App","workdir":"","icon":null,"source":"store"}]`
	got, err := parseScan([]byte(base64.StdEncoding.EncodeToString([]byte(json))))
	if err != nil || len(got) != 1 || got[0].Source != "store" || got[0].Icon != nil {
		t.Errorf("%+v %v", got, err)
	}
}

func TestAFileIconIsDrawnForTheGivenPath(t *testing.T) {
	var asked []string
	s := NewServer(token, "1", fakeSystem{icon: png, iconPaths: &asked})
	path := `C:\Program Files\My App\100% app & co.exe`
	rec := get(t, s, "/icon/file?path="+url.QueryEscape(path), "Bearer "+token)
	if rec.Code != http.StatusOK || rec.Header().Get("Content-Type") != "image/png" || !bytes.Equal(rec.Body.Bytes(), png) || rec.Header().Get("Content-Length") != strconv.Itoa(len(png)) {
		t.Errorf("%d %q %q", rec.Code, rec.Header().Get("Content-Type"), rec.Body.String())
	}
	if len(asked) != 1 || asked[0] != path {
		t.Errorf("asked for %q", asked)
	}
}

func TestAFileIconNeedsARealPath(t *testing.T) {
	var asked []string
	s := NewServer(token, "1", fakeSystem{icon: png, iconPaths: &asked})
	for _, query := range []string{"", "path=", "path=a%0Ab", "path=a%0Db", "path=a%00b", "path=" + strings.Repeat("x", maxPathLength+1)} {
		if rec := get(t, s, "/icon/file?"+query, "Bearer "+token); rec.Code != http.StatusBadRequest {
			t.Errorf("%.30q: %d", query, rec.Code)
		}
	}
	if len(asked) != 0 {
		t.Errorf("a refused path reached Windows: %q", asked)
	}
}

func TestAFileWithoutAnIconIs404AndAFailureIs500(t *testing.T) {
	s := NewServer(token, "1", fakeSystem{})
	if rec := get(t, s, "/icon/file?path=C:%5Cx.exe", "Bearer "+token); rec.Code != http.StatusNotFound {
		t.Errorf("no icon: %d", rec.Code)
	}
	s = NewServer(token, "1", fakeSystem{err: errors.New("powershell is gone")})
	if rec := get(t, s, "/icon/file?path=C:%5Cx.exe", "Bearer "+token); rec.Code != http.StatusInternalServerError || !strings.Contains(rec.Body.String(), "powershell is gone") {
		t.Errorf("failure: %d %s", rec.Code, rec.Body.String())
	}
}

func TestParseIcon(t *testing.T) {
	if got, err := parseIcon([]byte(base64.StdEncoding.EncodeToString(png) + "\r\n")); err != nil || !bytes.Equal(got, png) {
		t.Errorf("%v %v", got, err)
	}
	if got, err := parseIcon([]byte(" \r\n")); err != nil || got != nil {
		t.Errorf("no icon: %v %v", got, err)
	}
	if _, err := parseIcon([]byte("!!!")); err == nil {
		t.Error("garbage should be refused")
	}
}

func TestTheScriptsAreJoinedInTheOrderTheyNeed(t *testing.T) {
	order := func(script string, names ...string) {
		t.Helper()
		last := -1
		for _, n := range names {
			at := strings.Index(script, n)
			if at < 0 || at < last {
				t.Errorf("%q is missing or out of order", n)
			}
			last = at
		}
	}
	order(scanAppsScript, "function Get-IconFromFile", "function Get-StoreApps", "Get-StoreApps)", "ConvertTo-Json")
	order(fileIconFullScript, "function Get-IconFromFile", "WAM_ICON_PATH")
	if strings.Contains(fileIconFullScript, "Get-StoreApps") {
		t.Error("drawing one icon does not need the Store scan")
	}
}

func sha(b []byte) string {
	sum := sha256.Sum256(b)
	return hex.EncodeToString(sum[:])
}

// postUpdate sends `body` to /update with the given hash header.
func postUpdate(t *testing.T, s *Server, auth, hash string, body []byte) *httptest.ResponseRecorder {
	t.Helper()
	req := httptest.NewRequest(http.MethodPost, "/update", bytes.NewReader(body))
	if auth != "" {
		req.Header.Set("Authorization", auth)
	}
	if hash != "" {
		req.Header.Set("X-Sha256", hash)
	}
	rec := httptest.NewRecorder()
	s.Handler().ServeHTTP(rec, req)
	return rec
}

func updateServer(system fakeSystem) (*Server, chan struct{}) {
	exited := make(chan struct{}, 1)
	s := NewServer(token, "1", system)
	s.exit = func() { exited <- struct{}{} }
	return s, exited
}

func TestAnUpdateIsAppliedThenTheProgramExits(t *testing.T) {
	var got [][]byte
	s, exited := updateServer(fakeSystem{updates: &got})
	exe := []byte("MZ a new program")
	rec := postUpdate(t, s, "Bearer "+token, sha(exe), exe)
	if rec.Code != http.StatusOK || !strings.Contains(rec.Body.String(), `"updating":true`) {
		t.Fatalf("%d %s", rec.Code, rec.Body.String())
	}
	if len(got) != 1 || !bytes.Equal(got[0], exe) {
		t.Errorf("ApplyUpdate was given %q", got)
	}
	select {
	case <-exited:
	case <-time.After(2 * time.Second):
		t.Error("the program did not exit after the update")
	}
}

func TestAnUpdateNeedsTheToken(t *testing.T) {
	var got [][]byte
	s, _ := updateServer(fakeSystem{updates: &got})
	exe := []byte("MZ x")
	if rec := postUpdate(t, s, "", sha(exe), exe); rec.Code != http.StatusUnauthorized || len(got) != 0 {
		t.Errorf("%d, applied %d", rec.Code, len(got))
	}
}

func TestABadUpdateIsRefusedAndNothingIsApplied(t *testing.T) {
	var got [][]byte
	s, exited := updateServer(fakeSystem{updates: &got})
	exe := []byte("MZ good")
	other := []byte("MZ other")
	for name, c := range map[string]struct {
		hash string
		body []byte
	}{
		"no hash":             {"", exe},
		"short hash":          {"abc", exe},
		"a different program": {sha(other), exe},
		"not a program":       {sha([]byte("text")), []byte("text")},
		"empty":               {sha(nil), nil},
	} {
		if rec := postUpdate(t, s, "Bearer "+token, c.hash, c.body); rec.Code != http.StatusBadRequest {
			t.Errorf("%s: %d", name, rec.Code)
		}
	}
	if len(got) != 0 {
		t.Errorf("applied %d times", len(got))
	}
	select {
	case <-exited:
		t.Error("the program exited after a refused update")
	case <-time.After(100 * time.Millisecond):
	}
}

func TestAnUpdateTooLargeIsRefused(t *testing.T) {
	s, _ := updateServer(fakeSystem{})
	big := append([]byte("MZ"), make([]byte, maxUpdate)...)
	if rec := postUpdate(t, s, "Bearer "+token, sha(big), big); rec.Code != http.StatusBadRequest {
		t.Errorf("%d", rec.Code)
	}
}

func TestAFailedUpdateIs500AndTheProgramKeepsRunning(t *testing.T) {
	s, exited := updateServer(fakeSystem{err: errors.New("disk full")})
	exe := []byte("MZ x")
	if rec := postUpdate(t, s, "Bearer "+token, sha(exe), exe); rec.Code != http.StatusInternalServerError || !strings.Contains(rec.Body.String(), "disk full") {
		t.Errorf("%d %s", rec.Code, rec.Body.String())
	}
	select {
	case <-exited:
		t.Error("the program exited after a failed update")
	case <-time.After(100 * time.Millisecond):
	}
}

func TestVersionReportsTheProgramsHash(t *testing.T) {
	s := NewServer(token, "1.2.3", fakeSystem{})
	if body := get(t, s, "/version", "Bearer "+token).Body.String(); strings.Contains(body, "sha256") {
		t.Errorf("a hash without being given one: %s", body)
	}
	s.WithExecutableHash("abc123")
	if body := get(t, s, "/version", "Bearer "+token).Body.String(); !strings.Contains(body, `"sha256":"abc123"`) || !strings.Contains(body, `"version":"1.2.3"`) {
		t.Errorf("%s", body)
	}
}

func TestFileHash(t *testing.T) {
	path := filepath.Join(t.TempDir(), "p.exe")
	if err := os.WriteFile(path, []byte("MZ x"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got, err := fileHash(path); err != nil || got != sha([]byte("MZ x")) {
		t.Errorf("%q %v", got, err)
	}
	if _, err := fileHash(path + ".missing"); err == nil {
		t.Error("a missing file has no hash")
	}
}
