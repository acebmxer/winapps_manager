package main

import (
	"bytes"
	"crypto/sha1"
	_ "embed"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"sort"
	"strings"
)

// The scripts that run inside Windows (see system_windows.go). icons.ps1 draws
// icons and goes in front of the others; store_apps.ps1 lists the Store apps.
//
//go:embed icons.ps1
var iconsScript string

//go:embed store_apps.ps1
var storeAppsScript string

//go:embed scan_apps.ps1
var startMenuScript string

//go:embed file_icon.ps1
var fileIconScript string

// scanAppsScript lists the programs in the Start menu and the Store apps, with
// their icons.
var scanAppsScript = iconsScript + "\n" + storeAppsScript + "\n" + startMenuScript

// fileIconFullScript draws the icon of one program.
var fileIconFullScript = iconsScript + "\n" + fileIconScript

// RawApp is one Start menu shortcut or Store app as the scan found it.
type RawApp struct {
	Name    string `json:"name"`
	Path    string `json:"path"`
	Args    string `json:"args"`
	WorkDir string `json:"workdir"`
	// Source is "store" for a Store app; anything else is a Start menu shortcut.
	Source string `json:"source"`
	// Icon is a PNG picture, or empty when the program has none.
	Icon []byte `json:"icon"`
}

// App is one program the app on the host can open in its own window.
type App struct {
	// ID is the same from one scan to the next, so favourites and counts stay.
	ID      string `json:"id"`
	Name    string `json:"name"`
	Path    string `json:"path"`
	Args    string `json:"args"`
	WorkDir string `json:"workdir"`
	// Source says where the app comes from: "windows" for the Start menu,
	// "store" for the Microsoft Store.
	Source string `json:"source"`
}

// appID is a short stable name for an app. It comes from the name only, so a
// program that moves (a new version in a new folder) keeps its favourite star.
func appID(parts ...string) string {
	sum := sha1.Sum([]byte(strings.ToLower(strings.Join(parts, "\x00"))))
	return hex.EncodeToString(sum[:8])
}

// isUninstaller says whether a shortcut only removes a program.
func isUninstaller(name, path string) bool {
	file := strings.ToLower(path[strings.LastIndexAny(path, `\/`)+1:])
	return strings.Contains(strings.ToLower(name), "uninstall") || strings.HasPrefix(file, "unins")
}

// sourceOf is where a scanned app comes from: "store" or "windows".
func sourceOf(f RawApp) string {
	if f.Source == "store" {
		return "store"
	}
	return "windows"
}

// cleanApps turns what a scan found into the list the host gets: no
// uninstallers, one entry for each name (the first shortcut found; a Start menu
// shortcut before a Store app), sorted by name, each with an ID. Icons are
// returned by ID.
func cleanApps(found []RawApp) ([]App, map[string][]byte) {
	sorted := append([]RawApp(nil), found...)
	sort.SliceStable(sorted, func(i, j int) bool {
		a, b := strings.ToLower(sorted[i].Name), strings.ToLower(sorted[j].Name)
		if a != b {
			return a < b
		}
		if si, sj := sourceOf(sorted[i]), sourceOf(sorted[j]); si != sj {
			return si == "windows"
		}
		return strings.ToLower(sorted[i].Path) < strings.ToLower(sorted[j].Path)
	})
	apps := make([]App, 0, len(sorted))
	icons := make(map[string][]byte)
	seen := make(map[string]bool)
	for _, f := range sorted {
		name := strings.TrimSpace(f.Name)
		if name == "" || strings.TrimSpace(f.Path) == "" || isUninstaller(name, f.Path) {
			continue
		}
		id := appID(name)
		if seen[id] {
			continue
		}
		seen[id] = true
		apps = append(apps, App{ID: id, Name: name, Path: f.Path, Args: f.Args, WorkDir: f.WorkDir, Source: sourceOf(f)})
		if len(f.Icon) > 0 {
			icons[id] = f.Icon
		}
	}
	return apps, icons
}

// parseScan reads what scan_apps.ps1 printed.
func parseScan(out []byte) ([]RawApp, error) {
	raw, err := base64.StdEncoding.DecodeString(string(bytes.TrimSpace(out)))
	if err != nil {
		return nil, errors.New("the app list was not readable")
	}
	var found []RawApp
	if err := json.Unmarshal(raw, &found); err != nil {
		return nil, fmt.Errorf("the app list was not readable: %v", err)
	}
	return found, nil
}

// parseIcon reads what file_icon.ps1 printed: a PNG as base64, or nothing when
// the file has no icon (then there are no bytes and no error).
func parseIcon(out []byte) ([]byte, error) {
	text := bytes.TrimSpace(out)
	if len(text) == 0 {
		return nil, nil
	}
	png, err := base64.StdEncoding.DecodeString(string(text))
	if err != nil {
		return nil, errors.New("the icon was not readable")
	}
	return png, nil
}
