// SPDX-License-Identifier: GPL-3.0-only
package main

import (
	"context"
	"crypto/tls"
	"encoding/binary"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"runtime"
	"runtime/cgo"
	"strings"
	"sync"
	"testing"
	"time"

	"tailscale.com/derp/derpserver"
	"tailscale.com/envknob"
	"tailscale.com/net/stun/stuntest"
	"tailscale.com/tailcfg"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/key"
	"tailscale.com/types/logger"
)

// The host as the forwarder sees it: every GameStream port on one address.
type fakeHost struct {
	bind  net.IP
	tcp   map[string]*net.TCPListener
	udp   map[string]*net.UDPConn
	ports streamPorts
	http  uint16
	https uint16
}

func newFakeHost(t *testing.T, bind net.IP) *fakeHost {
	t.Helper()
	h := &fakeHost{bind: bind, tcp: map[string]*net.TCPListener{}, udp: map[string]*net.UDPConn{}}
	for name, port := range map[string]*uint16{"http": &h.http, "https": &h.https, "rtsp": &h.ports.rtsp} {
		l, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: bind})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { l.Close() })
		h.tcp[name], *port = l, uint16(l.Addr().(*net.TCPAddr).Port)
	}
	for i, name := range []string{"video", "control", "audio", "mic"} {
		c, err := net.ListenUDP("udp4", &net.UDPAddr{IP: bind})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		h.udp[name], h.ports.udp[i] = c, uint16(c.LocalAddr().(*net.UDPAddr).Port)
	}
	return h
}

func testNode(t *testing.T, control string, port uint16, name string) *node {
	t.Helper()
	n, err := start(t.TempDir(), control, name)
	if err != nil {
		t.Fatal(err)
	}
	// On a busy PC a poll can fail before the node is up. The host starts over then.
	var code int32
	for until := time.Now().Add(time.Minute); time.Now().Before(until); time.Sleep(50 * time.Millisecond) {
		if _, _, code, _ = n.poll(port, false); code == 1 {
			t.Cleanup(n.close)
			return n
		}
	}
	n.close()
	t.Fatal("test node did not start:", code)
	return nil
}

func addresses(t *testing.T, n *node) (v4, v6 netip.Addr) {
	t.Helper()
	status, err := n.client.StatusWithoutPeers(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	for _, ip := range status.TailscaleIPs {
		if ip.Is4() {
			v4 = ip
		} else {
			v6 = ip
		}
	}
	return v4, v6
}

// A phone with the ordinary Tailscale app reaches the PC's built-in node by its
// tailnet address, and opens each GameStream port there as on any PC. Issue #487:
// only HTTP and HTTPS answered, so the launch went through and no stream followed.
//
// Every socket stays on loopback. Outside Linux, tsnet's own peer API listens on every
// address, which opens a firewall prompt on a Windows PC.
func TestOrdinaryClientStreams(t *testing.T) {
	control := testTailnet(t)
	phone := testNode(t, control, 0, "phone")
	t.Run("every address", func(t *testing.T) {
		streams(t, control, phone, net.IPv4(127, 0, 0, 1))
	})
	// A host that listens on one address. Another loopback one stands for it.
	t.Run("one address", func(t *testing.T) {
		streams(t, control, phone, net.IPv4(127, 0, 0, 2))
	})
}

func testTailnet(t *testing.T) string {
	t.Helper()
	if runtime.GOOS != "linux" {
		t.Skip("tsnet listens beyond loopback here")
	}
	for _, key := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CLIENT_SECRET", "TS_CLIENT_ID", "TS_ID_TOKEN", "TSNET_FORCE_LOGIN"} {
		t.Setenv(key, "")
	}
	control := &testcontrol.Server{DERPMap: loopbackOnly(t), Logf: logger.Discard}
	control.HTTPTestServer = httptest.NewUnstartedServer(control)
	control.HTTPTestServer.Start()
	t.Cleanup(control.HTTPTestServer.Close)
	return control.HTTPTestServer.URL
}

// Every device streams next to others that send to all of the PC's ports at once.
func TestDevicesShareThePorts(t *testing.T) {
	control := testTailnet(t)
	host := newFakeHost(t, net.IPv4(127, 0, 0, 1))
	pc := testNode(t, control, 0, "rubylight-test")
	phone, other := testNode(t, control, 0, "phone"), testNode(t, control, 0, "other")
	alias := func(n *node) uint32 {
		v4, _ := addresses(t, n)
		alias := pc.peerAlias(t.Context(), v4)
		if alias == 0 {
			t.Fatal("the PC does not know the device")
		}
		return alias
	}
	var launched sync.Map
	launched.Store(alias(phone), true)
	expects := func(alias uint32) bool { _, ok := launched.Load(alias); return ok }
	if err := pc.serveStream(0x7f000001, host.ports, streamHost{expects: expects}); err != nil {
		t.Fatal(err)
	}
	phoneAlias, otherAlias := alias(phone), alias(other)
	video := host.udp["video"]
	to, _ := addresses(t, pc)
	media := net.UDPAddrFromAddrPort(netip.AddrPortFrom(to, host.ports.udp[0]))
	home := map[*node]netip.Addr{}
	for _, n := range []*node{phone, other} {
		home[n], _ = addresses(t, n)
	}
	open := func(n *node) net.PacketConn {
		c, err := n.server.ListenPacket("udp", netip.AddrPortFrom(home[n], 0).String())
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		return c
	}
	// One packet from each of many ports, as fast as they go.
	flood := func(n *node) {
		for range 300 {
			c := open(n)
			c.WriteTo([]byte("flood"), media)
			c.Close()
		}
	}
	// Whose ping the host gets within a client's few tries.
	ping := func(c net.PacketConn, text string) *net.UDPAddr {
		var buf [64]byte
		for range 5 {
			c.WriteTo([]byte(text), media)
			video.SetReadDeadline(time.Now().Add(500 * time.Millisecond))
			for {
				n, from, err := video.ReadFromUDP(buf[:])
				if err != nil {
					break
				}
				if string(buf[:n]) == text {
					return from
				}
			}
		}
		return nil
	}
	device := func(at *net.UDPAddr) uint32 {
		if at == nil {
			return 0
		}
		return binary.BigEndian.Uint32(at.IP.To4())
	}

	first := open(phone)
	stream := ping(first, "first")
	if device(stream) != phoneAlias {
		t.Fatal("no stream before the others came:", stream)
	}

	// A device without a launch never reaches the media ports.
	if at := ping(open(other), "stranger"); at != nil {
		t.Fatal("media of a device without a launch from", at)
	}
	flood(other)
	if at := ping(open(phone), "second"); device(at) != phoneAlias {
		t.Fatal("a new stream next to one busy device:", at)
	}

	// Many devices, which WhoIs does not know here: more than there are flows.
	port := pc.media[0]
	for _, m := range pc.media {
		if m.port == host.ports.udp[0] && m.socket.LocalAddr().(*net.UDPAddr).AddrPort().Addr() == to {
			port = m
		}
	}
	crowd := func() {
		for i := range 4 * maxFlows {
			from := netip.AddrPortFrom(netip.AddrFrom4([4]byte{100, 127, 1, byte(i % 64)}), uint16(20000+i))
			port.receive([]byte("flood"), from)
		}
	}
	crowd()
	if at := ping(open(phone), "third"); device(at) != phoneAlias {
		t.Fatal("a new stream next to many busy devices:", at)
	}

	// One with a launch uses up its own share only.
	launched.Store(otherAlias, true)
	flood(other)
	if at := ping(open(phone), "fourth"); device(at) != phoneAlias {
		t.Fatal("a new stream next to a busy one:", at)
	}
	port.mu.Lock()
	of := map[netip.Addr]int{}
	for from := range port.flows {
		of[from.Addr()]++
	}
	port.mu.Unlock()
	for addr, count := range of {
		if count > addrFlows {
			t.Fatal(addr, "has", count, "flows")
		}
	}
	crowd()
	if at := ping(first, "last"); at == nil || at.String() != stream.String() {
		t.Fatal("the stream that ran all along moved from", stream, "to", at)
	}

	// A device's flows end with its stream, and the others' stay.
	flows := func(n *node) (count int) {
		port.mu.Lock()
		defer port.mu.Unlock()
		for from := range port.flows {
			if from.Addr() == home[n] {
				count++
			}
		}
		return
	}
	if flows(other) == 0 {
		t.Fatal("the busy device has no flows to end")
	}
	launched.Delete(otherAlias)
	for until := time.Now().Add(5 * time.Second); flows(other) != 0; time.Sleep(20 * time.Millisecond) {
		if time.Now().After(until) {
			t.Fatal(flows(other), "flows of a device whose stream has ended")
		}
	}
	if at := ping(first, "after"); at == nil || at.String() != stream.String() {
		t.Fatal("the stream that ran all along moved from", stream, "to", at)
	}

	// RTSP: a device that opens connections and says nothing.
	silent := func() {
		for range 2 * addrConns {
			ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
			c, err := other.server.Dial(ctx, "tcp", netip.AddrPortFrom(to, host.ports.rtsp).String())
			cancel()
			if err == nil {
				t.Cleanup(func() { c.Close() })
			}
		}
	}
	silent()
	if overTCP(t, phone, host.tcp["rtsp"], netip.AddrPortFrom(to, host.ports.rtsp)) == nil {
		t.Fatal("RTSP next to a device with silent connections")
	}
}

func init() { flowCheck = 200 * time.Millisecond }

func TestConnectionsAreShared(t *testing.T) {
	s := slots{of: map[netip.Addr]int{}}
	addr := func(i int) netip.Addr { return netip.AddrFrom4([4]byte{100, 64, 0, byte(i)}) }
	for i := range 5 {
		for n := range 2 * addrConns {
			if s.take(addr(i)) != (n < addrConns) {
				t.Fatal("device", i, "connection", n)
			}
		}
	}
	if !s.take(addr(9)) {
		t.Fatal("another device")
	}
	s.free(addr(9))
	for i := range 5 {
		for range addrConns {
			s.free(addr(i))
		}
	}
	if s.all != 0 || len(s.of) != 0 {
		t.Fatal(s.all, s.of)
	}
}

// Only a flow of the same address, quiet for a while, gives way to a new one.
func TestAStreamsFlowStays(t *testing.T) {
	m := &mediaPort{flows: map[netip.AddrPort]*flow{}}
	at := func(device, port int) netip.AddrPort {
		return netip.AddrPortFrom(netip.AddrFrom4([4]byte{100, 64, 1, byte(device)}), uint16(port))
	}
	add := func(from netip.AddrPort, idle time.Duration, admitted bool) {
		f := &flow{stop: func() {}}
		f.used.Store(time.Now().Add(-idle).UnixNano())
		f.admitted.Store(admitted)
		m.flows[from] = f
	}
	for port := range addrFlows {
		add(at(0, port), time.Duration(port)*time.Millisecond, true)
	}
	if m.room(at(0, 0).Addr()) {
		t.Fatal("room for a flow beyond the address's share")
	}
	add(at(0, 3), 2*flowQuiet, true)
	if !m.room(at(0, 0).Addr()) || m.flows[at(0, 3)] != nil {
		t.Fatal("the quiet flow stayed")
	}
	for i := 0; len(m.flows) < maxFlows; i++ {
		add(at(1+i/addrFlows, i), time.Second, true)
	}
	if m.room(at(99, 0).Addr()) {
		t.Fatal("a stream's flow gave way")
	}
	delete(m.flows, at(1, 0))
	add(at(98, 0), 0, false)
	if !m.room(at(99, 0).Addr()) || m.flows[at(98, 0)] != nil {
		t.Fatal("the flow without a launch stayed")
	}
}

// loopbackOnly gives test nodes a relay on 127.0.0.1 to meet at. It keeps tsnet's own UDP
// sockets closed, which listen on every address, as integration.RunDERPAndSTUN does.
func loopbackOnly(t *testing.T) *tailcfg.DERPMap {
	t.Helper()
	const knob = "TS_DEBUG_ALWAYS_USE_DERP"
	envknob.Setenv(knob, "true")
	t.Cleanup(func() { envknob.Setenv(knob, "") })
	relay := derpserver.New(key.NewNode(), logger.Discard)
	server := httptest.NewUnstartedServer(derpserver.Handler(relay))
	server.Config.ErrorLog = logger.StdLogger(logger.Discard)
	server.Config.TLSNextProto = make(map[string]func(*http.Server, *tls.Conn, http.Handler))
	server.StartTLS()
	t.Cleanup(func() {
		server.CloseClientConnections()
		server.Close()
		relay.Close()
	})
	stun, stopSTUN := stuntest.ServeWithPacketListener(t, loopbackPackets{})
	t.Cleanup(stopSTUN)
	at := server.Listener.Addr().(*net.TCPAddr)
	return &tailcfg.DERPMap{Regions: map[tailcfg.DERPRegionID]*tailcfg.DERPRegion{1: {
		RegionID: 1, RegionCode: "test",
		Nodes: []*tailcfg.DERPNode{{
			Name: "t1", RegionID: 1, HostName: at.IP.String(), IPv4: at.IP.String(), IPv6: "none",
			STUNPort: stun.Port, STUNTestIP: at.IP.String(), DERPPort: at.Port, InsecureForTests: true,
		}},
	}}}
}

type loopbackPackets struct{}

func (loopbackPackets) ListenPacket(ctx context.Context, network, _ string) (net.PacketConn, error) {
	return new(net.ListenConfig).ListenPacket(ctx, network, "127.0.0.1:0")
}

func streams(t *testing.T, control string, phone *node, bind net.IP) {
	host := newFakeHost(t, bind)
	shared := !everyAddress(binary.BigEndian.Uint32(bind.To4()))
	// As with the default ports: the tunnel's own socket has the video port's number.
	pc := testNode(t, control, host.ports.udp[0], "rubylight-test")
	handle := cgo.NewHandle(pc)
	defer handle.Delete()
	web := []string{"http", "https"}
	if shared {
		// TestBoundPairingDial has these.
		web = nil
	} else if rlts_pairing(uintptr(handle), 0x7f000001, host.http, host.https) != 0 {
		t.Fatal("pairing listeners")
	}
	marks := &marked{ports: map[uint16]uint32{}}
	side := streamHost{mark: marks.set, expects: func(uint32) bool { return true }}
	if err := pc.serveStream(binary.BigEndian.Uint32(bind.To4()), host.ports, side); err != nil {
		t.Fatal(err)
	}
	// What overlay.rs does all the time: it takes the tunnel's datagrams from that socket.
	tunnelled := make(chan string, 16)
	stop := make(chan struct{})
	done := make(chan struct{})
	go func() {
		defer close(done)
		var buf [2048]byte
		var ip uint32
		var port uint16
		for {
			select {
			case <-stop:
				return
			default:
			}
			if n := rlts_recv(uintptr(handle), &buf[0], int32(len(buf)), &ip, &port); n >= 0 {
				tunnelled <- string(buf[:n])
			}
		}
	}()
	defer func() { close(stop); <-done }()

	v4, v6 := addresses(t, pc)
	for _, to := range []netip.Addr{v4, v6} {
		// A second stream follows the first on new ports of the phone.
		for _, round := range []string{"first", "second"} {
			var device net.IP
			for _, name := range append(web, "rtsp") {
				l := host.tcp[name]
				from := overTCP(t, phone, l, netip.AddrPortFrom(to, uint16(l.Addr().(*net.TCPAddr).Port)))
				if from == nil {
					t.Errorf("%s stream over %s: %s does not reach the host", round, family(to), name)
				} else if device == nil {
					device = from
				} else if !device.Equal(from) {
					t.Errorf("%s comes from another address than the launch", name)
				}
			}
			if device == nil || device.To4()[1] != 78 {
				t.Fatal("the host sees the device at", device)
			}
			for _, name := range []string{"video", "control", "audio", "mic"} {
				c := host.udp[name]
				from := overUDP(t, phone, c, netip.AddrPortFrom(to, uint16(c.LocalAddr().(*net.UDPAddr).Port)), marks)
				if from == nil {
					t.Errorf("%s stream over %s: %s does not get through both ways", round, family(to), name)
				} else if !device.Equal(from) {
					t.Errorf("%s comes from another address than the launch", name)
				}
			}
		}
	}

	// The tunnel keeps its socket: its datagrams go to Rust, never to the video port.
	for _, datagram := range []string{"RLN1 a query", "\xa7RL\x01" + strings.Repeat("sealed", 8)} {
		if !tunnelDatagram([]byte(datagram)) {
			t.Fatalf("%q is the tunnel's", datagram)
		}
		if _, err := phone.socket.WriteTo([]byte(datagram), net.UDPAddrFromAddrPort(netip.AddrPortFrom(v4, host.ports.udp[0]))); err != nil {
			t.Fatal(err)
		}
		select {
		case got := <-tunnelled:
			if got != datagram {
				t.Fatalf("the tunnel received %q", got)
			}
		case <-time.After(5 * time.Second):
			t.Fatal("the tunnel lost its datagram")
		}
	}

	for _, m := range pc.media {
		m.close()
	}
	for until := time.Now().Add(5 * time.Second); marks.count() != 0; time.Sleep(10 * time.Millisecond) {
		if time.Now().After(until) {
			t.Fatal("marks outlive their sockets")
		}
	}
}

// The host's register of the UDP ports that stand for a device (host.rs).
type marked struct {
	sync.Mutex
	ports map[uint16]uint32
}

func (m *marked) set(_, alias uint32, port uint16) {
	m.Lock()
	defer m.Unlock()
	if alias != 0 {
		m.ports[port] = alias
	} else {
		delete(m.ports, port)
	}
}

func (m *marked) count() int {
	m.Lock()
	defer m.Unlock()
	return len(m.ports)
}

// The device the host takes a peer for.
func (m *marked) device(ip net.IP, port int) net.IP {
	m.Lock()
	defer m.Unlock()
	if alias := m.ports[uint16(port)]; alias != 0 {
		return ipv4(alias)
	}
	return ip
}

func family(ip netip.Addr) string {
	if ip.Is4() {
		return "IPv4"
	}
	return "IPv6"
}

// One request and its answer. The host's view of the peer, or nil when it never came.
func overTCP(t *testing.T, phone *node, host *net.TCPListener, to netip.AddrPort) net.IP {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 4*time.Second)
	defer cancel()
	c, err := phone.server.Dial(ctx, "tcp", to.String())
	if err != nil {
		t.Log("dial:", err)
		return nil
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(4 * time.Second))
	if _, err := c.Write([]byte("OPTIONS")); err != nil {
		return nil
	}
	host.SetDeadline(time.Now().Add(4 * time.Second))
	h, err := host.Accept()
	if err != nil {
		return nil
	}
	h.SetDeadline(time.Now().Add(4 * time.Second))
	var buf [7]byte
	if _, err := io.ReadFull(h, buf[:]); err != nil || string(buf[:]) != "OPTIONS" {
		t.Fatal("request", err)
	}
	peer := h.RemoteAddr().(*net.TCPAddr)
	if peer.IP.To4()[1] != 78 {
		t.Fatal("trusted local peer")
	}
	// The host ends an RTSP connection right after its answer.
	h.Write([]byte("200 OK!"))
	h.Close()
	if answer, err := io.ReadAll(c); err != nil || string(answer) != "200 OK!" {
		t.Fatal("answer", err)
	}
	return peer.IP
}

// A ping from the phone, then a burst of packets back as large as the host makes them.
func overUDP(t *testing.T, phone *node, host *net.UDPConn, to netip.AddrPort, marks *marked) net.IP {
	t.Helper()
	v4, v6 := addresses(t, phone)
	from := v4
	if to.Addr().Is6() {
		from = v6
	}
	c, err := phone.server.ListenPacket("udp", netip.AddrPortFrom(from, 0).String())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	ping := []byte("0123456789abcdef\x00\x00\x00\x01")
	if _, err := c.WriteTo(ping, net.UDPAddrFromAddrPort(to)); err != nil {
		t.Fatal(err)
	}
	var buf [2048]byte
	host.SetReadDeadline(time.Now().Add(2 * time.Second))
	n, peer, err := host.ReadFromUDP(buf[:])
	if err != nil {
		return nil
	}
	if string(buf[:n]) != string(ping) {
		t.Fatalf("the host received %q", buf[:n])
	}
	device := marks.device(peer.IP, peer.Port)
	if device.To4()[1] != 78 {
		t.Fatal("trusted local peer")
	}
	// A host on every address may answer from any loopback one, but only from its port.
	answer := host
	if host.LocalAddr().(*net.UDPAddr).IP.Equal(net.IPv4(127, 0, 0, 1)) {
		answer, err = net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 3), Port: int(to.Port())})
		if err != nil {
			t.Fatal(err)
		}
		defer answer.Close()
	}
	intruder, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	defer intruder.Close()
	intruder.WriteToUDP([]byte("not the host"), peer)
	const packets = 40
	for i := range packets {
		video := make([]byte, 1232)
		if i%8 == 7 && to.Addr().Is4() {
			// A stock app's size, in two parts. Tailscale drops those of an IPv6 packet,
			// so the host caps its video packets (video_send/mtu.rs).
			video = make([]byte, 1440)
		}
		binary.BigEndian.PutUint32(video, uint32(i))
		if _, err := answer.WriteToUDP(video, peer); err != nil {
			t.Fatal(err)
		}
	}
	// The test relay drops some on a busy PC, as any network does.
	got := map[uint32]int{}
	for len(got) < packets {
		c.SetReadDeadline(time.Now().Add(time.Second))
		n, source, err := c.ReadFrom(buf[:])
		if err != nil {
			break
		}
		// The app takes packets from the address and port it pinged, and no others.
		if n != 1232 && n != 1440 || source.(*net.UDPAddr).AddrPort() != to {
			t.Fatalf("%d bytes from %v", n, source)
		}
		got[binary.BigEndian.Uint32(buf[:])] = n
	}
	large := 0
	for _, n := range got {
		if n == 1440 {
			large++
		}
	}
	if len(got) < packets/2 || large == 0 && to.Addr().Is4() {
		t.Logf("%d of %d packets came back, %d large", len(got), packets, large)
		return nil
	}
	return device
}
