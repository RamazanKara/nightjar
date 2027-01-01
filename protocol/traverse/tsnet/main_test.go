// SPDX-License-Identifier: GPL-3.0-only
package main

import (
	"context"
	"encoding/binary"
	"encoding/pem"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"runtime/cgo"
	"strconv"
	"tailscale.com/types/key"
	"testing"
	"testing/synctest"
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
		if _, _, got, _ := n.poll(0, false); got != want {
			t.Fatalf("startup with unresponsive API returned %d, want %d", got, want)
		}
	}
}

func TestNeedsLoginAgain(t *testing.T) {
	past := time.Now().Add(-time.Minute)
	future := time.Now().Add(time.Hour)
	if needsLoginAgain(&ipnstate.Status{}) {
		t.Fatal("no self is not an expired key")
	}
	if needsLoginAgain(&ipnstate.Status{Self: &ipnstate.PeerStatus{}}) {
		t.Fatal("healthy self is not expired")
	}
	if !needsLoginAgain(&ipnstate.Status{Self: &ipnstate.PeerStatus{Expired: true}}) {
		t.Fatal("expired self not recognised")
	}
	if !needsLoginAgain(&ipnstate.Status{Self: &ipnstate.PeerStatus{KeyExpiry: &past}}) {
		t.Fatal("past key expiry not recognised")
	}
	if needsLoginAgain(&ipnstate.Status{Self: &ipnstate.PeerStatus{KeyExpiry: &future}}) {
		t.Fatal("future key expiry treated as expired")
	}
	var zero time.Time
	if needsLoginAgain(&ipnstate.Status{Self: &ipnstate.PeerStatus{KeyExpiry: &zero}}) {
		t.Fatal("zero key expiry treated as expired")
	}
}

func TestHostname(t *testing.T) {
	for _, good := range []string{"rubylight", "rubylight-gaming-pc", "nightjar-shield-android-tv"} {
		if !validHostname(good) {
			t.Errorf("rejected %q", good)
		}
	}
	for _, bad := range []string{"", "-bad", "bad-", "Bad", "a b", "app_process64"} {
		if validHostname(bad) {
			t.Errorf("accepted %q", bad)
		}
	}
	n, err := start(t.TempDir(), "https://127.0.0.1:1", "rubylight-gaming-pc")
	if err != nil {
		t.Fatal(err)
	}
	defer n.close()
	if n.server.Hostname != "rubylight-gaming-pc" {
		t.Fatalf("hostname = %q", n.server.Hostname)
	}
}

func TestPeerAddress(t *testing.T) {
	v4 := netip.MustParseAddr("100.64.3.8")
	v6 := netip.MustParseAddr("fd7a:115c:a1e0::17")
	peers := map[key.NodePublic]*ipnstate.PeerStatus{
		key.NewNode().Public(): {DNSName: "my-pc.tail1234.ts.net.", TailscaleIPs: []netip.Addr{v6, v4}},
	}
	status := &ipnstate.Status{Peer: peers}
	for _, name := range []string{"my-pc", "MY-PC.TAIL1234.TS.NET.", v4.String(), v6.String()} {
		if peerAddress(status, name) != v4 {
			t.Fatalf("unresolved %s", name)
		}
	}
	for _, name := range []string{"my-pc.wrong.ts.net", "not-my-pc", "100.64.3.9", "fd7a:115c:a1e0::18", "192.0.2.1"} {
		if peerAddress(status, name).IsValid() {
			t.Fatalf("unrelated address matched %s", name)
		}
	}
	peers[key.NewNode().Public()] = &ipnstate.PeerStatus{DNSName: "my-pc.other.ts.net.", TailscaleIPs: []netip.Addr{v4.Next()}}
	if peerAddress(status, "my-pc").IsValid() {
		t.Fatal("ambiguous short name")
	}
}

func TestOverlay(t *testing.T) {
	for _, key := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CLIENT_SECRET", "TS_CLIENT_ID", "TS_ID_TOKEN", "TSNET_FORCE_LOGIN"} {
		t.Setenv(key, "")
	}
	control := &testcontrol.Server{
		DERPMap:     integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"),
		RequireAuth: true, MagicDNSDomain: "tail1234.ts.net",
		Logf: logger.Discard,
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
		n, err := start(dir, control.HTTPTestServer.URL, "rubylight-test")
		if err != nil {
			t.Fatal(err)
		}
		loggedIn := false
		// On a busy PC a poll can fail before the node is up. The host starts over then.
		var last int32
		for until := time.Now().Add(time.Minute); time.Now().Before(until); time.Sleep(50 * time.Millisecond) {
			addr, auth, code, _ := n.poll(port, false)
			last = code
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
		t.Fatal("startup timeout, last poll", last)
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

	// Before any UDP exchange or LAN discovery, connect by the joined
	// tailnet's MagicDNS name. The host sees an untrusted WAN peer.
	listen := func() (*net.TCPListener, uint16) {
		l, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { l.Close() })
		l.SetDeadline(time.Now().Add(12 * time.Second))
		return l, uint16(l.Addr().(*net.TCPAddr).Port)
	}
	plain, httpPort := listen()
	secure, httpsPort := listen()
	if rlts_pairing(host.id, 0x7f000001, httpPort, httpsPort) != 0 {
		t.Fatal("pairing listeners")
	}
	for _, pair := range []struct {
		listener *net.TCPListener
		port     uint16
	}{{plain, httpPort}, {secure, httpsPort}} {
		local, localPort := listen()
		n := cgo.Handle(client.id).Value().(*node)
		var addr netip.Addr
		for until := time.Now().Add(8 * time.Second); time.Now().Before(until); time.Sleep(50 * time.Millisecond) {
			status, err := n.client.Status(t.Context())
			if err == nil {
				addr = peerAddress(status, "rubylight-test.tail1234.ts.net")
			}
			if addr.IsValid() {
				break
			}
		}
		if !addr.IsValid() || addr.String() != ipv4(host.ip).String() {
			t.Fatal("MagicDNS peer absent")
		}
		source := rlts_dial(client.id, host.ip, pair.port, localPort, 5000)
		if source == 0 {
			t.Fatalf("dial failed %s", strconv.Itoa(int(pair.port)))
		}
		c, err := local.Accept()
		if err != nil {
			t.Fatal(err)
		}
		if c.RemoteAddr().(*net.TCPAddr).Port != int(source) {
			t.Fatal("wrong bridge source")
		}
		c.SetDeadline(time.Now().Add(5 * time.Second))
		c.Write([]byte{0})
		var hello [5]byte
		if _, err := io.ReadFull(c, hello[:]); err != nil || string(hello[:]) != "RLTS1" {
			t.Fatal("embedded pairing bridge did not answer", err)
		}
		c.Write([]byte("GET /pair"))
		h, err := pair.listener.Accept()
		if err != nil {
			t.Fatal(err)
		}
		hostNode := cgo.Handle(host.id).Value().(*node)
		peer, err := hostNode.client.WhoIs(t.Context(), ipv4(client.ip).String())
		if err != nil {
			t.Fatal(err)
		}
		want := aliases.alias(hostNode.server.ControlURL + "\x00" + string(peer.Node.StableID))
		if !h.RemoteAddr().(*net.TCPAddr).IP.Equal(ipv4(want)) {
			t.Fatal("trusted local peer")
		}
		h.SetDeadline(time.Now().Add(5 * time.Second))
		buf := make([]byte, 9)
		if _, err = io.ReadFull(h, buf); err != nil || string(buf) != "GET /pair" {
			t.Fatal("request", err)
		}
		h.Write([]byte("serverkey"))
		if _, err = io.ReadFull(c, buf); err != nil || string(buf) != "serverkey" {
			t.Fatal("response", err)
		}
		h.Close()
		c.Close()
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
	test := "paired"
	if pairing := os.Getenv("TSNET_PAIRING_TEST"); pairing != "" {
		exe, test = pairing, "gamestream::pairing::tests::direct_tailnet_pairing"
	}
	if exe == "" {
		t.Skip("set TSNET_TRAVERSE_TEST to the isolated Rust test executable")
	}
	ifaces, err := net.Interfaces()
	if err != nil || len(ifaces) != 1 || ifaces[0].Flags&net.FlagLoopback == 0 {
		t.Fatal("run in a network namespace with only loopback")
	}
	control := &testcontrol.Server{
		MagicDNSDomain: "tail1234.ts.net", DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"),
		Logf: logger.Discard,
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
	cmd := exec.CommandContext(ctx, exe, "--ignored", "--exact", test, "--nocapture")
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

func TestPairingAliases(t *testing.T) {
	table := peerAliases{used: make(map[uint32]string)}
	first := "tailnet-a\x00node-1"
	second := "tailnet-a\x00node-2"
	a, b := table.alias(first), table.alias(second)
	if a == b || a != table.alias(first) || b != table.alias(second) {
		t.Fatal("pairing aliases must be distinct and stable")
	}
	for _, ip := range []uint32{a, b} {
		if ip>>16 != 0x7f4e || byte(ip) == 0 || byte(ip) == 255 || byte(ip>>8) == 0 || byte(ip>>8) == 255 {
			t.Fatal("unexpected WAN alias", ipv4(ip))
		}
	}
	if table.alias("") != 0 {
		t.Fatal("empty identity accepted")
	}
	// Even an occupied hash slot must not merge two lockout buckets.
	occupied := peerAliases{used: map[uint32]string{a: second}}
	if occupied.alias(first) == a {
		t.Fatal("alias collision")
	}
}

func TestBoundPairingRequiresRegistration(t *testing.T) {
	const bind, alias = 0xc0000201, 0x7f4e0102
	if dialPairing(bind, alias, 47989, nil) != nil {
		t.Fatal("unregistered LAN dial")
	}
	called := false
	if dialPairing(bind, alias, 47989, func(b, a uint32, p uint16) uint16 {
		called = true
		if b != bind || a != alias || p != 0 {
			t.Fatal("wrong registration")
		}
		return 0
	}) != nil || !called {
		t.Fatal("must register before dial and fail closed")
	}
}

func TestPairingIdleDeadline(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		client, remote := net.Pipe()
		local, host := net.Pipe()
		defer client.Close()
		defer host.Close()
		done := make(chan struct{})
		go func() { splicePairing(local, remote); close(done) }()
		synctest.Wait()
		// More than one full idle window of one-way traffic, then reverse.
		for _, from := range []net.Conn{client, host} {
			to := host
			if from == host {
				to = client
			}
			for range 4 {
				time.Sleep(pairingIdle / 2)
				if _, err := from.Write([]byte{1}); err != nil {
					t.Fatal(err)
				}
				var b [1]byte
				if _, err := io.ReadFull(to, b[:]); err != nil || b[0] != 1 {
					t.Fatal("active transfer interrupted", err)
				}
				synctest.Wait()
			}
		}
		start := time.Now()
		<-done
		if elapsed := time.Since(start); elapsed != pairingIdle {
			t.Fatalf("idle splice closed after %s", elapsed)
		}
	})
}

// Set the bind to a local interface on the Windows lab host. Never dial an
// address until a listener on this machine has successfully bound it.
func TestBoundPairingDial(t *testing.T) {
	bind := os.Getenv("RUBYLIGHT_TEST_BIND")
	if bind == "" {
		t.Skip("requires a local non-loopback IPv4 address")
	}
	addr := netip.MustParseAddr(bind)
	if !addr.Is4() || addr.IsLoopback() || addr.IsUnspecified() {
		t.Fatal("expected a specific non-loopback IPv4 address")
	}
	listen := func() *net.TCPListener {
		l, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: addr.AsSlice()})
		if err != nil {
			t.Fatal(err)
		}
		return l
	}
	target := listen()
	defer target.Close()
	target.SetDeadline(time.Now().Add(5 * time.Second))
	ip := binary.BigEndian.Uint32(addr.AsSlice())
	const alias = 0x7f4e0102
	var reserved uint16
	var admitted bool
	c := dialPairing(ip, alias, uint16(target.Addr().(*net.TCPAddr).Port), func(b, a uint32, p uint16) uint16 {
		if b != ip || a != alias {
			t.Fatal("bound dial failed or changed identity")
		}
		if p == 0 {
			source := listen()
			reserved = uint16(source.Addr().(*net.TCPAddr).Port)
			source.Close()
			return reserved
		}
		conn, err := target.AcceptTCP()
		if err != nil {
			t.Fatal(err)
		}
		defer conn.Close()
		if p != reserved || conn.RemoteAddr().(*net.TCPAddr).AddrPort() != netip.AddrPortFrom(addr, reserved) {
			t.Fatal("dial did not use registered source")
		}
		admitted = true
		return 1
	})
	if c == nil || !admitted {
		t.Fatal("bound dial returned before admission")
	}
	c.Close()
}
