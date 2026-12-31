// SPDX-License-Identifier: GPL-3.0-only
// A device with the ordinary Tailscale app opens each GameStream port at the
// PC's tailnet address, as on any PC. This carries RTSP and the media ports to
// the host. They come from the address pairing.go gives the device, by which
// the host finds the launch they belong to, or stand for it on a host that
// listens on one address.
package main

/*
#include <stdint.h>
typedef uint16_t (*reserve_source)(uint32_t, uint32_t, uint16_t);
typedef void (*mark_source)(uint32_t, uint32_t, uint16_t);
typedef uint8_t (*expect_device)(uint32_t);
static inline uint16_t reserveSource(reserve_source fn, uint32_t bind, uint32_t alias, uint16_t port) {
    return fn(bind, alias, port);
}
static inline void markSource(mark_source fn, uint32_t bind, uint32_t alias, uint16_t port) {
    fn(bind, alias, port);
}
static inline uint8_t expectDevice(expect_device fn, uint32_t alias) {
    return fn(alias);
}
*/
import "C"

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"runtime/cgo"
	"strconv"
	"sync"
	"sync/atomic"
	"time"
)

const (
	// Moonlight pings its media ports twice a second. A quiet microphone sends nothing.
	flowIdle = 2 * time.Minute
	// For one port, in all and for one tailnet address.
	maxFlows  = 128
	addrFlows = 16
	// A flow this quiet may make room for another of its address. A stream pings
	// far more often.
	flowQuiet = 10 * time.Second
	// A device without a launch is asked about again after this.
	flowRetry = time.Second
	// Packets that wait while a new flow finds out whose it is.
	flowQueue = 64
	// As node.rs asks for a media socket: a picture's burst must fit.
	flowBuffer = 4 << 20
	maxPacket  = 65535
)

// A flow is looked at this often. Tests don't wait that long.
var flowCheck = flowIdle / 8

// The host's stream ports. Zero is one the host does not have.
type streamPorts struct {
	rtsp uint16
	udp  [4]uint16
}

// What the host's side answers (host.rs and tailscale.rs).
type streamHost struct {
	// As for pairing: RTSP is a TCP port like the HTTP ones.
	reserve registerSource
	// Says which device a UDP port on the bind address stands for, 0 for none any more.
	mark func(bind, alias uint32, port uint16)
	// Whether a device has a launch or a stream. Only a paired one gets a launch.
	expects func(alias uint32) bool
}

// everyAddress reports whether the host listens on every address, which 127.0.0.1
// stands for (host_ports in tailscale.rs). Each device can then have its own.
func everyAddress(bind uint32) bool { return bind == 0x7f000001 }

type flow struct {
	packets chan []byte
	used    atomic.Int64
	// Its device has a launch or a stream, so only its own address may end it.
	admitted atomic.Bool
	stop     context.CancelFunc
}

func (f *flow) idle() time.Duration { return time.Since(time.Unix(0, f.used.Load())) }

// One media port on one of the node's addresses.
type mediaPort struct {
	node   *node
	socket net.PacketConn
	bind   uint32
	port   uint16
	host   streamHost
	mu     sync.Mutex
	flows  map[netip.AddrPort]*flow
	closed bool
}

// tunnelDatagram tells the tunnel's packets from a client's on the port they
// share: QUERY in routing.rs, and MAGIC with VERSION in wire.rs.
func tunnelDatagram(data []byte) bool {
	return len(data) >= 4 && (string(data[:4]) == "RLN1" || string(data[:4]) == "\xa7RL\x01")
}

// receive never waits: the caller also serves other devices, or the tunnel.
func (m *mediaPort) receive(data []byte, from netip.AddrPort) {
	m.mu.Lock()
	defer m.mu.Unlock()
	f := m.flows[from]
	if f == nil {
		if m.closed || !m.room(from.Addr()) {
			return
		}
		ctx, stop := context.WithCancel(context.Background())
		f = &flow{packets: make(chan []byte, flowQueue), stop: stop}
		f.used.Store(time.Now().UnixNano())
		m.flows[from] = f
		go func() {
			m.carry(ctx, f, from)
			stop()
			m.mu.Lock()
			if m.flows[from] == f {
				delete(m.flows, from)
			}
			m.mu.Unlock()
		}()
	}
	select {
	case f.packets <- append([]byte(nil), data...):
	default:
	}
}

// room makes room for one more flow of an address, with m.mu held.
func (m *mediaPort) room(addr netip.Addr) bool {
	var own, waiting netip.AddrPort // the longest idle ones
	count := 0
	longer := func(than, from netip.AddrPort) bool {
		return !than.IsValid() || m.flows[from].used.Load() < m.flows[than].used.Load()
	}
	for from, f := range m.flows {
		if from.Addr() == addr {
			count++
			if longer(own, from) {
				own = from
			}
		}
		if !f.admitted.Load() && longer(waiting, from) {
			waiting = from
		}
	}
	end := waiting
	switch {
	case count >= addrFlows:
		if m.flows[own].idle() < flowQuiet {
			return false
		}
		end = own
	case len(m.flows) < maxFlows:
		return true
	case !waiting.IsValid():
		return false
	}
	m.flows[end].stop()
	delete(m.flows, end)
	return true
}

// carry runs one flow until it is idle or its port closes.
func (m *mediaPort) carry(ctx context.Context, f *flow, from netip.AddrPort) {
	alias := m.node.peerAlias(ctx, from.Addr())
	if alias == 0 || !m.host.expects(alias) {
		select {
		case <-time.After(flowRetry):
		case <-ctx.Done():
		}
		return
	}
	f.admitted.Store(true)
	source := alias
	if !everyAddress(m.bind) {
		source = m.bind
	}
	// Not connected: the system would then drop an answer from any other address,
	// and a host on every address may answer from another loopback one.
	local, err := net.ListenUDP("udp4", &net.UDPAddr{IP: ipv4(source)})
	if err != nil {
		return
	}
	// The system may grant less.
	local.SetReadBuffer(flowBuffer)
	local.SetWriteBuffer(flowBuffer)
	unmark := func() {}
	if source == m.bind {
		port := uint16(local.LocalAddr().(*net.UDPAddr).Port)
		m.host.mark(m.bind, alias, port)
		// Before the socket closes and its port can be another device's.
		unmark = func() { m.host.mark(m.bind, 0, port) }
	}
	replies := make(chan struct{})
	go func() {
		defer close(replies)
		m.reply(ctx, f, local, from)
	}()
	defer func() { unmark(); local.Close(); <-replies }()
	service := netip.AddrPortFrom(netip.AddrFrom4([4]byte(ipv4(m.bind))), m.port)
	idle := time.NewTicker(flowCheck)
	defer idle.Stop()
	for {
		select {
		case data := <-f.packets:
			f.used.Store(time.Now().UnixNano())
			// A port the host has not opened yet refuses a packet, not the flow.
			local.WriteToUDPAddrPort(data, service)
		case <-idle.C:
			// A device keeps no flow after its stream, however much it sends.
			if f.idle() > flowIdle || !m.host.expects(alias) {
				return
			}
		case <-ctx.Done():
			return
		}
	}
}

// fromHost reports whether a datagram is the host's, as bridge.rs does for a tunnel's.
func (m *mediaPort) fromHost(from netip.AddrPort) bool {
	service, addr := netip.AddrFrom4([4]byte(ipv4(m.bind))), from.Addr().Unmap()
	return from.Port() == m.port && (addr == service || service.IsLoopback() && addr.IsLoopback())
}

func (m *mediaPort) reply(ctx context.Context, f *flow, local *net.UDPConn, to netip.AddrPort) {
	buf := make([]byte, maxPacket)
	peer := net.UDPAddrFromAddrPort(to)
	for {
		n, from, err := local.ReadFromUDPAddrPort(buf)
		if err != nil {
			if ctx.Err() != nil || errors.Is(err, net.ErrClosed) {
				return
			}
			// The answer to a refused packet.
			time.Sleep(10 * time.Millisecond)
			continue
		}
		if !m.fromHost(from) {
			continue
		}
		f.used.Store(time.Now().UnixNano())
		// rlts_send leaves its deadline on a socket they share.
		m.socket.SetWriteDeadline(time.Now().Add(200 * time.Millisecond))
		m.socket.WriteTo(buf[:n], peer)
	}
}

func (m *mediaPort) serve() {
	defer m.close()
	buf := make([]byte, maxPacket)
	for {
		n, from, err := m.socket.ReadFrom(buf)
		if err != nil {
			return
		}
		m.receive(buf[:n], from.(*net.UDPAddr).AddrPort())
	}
}

func (m *mediaPort) close() {
	m.mu.Lock()
	defer m.mu.Unlock()
	m.closed = true
	for _, f := range m.flows {
		f.stop()
	}
}

func (n *node) serveStream(bind uint32, ports streamPorts, host streamHost) error {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	status, err := n.client.StatusWithoutPeers(ctx)
	if err != nil {
		return err
	}
	tunnel := n.socket.LocalAddr().(*net.UDPAddr).AddrPort()
	for _, port := range ports.udp {
		if port == 0 {
			continue
		}
		for _, ip := range status.TailscaleIPs {
			m := &mediaPort{node: n, bind: bind, port: port, host: host, flows: make(map[netip.AddrPort]*flow)}
			at := netip.AddrPortFrom(ip, port)
			if at == tunnel {
				// rlts_recv hands over what is not the tunnel's.
				m.socket = n.socket
				n.shared.Store(m)
			} else {
				m.socket, err = n.server.ListenPacket("udp", at.String())
				if err != nil {
					return err
				}
				go m.serve()
			}
			n.media = append(n.media, m)
		}
	}
	if ports.rtsp == 0 {
		return nil
	}
	listener, err := n.server.Listen("tcp", ":"+strconv.Itoa(int(ports.rtsp)))
	if err != nil {
		return err
	}
	go n.serveTCP(listener, bind, ports.rtsp, host.reserve)
	return nil
}

//export rlts_stream
func rlts_stream(handle uintptr, bind uint32, rtsp, video, control, audio, mic uint16, reserve C.reserve_source, mark C.mark_source, expects C.expect_device) int32 {
	if reserve == nil || mark == nil || expects == nil {
		return -1
	}
	n := cgo.Handle(handle).Value().(*node)
	host := streamHost{
		reserve: func(bind, alias uint32, port uint16) uint16 {
			return uint16(C.reserveSource(reserve, C.uint32_t(bind), C.uint32_t(alias), C.uint16_t(port)))
		},
		mark: func(bind, alias uint32, port uint16) {
			C.markSource(mark, C.uint32_t(bind), C.uint32_t(alias), C.uint16_t(port))
		},
		expects: func(alias uint32) bool { return C.expectDevice(expects, C.uint32_t(alias)) != 0 },
	}
	if err := n.serveStream(bind, streamPorts{rtsp, [4]uint16{video, control, audio, mic}}, host); err != nil {
		return -1
	}
	return 0
}
