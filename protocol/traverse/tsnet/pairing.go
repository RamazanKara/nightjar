// SPDX-License-Identifier: GPL-3.0-only
// Pairing uses ordinary GameStream TCP through the tailnet, on the host's two
// configured HTTP ports. TLS terminates in the apps. See streaming.go for the others.
package main

/*
#include <stdint.h>
typedef uint16_t (*register_source)(uint32_t, uint32_t, uint16_t);
static inline uint16_t registerSource(register_source fn, uint32_t bind, uint32_t alias, uint16_t port) {
    return fn(bind, alias, port);
}
*/
import "C"

import (
	"context"
	"encoding/binary"
	"hash/fnv"
	"io"
	"net"
	"net/netip"
	"runtime/cgo"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"tailscale.com/ipn/ipnstate"
)

var (
	tail4 = netip.MustParsePrefix("100.64.0.0/10")
	tail6 = netip.MustParsePrefix("fd7a:115c:a1e0::/48")
)

// Use only DNS names and addresses from the authenticated peer map. Never
// derive another peer's IPv4 address from the suffix of an IPv6 literal.
func peerAddress(status *ipnstate.Status, name string) netip.Addr {
	name = strings.ToLower(strings.TrimSuffix(name, "."))
	literal, err := netip.ParseAddr(name)
	if name == "" || err == nil && !tail4.Contains(literal) && !tail6.Contains(literal) {
		return netip.Addr{}
	}
	var match netip.Addr
	for _, peer := range status.Peer {
		dns := strings.ToLower(strings.TrimSuffix(peer.DNSName, "."))
		short, _, _ := strings.Cut(dns, ".")
		if err == nil {
			if !slices.Contains(peer.TailscaleIPs, literal) {
				continue
			}
		} else if name != dns && name != short {
			continue
		}
		for _, ip := range peer.TailscaleIPs {
			if tail4.Contains(ip) {
				if match.IsValid() && match != ip {
					return netip.Addr{}
				}
				match = ip
			}
		}
	}
	return match
}

//export rlts_resolve
func rlts_resolve(handle uintptr, host *C.char) uint32 {
	n := cgo.Handle(handle).Value().(*node)
	ctx, cancel := context.WithTimeout(context.Background(), 250*time.Millisecond)
	defer cancel()
	status, err := n.client.Status(ctx)
	if err != nil {
		return 0
	}
	ip := peerAddress(status, C.GoString(host))
	if !ip.Is4() {
		return 0
	}
	return binary.BigEndian.Uint32(ip.AsSlice())
}

func splice(a, b net.Conn, expired <-chan time.Time) {
	defer a.Close()
	defer b.Close()
	done := make(chan struct{})
	done2 := make(chan struct{})
	go func() { io.Copy(a, b); close(done) }()
	go func() { io.Copy(b, a); close(done2) }()
	select {
	case <-done:
	case <-done2:
	case <-expired:
	}
}

// Allow five minutes for manual PIN entry. HTTPS transfers may run much
// longer, even when only one direction is making progress.
const pairingIdle = 6 * time.Minute

type pairingConn struct {
	net.Conn
	idle *time.Timer
}

func (c pairingConn) Write(p []byte) (int, error) {
	n, err := c.Conn.Write(p)
	if n > 0 {
		c.idle.Reset(pairingIdle)
	}
	return n, err
}

func splicePairing(local, remote net.Conn) {
	idle := time.NewTimer(pairingIdle)
	defer idle.Stop()
	splice(pairingConn{local, idle}, pairingConn{remote, idle}, idle.C)
}

// Connect back to the caller's single-use loopback listener. Rust verifies
// our source endpoint before writing even the first byte of a PIN exchange.
//
//export rlts_dial
func rlts_dial(handle uintptr, ip uint32, port, local uint16, timeout uint32) uint16 {
	n := cgo.Handle(handle).Value().(*node)
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeout)*time.Millisecond)
	defer cancel()
	addr, _ := netip.AddrFromSlice(ipv4(ip))
	if !tail4.Contains(addr) {
		return 0
	}
	remote, err := n.server.Dial(ctx, "tcp", netip.AddrPortFrom(addr, port).String())
	if err != nil {
		return 0
	}
	var d net.Dialer
	bridge, err := d.DialContext(ctx, "tcp4", "127.0.0.1:"+strconv.Itoa(int(local)))
	if err != nil {
		remote.Close()
		return 0
	}
	source := bridge.LocalAddr().(*net.TCPAddr).Port
	go splice(bridge, remote, nil)
	return uint16(source)
}

// Keep aliases for the life of the process, just like the host's lockouts.
// Linear probing keeps colliding addresses in separate buckets. Neither
// endpoint port nor the chosen GameStream listener affects the identity.
type peerAliases struct {
	sync.Mutex
	used map[uint32]string
}

var aliases = peerAliases{used: make(map[uint32]string)}

func (a *peerAliases) alias(id string) uint32 {
	if id == "" {
		return 0
	}
	hash := fnv.New32a()
	hash.Write([]byte(id))
	const count = 254 * 254
	start := hash.Sum32() % count
	a.Lock()
	defer a.Unlock()
	for i := uint32(0); i < count; i++ {
		slot := (start + i) % count
		addr := uint32(0x7f4e0101) + (slot/254)<<8 + slot%254
		if prev, ok := a.used[addr]; !ok || prev == id {
			a.used[addr] = id
			return addr
		}
	}
	return 0
}

type registerSource func(bind, alias uint32, port uint16) uint16

func dialPairing(bind, alias uint32, port uint16, register registerSource) net.Conn {
	target := net.JoinHostPort(ipv4(bind).String(), strconv.Itoa(int(port)))
	source := &net.TCPAddr{IP: ipv4(alias)}
	d := net.Dialer{LocalAddr: source, Timeout: 3 * time.Second}
	if ipv4(bind).IsLoopback() {
		local, _ := d.Dial("tcp4", target)
		return local
	}
	if register == nil {
		return nil
	}
	// Windows requires a source on the bound interface. Reserve and mark
	// the exact endpoint before connect. Never retry using an unmarked port.
	source.IP = ipv4(bind)
	source.Port = int(register(bind, alias, 0))
	if source.Port == 0 {
		return nil
	}
	local, err := d.Dial("tcp4", target)
	if err != nil {
		register(bind, 0, uint16(source.Port))
		return nil
	}
	if register(bind, alias, uint16(source.Port)) == 0 {
		local.Close()
		return nil
	}
	return local
}

// peerAlias is the host's address for the device at a tailnet address, 0 for none.
// It resolves both address families to one authenticated node. Custom
// controllers may assign overlapping IPs and node IDs. Without the port: asked
// with one about an address it does not know, WhoIs holds up the whole node.
func (n *node) peerAlias(ctx context.Context, addr netip.Addr) uint32 {
	ctx, cancel := context.WithTimeout(ctx, time.Second)
	defer cancel()
	peer, err := n.client.WhoIs(ctx, addr.String())
	if err != nil || peer.Node.StableID == "" {
		return 0
	}
	return aliases.alias(n.server.ControlURL + "\x00" + string(peer.Node.StableID))
}

func (n *node) forwardTCP(remote net.Conn, from netip.Addr, bind uint32, port uint16, register registerSource) {
	defer remote.Close()
	if remote.SetDeadline(time.Now().Add(10*time.Second)) != nil {
		return
	}
	var first [1]byte
	if _, err := io.ReadFull(remote, first[:]); err != nil {
		return
	}
	// Neither HTTP nor a TLS ClientHello starts with NUL. Answer only
	// the bridge probe here, without involving a host service or PIN.
	if first[0] == 0 {
		if _, err := io.WriteString(remote, "RLTS1"); err != nil {
			return
		}
		if _, err := io.ReadFull(remote, first[:]); err != nil {
			return
		}
	}
	alias := n.peerAlias(context.Background(), from)
	if alias == 0 {
		return
	}
	local := dialPairing(bind, alias, port, register)
	if local == nil {
		return
	}
	// The initial probe deadline no longer applies to the data stream.
	if remote.SetDeadline(time.Time{}) != nil {
		local.Close()
		return
	}
	if _, err := local.Write(first[:]); err != nil {
		local.Close()
		return
	}
	splicePairing(local, remote)
}

// Connections one port serves, in all and for one tailnet address. The host
// allows a client 64 on its HTTP ports.
const (
	maxConns  = 256
	addrConns = 32
)

// slots shares a port's connections between tailnet addresses. An address is
// known before its connection says anything.
type slots struct {
	sync.Mutex
	all int
	of  map[netip.Addr]int
}

func (s *slots) take(addr netip.Addr) bool {
	s.Lock()
	defer s.Unlock()
	if s.all >= maxConns || s.of[addr] >= addrConns {
		return false
	}
	s.all++
	s.of[addr]++
	return true
}

func (s *slots) free(addr netip.Addr) {
	s.Lock()
	defer s.Unlock()
	s.all--
	if s.of[addr]--; s.of[addr] == 0 {
		delete(s.of, addr)
	}
}

func (n *node) serveTCP(listener net.Listener, bind uint32, port uint16, register registerSource) {
	conns := slots{of: make(map[netip.Addr]int)}
	for {
		remote, err := listener.Accept()
		if err != nil {
			return
		}
		from, err := netip.ParseAddrPort(remote.RemoteAddr().String())
		if err != nil || !conns.take(from.Addr()) {
			remote.Close()
			continue
		}
		go func() {
			defer conns.free(from.Addr())
			n.forwardTCP(remote, from.Addr(), bind, port, register)
		}()
	}
}

//export rlts_pairing
func rlts_pairing(handle uintptr, bind uint32, http, https uint16) int32 {
	if !ipv4(bind).IsLoopback() {
		return -1
	}
	return startPairing(handle, bind, http, https, nil)
}

//export rlts_pairing_bound
func rlts_pairing_bound(handle uintptr, bind uint32, http, https uint16, fn C.register_source) int32 {
	if fn == nil {
		return -1
	}
	return startPairing(handle, bind, http, https, func(bind, alias uint32, port uint16) uint16 {
		return uint16(C.registerSource(fn, C.uint32_t(bind), C.uint32_t(alias), C.uint16_t(port)))
	})
}

func startPairing(handle uintptr, bind uint32, http, https uint16, register registerSource) int32 {
	n := cgo.Handle(handle).Value().(*node)
	for _, port := range []uint16{http, https} {
		listener, err := n.server.Listen("tcp", ":"+strconv.Itoa(int(port)))
		if err != nil {
			return -1
		}
		go n.serveTCP(listener, bind, port, register)
	}
	return 0
}
