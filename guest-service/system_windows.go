//go:build windows

package main

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"sync"
	"syscall"
	"time"
	"unsafe"
)

var (
	kernel32                = syscall.NewLazyDLL("kernel32.dll")
	wtsapi32                = syscall.NewLazyDLL("wtsapi32.dll")
	procGlobalMemoryStatus  = kernel32.NewProc("GlobalMemoryStatusEx")
	procGetSystemTimes      = kernel32.NewProc("GetSystemTimes")
	procGetDiskFreeSpaceExW = kernel32.NewProc("GetDiskFreeSpaceExW")
	procWTSEnumSessions     = wtsapi32.NewProc("WTSEnumerateSessionsW")
	procWTSFreeMemory       = wtsapi32.NewProc("WTSFreeMemory")
)

type memoryStatusEx struct {
	Length               uint32
	MemoryLoad           uint32
	TotalPhys            uint64
	AvailPhys            uint64
	TotalPageFile        uint64
	AvailPageFile        uint64
	TotalVirtual         uint64
	AvailVirtual         uint64
	AvailExtendedVirtual uint64
}

// wtsSessionInfo is WTS_SESSION_INFOW.
type wtsSessionInfo struct {
	SessionID      uint32
	WinStationName *uint16
	State          uint32
}

const wtsActive = 0

type windowsSystem struct {
	mu                             sync.Mutex
	lastIdle, lastKernel, lastUser uint64
}

func newSystem() System { return &windowsSystem{} }

func fileTime(ft syscall.Filetime) uint64 {
	return uint64(ft.HighDateTime)<<32 | uint64(ft.LowDateTime)
}

func systemTimes() (idle, kernel, user uint64, err error) {
	var i, k, u syscall.Filetime
	r, _, e := procGetSystemTimes.Call(uintptr(unsafe.Pointer(&i)), uintptr(unsafe.Pointer(&k)), uintptr(unsafe.Pointer(&u)))
	if r == 0 {
		return 0, 0, 0, e
	}
	return fileTime(i), fileTime(k), fileTime(u), nil
}

// cpuPercent is the share of processor time spent working since the last call
// (or over a short wait on the first call). Kernel time includes idle time.
func (s *windowsSystem) cpuPercent() (float64, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.lastKernel == 0 {
		idle, kernel, user, err := systemTimes()
		if err != nil {
			return 0, err
		}
		s.lastIdle, s.lastKernel, s.lastUser = idle, kernel, user
		time.Sleep(250 * time.Millisecond)
	}
	idle, kernel, user, err := systemTimes()
	if err != nil {
		return 0, err
	}
	dIdle, dKernel, dUser := idle-s.lastIdle, kernel-s.lastKernel, user-s.lastUser
	s.lastIdle, s.lastKernel, s.lastUser = idle, kernel, user
	total := dKernel + dUser
	if total == 0 {
		return 0, nil
	}
	return float64(total-dIdle) * 100 / float64(total), nil
}

// cpuMHz reads the processor's speed from the registry (0 when unknown).
func cpuMHz() int {
	key, err := syscall.UTF16PtrFromString(`HARDWARE\DESCRIPTION\System\CentralProcessor\0`)
	if err != nil {
		return 0
	}
	var h syscall.Handle
	if syscall.RegOpenKeyEx(syscall.HKEY_LOCAL_MACHINE, key, 0, syscall.KEY_READ, &h) != nil {
		return 0
	}
	defer syscall.RegCloseKey(h)
	name, _ := syscall.UTF16PtrFromString("~MHz")
	var value, size uint32 = 0, 4
	var kind uint32
	if syscall.RegQueryValueEx(h, name, nil, &kind, (*byte)(unsafe.Pointer(&value)), &size) != nil {
		return 0
	}
	return int(value)
}

func (s *windowsSystem) Metrics() (Metrics, error) {
	var m Metrics
	cpu, err := s.cpuPercent()
	if err != nil {
		return m, err
	}
	m.CPUPercent = cpu
	m.CPUMHz = cpuMHz()

	mem := memoryStatusEx{Length: uint32(unsafe.Sizeof(memoryStatusEx{}))}
	if r, _, e := procGlobalMemoryStatus.Call(uintptr(unsafe.Pointer(&mem))); r == 0 {
		return m, e
	}
	m.RAMTotalMB = mem.TotalPhys >> 20
	m.RAMUsedMB = (mem.TotalPhys - mem.AvailPhys) >> 20

	root, _ := syscall.UTF16PtrFromString(`C:\`)
	var avail, total, free uint64
	if r, _, e := procGetDiskFreeSpaceExW.Call(uintptr(unsafe.Pointer(root)), uintptr(unsafe.Pointer(&avail)), uintptr(unsafe.Pointer(&total)), uintptr(unsafe.Pointer(&free))); r == 0 {
		return m, e
	}
	const gb = 1 << 30
	m.DiskTotalGB = float64(total) / gb
	m.DiskUsedGB = float64(total-free) / gb
	return m, nil
}

// RDPConnected is true when a Remote Desktop session (a "RDP-Tcp#..." window
// station) is in the active state. This reads the session list through the
// Windows API, so it does not depend on the language of the system.
func (s *windowsSystem) RDPConnected() (bool, error) {
	var info *wtsSessionInfo
	var count uint32
	r, _, e := procWTSEnumSessions.Call(0, 0, 1, uintptr(unsafe.Pointer(&info)), uintptr(unsafe.Pointer(&count)))
	if r == 0 {
		if e == nil {
			e = errors.New("WTSEnumerateSessions failed")
		}
		return false, e
	}
	defer procWTSFreeMemory.Call(uintptr(unsafe.Pointer(info)))
	sessions := unsafe.Slice(info, count)
	for _, sess := range sessions {
		if sess.State == wtsActive && isRDPStation(syscall.UTF16ToString(utf16At(sess.WinStationName))) {
			return true, nil
		}
	}
	return false, nil
}

// utf16At reads a NUL-terminated UTF-16 string that Windows owns.
func utf16At(p *uint16) []uint16 {
	if p == nil {
		return nil
	}
	var out []uint16
	for ptr := unsafe.Pointer(p); ; ptr = unsafe.Add(ptr, 2) {
		c := *(*uint16)(ptr)
		if c == 0 {
			return out
		}
		out = append(out, c)
	}
}

// regString reads a text value under HKEY_LOCAL_MACHINE ("" when it is missing).
func regString(path, name string) string {
	key, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return ""
	}
	var h syscall.Handle
	if syscall.RegOpenKeyEx(syscall.HKEY_LOCAL_MACHINE, key, 0, syscall.KEY_READ, &h) != nil {
		return ""
	}
	defer syscall.RegCloseKey(h)
	value, _ := syscall.UTF16PtrFromString(name)
	var kind, size uint32
	if syscall.RegQueryValueEx(h, value, nil, &kind, nil, &size) != nil || size == 0 {
		return ""
	}
	buf := make([]uint16, size/2+1)
	if syscall.RegQueryValueEx(h, value, nil, &kind, (*byte)(unsafe.Pointer(&buf[0])), &size) != nil {
		return ""
	}
	return syscall.UTF16ToString(buf)
}

func (s *windowsSystem) WindowsInfo() (WindowsInfo, error) {
	const path = `SOFTWARE\Microsoft\Windows NT\CurrentVersion`
	build := regString(path, "CurrentBuild")
	version := regString(path, "DisplayVersion")
	if version == "" {
		version = regString(path, "ReleaseId")
	}
	n, _ := strconv.Atoi(build)
	return WindowsInfo{Product: productName(regString(path, "ProductName"), n), Version: version, Build: build}, nil
}

// SyncClock sets the clock with PowerShell's Set-Date, which also turns on the
// privilege that changing the time needs. The number is formatted here from an
// integer, so nothing the caller sent reaches the command line as text.
func (s *windowsSystem) SyncClock(unix int64) error {
	script := "Set-Date -Date ([DateTimeOffset]::FromUnixTimeSeconds(" + strconv.FormatInt(unix, 10) + ")).LocalDateTime | Out-Null"
	cmd := exec.Command("powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script)
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
	if out, err := cmd.CombinedOutput(); err != nil {
		return errors.New(string(out))
	}
	return nil
}

// scanTimeout is how long the scan of the Start menu and the Store may take.
// A machine with a few hundred shortcuts and packages needs about twenty seconds.
const scanTimeout = 100 * time.Second

// iconTimeout is how long drawing the icon of one program may take.
const iconTimeout = 20 * time.Second

// runScript runs a PowerShell script and returns what it printed. The script is
// written to a file with a byte order mark, which makes PowerShell 5 read it as
// UTF-8 (a name in any language survives). `env` is added to the environment.
func runScript(script string, timeout time.Duration, env ...string) ([]byte, error) {
	dir := filepath.Join(os.Getenv("ProgramData"), "WinApps-Manager")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, err
	}
	file, err := os.CreateTemp(dir, "run-*.ps1")
	if err != nil {
		return nil, err
	}
	defer os.Remove(file.Name())
	if _, err := file.WriteString("\ufeff" + script); err != nil {
		file.Close()
		return nil, err
	}
	if err := file.Close(); err != nil {
		return nil, err
	}

	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, "powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", file.Name())
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
	cmd.Env = append(os.Environ(), env...)
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	if err := cmd.Run(); err != nil {
		return nil, fmt.Errorf("%v %s", err, bytes.TrimSpace(stderr.Bytes()))
	}
	return stdout.Bytes(), nil
}

// ScanApps runs the scan and reads its answer: JSON, as UTF-8 text, as base64
// (so no code page can garble a name).
func (s *windowsSystem) ScanApps() ([]RawApp, error) {
	out, err := runScript(scanAppsScript, scanTimeout)
	if err != nil {
		return nil, fmt.Errorf("listing the apps failed: %v", err)
	}
	return parseScan(out)
}

// FileIcon draws the icon of the program at path. The path goes to the script
// in an environment variable, so it is never part of the script's text.
func (s *windowsSystem) FileIcon(path string) ([]byte, error) {
	out, err := runScript(fileIconFullScript, iconTimeout, "WAM_ICON_PATH="+path)
	if err != nil {
		return nil, fmt.Errorf("drawing the icon failed: %v", err)
	}
	return parseIcon(out)
}
