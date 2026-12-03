//go:build !windows

package main

import "errors"

// On anything but Windows there is nothing real to measure; this exists so the
// program builds and its tests run on the developer's computer.
type otherSystem struct{}

func newSystem() System { return otherSystem{} }

func (otherSystem) Metrics() (Metrics, error) {
	return Metrics{}, errors.New("metrics are only available on Windows")
}

func (otherSystem) RDPConnected() (bool, error) {
	return false, errors.New("remote desktop status is only available on Windows")
}

func (otherSystem) WindowsInfo() (WindowsInfo, error) {
	return WindowsInfo{}, errors.New("Windows information is only available on Windows")
}

func (otherSystem) SyncClock(int64) error {
	return errors.New("the clock can only be synced on Windows")
}

func (otherSystem) ScanApps() ([]RawApp, error) {
	return nil, errors.New("apps can only be listed on Windows")
}

func (otherSystem) FileIcon(string) ([]byte, error) {
	return nil, errors.New("icons can only be drawn on Windows")
}

func (otherSystem) ApplyUpdate([]byte) error {
	return errors.New("the guest service can only be updated on Windows")
}

func cleanUpAfterUpdate() {}
