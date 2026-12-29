// SPDX-License-Identifier: GPL-3.0-only
// Pairing uses ordinary GameStream TCP through the tailnet. Only the two
// configured GameStream ports are exposed. TLS terminates in the apps.
package main

import "C"

import (
	"context"
	"encoding/binary"
	"io"
	"net"
	"net/netip"
	"runtime/cgo"
	"slices"
	"strconv"
	"strings"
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

func splice(a, b net.Conn) {
	defer a.Close()
	defer b.Close()
	done := make(chan struct{})
	done2 := make(chan struct{})
	go func() { io.Copy(a, b); close(done) }()
	go func() { io.Copy(b, a); close(done2) }()
	select {
	case <-done:
	case <-done2:
	}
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
	go splice(bridge, remote)
	return uint16(source)
}

func servePairing(listener net.Listener, target string) {
	slots := make(chan struct{}, 64)
	for {
		remote, err := listener.Accept()
		if err != nil {
			return
		}
		select {
		case slots <- struct{}{}:
		default:
			remote.Close()
			continue
		}
		go func() {
			defer func() { <-slots }()
			// 127.78/16 is always WAN in traverse::peers, even before
			// accept and after close. Never forward from a trusted source.
			d := net.Dialer{LocalAddr: &net.TCPAddr{IP: net.IPv4(127, 78, 255, 254)}, Timeout: 3 * time.Second}
			local, err := d.Dial("tcp4", target)
			if err != nil {
				remote.Close()
				return
			}
			splice(local, remote)
		}()
	}
}

//export rlts_pairing
func rlts_pairing(handle uintptr, bind uint32, http, https uint16) int32 {
	n := cgo.Handle(handle).Value().(*node)
	for _, port := range []uint16{http, https} {
		service := strconv.Itoa(int(port))
		listener, err := n.server.Listen("tcp", ":"+service)
		if err != nil {
			return -1
		}
		go servePairing(listener, net.JoinHostPort(ipv4(bind).String(), service))
	}
	return 0
}
