package main

import "strings"

// isRDPStation says whether a Windows window-station name belongs to a
// Remote Desktop session ("RDP-Tcp#12"), as opposed to the console or the
// listener ("Services", "Console", "RDP-Tcp").
func isRDPStation(name string) bool {
	return strings.HasPrefix(strings.ToLower(name), "rdp-tcp#")
}

// productName fixes the name Windows 11 still carries in the registry: it
// reports "Windows 10 ..." there, and tells the two apart only by build number.
func productName(name string, build int) string {
	if build >= 22000 {
		return strings.Replace(name, "Windows 10", "Windows 11", 1)
	}
	return name
}
