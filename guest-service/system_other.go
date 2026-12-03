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
