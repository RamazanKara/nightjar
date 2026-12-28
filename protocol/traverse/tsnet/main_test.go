// SPDX-License-Identifier: GPL-3.0-only
package main

import (
	"context"
	"encoding/binary"
	"encoding/pem"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"runtime/cgo"
	"testing"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tstest/integration"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/logger"
)

func TestURLs(t *testing.T) {
	for _, s := range []string{"http://example.org", "https://", "https://user@example.org", "file:///tmp/login"} {
		if validURL(s) {
			t.Errorf("accepted %q", s)
		}
	}
	if !validURL("https://example.org:8443/path") {
		t.Fatal("custom controller rejected")
	}
}

func TestPath(t *testing.T) {
	p := &ipnstate.PeerStatus{Relay: "home"}
	if peerPath(p) != 0 {
		t.Fatal("idle is not relayed")
	}
	p.Active = true
	if peerPath(p) != 3 {
		t.Fatal("missing DERP")
	}
	p.PeerRelay = "peer"
	if peerPath(p) != 2 {
		t.Fatal("missing peer relay")
	}
	p.CurAddr = "direct"
	if peerPath(p) != 2 {
		t.Fatal("peer relay takes precedence over a recorded address")
	}
	p.PeerRelay = ""
	if peerPath(p) != 1 {
		t.Fatal("missing direct")
	}
}

func TestHealth(t *testing.T) {
	bound := netip.MustParseAddr("100.64.0.1")
	status := &ipnstate.Status{
		BackendState: "Running",
		HaveNodeKey:  true,
		TailscaleIPs: []netip.Addr{bound},
		Self:         &ipnstate.PeerStatus{InNetworkMap: true, Online: true},
	}
	if !keepBinding(status, bound) {
		t.Fatal("running provider rejected")
	}
	status.Self.Online = false
	for range 4 {
		if !keepBinding(status, bound) {
			t.Fatal("controller loss invalidated a valid binding")
		}
	}
	for _, partial := range []*ipnstate.Status{
		nil, {BackendState: "Starting"}, {BackendState: "Running", HaveNodeKey: true},
	} {
		if !keepBinding(partial, bound) {
			t.Fatal("incomplete telemetry invalidated an existing session")
		}
	}
	for name, invalidate := range map[string]func(*ipnstate.Status){
		"login":           func(s *ipnstate.Status) { s.BackendState = "NeedsLogin" },
		"reauthorization": func(s *ipnstate.Status) { s.AuthURL = "https://example.org/login" },
		"approval":        func(s *ipnstate.Status) { s.BackendState = "NeedsMachineAuth" },
		"stopped":         func(s *ipnstate.Status) { s.BackendState = "Stopped" },
		"expired":         func(s *ipnstate.Status) { s.Self.Expired = true },
		"missing key":     func(s *ipnstate.Status) { s.HaveNodeKey = false },
		"missing address": func(s *ipnstate.Status) { s.TailscaleIPs = nil },
		"new address":     func(s *ipnstate.Status) { s.TailscaleIPs = []netip.Addr{bound.Next()} },
	} {
		s, self := *status, *status.Self
		s.Self = &self
		invalidate(&s)
		if keepBinding(&s, bound) {
			t.Errorf("stale socket accepted after %s", name)
		}
	}
}

type stalledAPI struct{}

func (stalledAPI) RoundTrip(req *http.Request) (*http.Response, error) {
	<-req.Context().Done()
	return nil, req.Context().Err()
}

func TestHealthTimeout(t *testing.T) {
	n := &node{client: &local.Client{Transport: stalledAPI{}}}
	h := cgo.NewHandle(n)
	defer h.Delete()
	start := time.Now()
	if rlts_healthy(uintptr(h), 0) != 1 || time.Since(start) > time.Second {
		t.Fatal("status timeout should promptly preserve an established socket")
	}
	for _, want := range []int32{0, -1} {
		if _, _, got := n.poll(0, false); got != want {
			t.Fatalf("startup with unresponsive API returned %d, want %d", got, want)
		}
	}
}

func TestOverlay(t *testing.T) {
	for _, key := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CLIENT_SECRET", "TS_CLIENT_ID", "TS_ID_TOKEN", "TSNET_FORCE_LOGIN"} {
		t.Setenv(key, "")
	}
	control := &testcontrol.Server{
		DERPMap:     integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"),
		RequireAuth: true,
		Logf:        logger.Discard,
	}
	control.HTTPTestServer = httptest.NewUnstartedServer(control)
	control.HTTPTestServer.Start()
	defer control.HTTPTestServer.Close()
	type endpoint struct {
		id   uintptr
		ip   uint32
		port uint16
	}
	open := func(dir string, port uint16, newProfile bool) endpoint {
		t.Helper()
		n, err := start(dir, control.HTTPTestServer.URL)
		if err != nil {
			t.Fatal(err)
		}
		loggedIn := false
		for until := time.Now().Add(15 * time.Second); time.Now().Before(until); time.Sleep(50 * time.Millisecond) {
			addr, auth, code := n.poll(port, false)
			if code < 0 {
				n.close()
				t.Fatalf("poll returned %d", code)
			}
			if auth != "" && !loggedIn {
				if !control.CompleteAuth(auth) {
					n.close()
					t.Fatal("login URL unrecognized")
				}
				loggedIn = true
			}
			if code == 1 {
				if loggedIn != newProfile || addr.Port() == 0 || port != 0 && addr.Port() != port {
					n.close()
					t.Fatal("incorrect login or UDP binding")
				}
				return endpoint{uintptr(cgo.NewHandle(n)), binary.BigEndian.Uint32(addr.Addr().AsSlice()), addr.Port()}
			}
		}
		n.close()
		t.Fatal("startup timeout")
		return endpoint{}
	}
	dir := t.TempDir()
	first := open(dir, 12345, true)
	rlts_close(first.id)
	host := open(dir, 12345, false)
	defer rlts_close(host.id)
	client := open(t.TempDir(), 0, true)
	defer rlts_close(client.id)
	if host.ip != first.ip || host.ip == client.ip {
		t.Fatal("profile isolation or persistence failed")
	}

	var ip uint32
	var port uint16
	var buf [16]byte
	read := func(to endpoint) int32 {
		return rlts_recv(to.id, &buf[0], int32(len(buf)), &ip, &port)
	}
	if read(host) != -2 {
		t.Fatal("expected read timeout")
	}
	exchange := func(from, to endpoint) {
		t.Helper()
		data := []byte("hello")
		for until := time.Now().Add(10 * time.Second); time.Now().Before(until); {
			if rlts_send(from.id, &data[0], int32(len(data)), to.ip, to.port) != int32(len(data)) {
				t.Fatal("send failed")
			}
			n := read(to)
			if n == -2 {
				continue
			}
			if n != int32(len(data)) || string(buf[:n]) != string(data) || ip != from.ip || port != from.port {
				t.Fatal("wrong payload or source")
			}
			return
		}
		t.Fatal("datagram timeout")
	}
	exchange(client, host)
	exchange(host, client)
	if rlts_healthy(client.id, client.ip) != 1 || rlts_healthy(client.id, host.ip) != 0 {
		t.Fatal("expected only the current assigned address to be accepted")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	if err := cgo.Handle(client.id).Value().(*node).client.Logout(ctx); err != nil {
		t.Fatal(err)
	}
	if rlts_healthy(client.id, client.ip) != 0 || rlts_healthy(host.id, host.ip) != 1 {
		t.Fatal("logout should invalidate only the affected socket")
	}
}

// TestPairedInternetPlay runs the Rust host and client in separate processes,
// sharing only the disposable control service and the paired device secret.
func TestPairedInternetPlay(t *testing.T) {
	exe := os.Getenv("TSNET_TRAVERSE_TEST")
	if exe == "" {
		t.Skip("set TSNET_TRAVERSE_TEST to the isolated Rust test executable")
	}
	ifaces, err := net.Interfaces()
	if err != nil || len(ifaces) != 1 || ifaces[0].Flags&net.FlagLoopback == 0 {
		t.Fatal("run in a network namespace with only loopback")
	}
	control := &testcontrol.Server{
		DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"),
		Logf:    logger.Discard,
	}
	control.HTTPTestServer = httptest.NewUnstartedServer(control)
	control.HTTPTestServer.StartTLS()
	defer control.HTTPTestServer.Close()
	root := t.TempDir()
	cert := filepath.Join(root, "control.pem")
	if err := os.WriteFile(cert, pem.EncodeToMemory(&pem.Block{
		Type: "CERTIFICATE", Bytes: control.HTTPTestServer.Certificate().Raw,
	}), 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 150*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, exe, "--ignored", "--exact", "paired", "--nocapture")
	cmd.Env = []string{"HOME=" + root, "TMPDIR=" + root, "TSNET_ROOT=" + root, "SSL_CERT_FILE=" + cert,
		"TSNET_CONTROL=" + control.HTTPTestServer.URL}
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	if err := cmd.Run(); err != nil {
		t.Fatal(err)
	}
	if nodes := control.NumNodes(); nodes != 2 {
		t.Fatalf("expected the host and one persistent client identity, got %d nodes", nodes)
	}
}
