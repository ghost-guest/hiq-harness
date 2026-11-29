package main

import (
	"strings"
	"testing"
)

func TestBeaconEnvironmentIsLocalOnly(t *testing.T) {
	env := beaconEnvironment(
		[]string{"HOME=/Users/owner", "USERPROFILE=C:\\Users\\owner", "BEACON_TELEMETRY=1", "PATH=/bin"},
		"/tmp/hiq-beacon/home",
		"/tmp/hiq-beacon/runtime.jsonl",
	)
	values := map[string]string{}
	for _, item := range env {
		key, value, ok := strings.Cut(item, "=")
		if ok {
			values[key] = value
		}
	}
	if values["HOME"] != "/tmp/hiq-beacon/home" {
		t.Fatalf("HOME = %q", values["HOME"])
	}
	if values["USERPROFILE"] != "/tmp/hiq-beacon/home" {
		t.Fatalf("USERPROFILE = %q", values["USERPROFILE"])
	}
	if values["BEACON_ENDPOINT_LOG"] != "/tmp/hiq-beacon/runtime.jsonl" {
		t.Fatalf("BEACON_ENDPOINT_LOG = %q", values["BEACON_ENDPOINT_LOG"])
	}
	if values["BEACON_TELEMETRY"] != "0" {
		t.Fatalf("BEACON_TELEMETRY = %q", values["BEACON_TELEMETRY"])
	}
	if values["PATH"] != "/bin" {
		t.Fatalf("PATH = %q", values["PATH"])
	}
}
