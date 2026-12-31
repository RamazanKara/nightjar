// Package main provides the in-process Tailscale UDP socket to rubylight-traverse.
// SPDX-License-Identifier: GPL-3.0-only
package main

import "C"

import (
	"context"
	"encoding/binary"
	"errors"
	"net"
	"net/netip"
	"net/url"
	"os"
	"path/filepath"
	"runtime/cgo"
	"slices"
	"sync/atomic"
	"time"
	"unsafe"

	"tailscale.com/client/local"
	"tailscale.com/feature/buildfeatures"
	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tsnet"
	"tailscale.com/types/logger"
)

func main() {}

// Rust owns one handle until the last Arc drops. Packet I/O and status
// queries run concurrently. No Go pointers escape or caller buffers persist.
type node struct {
	server          *tsnet.Server
	client          *local.Client
	socket          net.PacketConn
	retryingStartup bool
	loginStarted    bool
	media           []*mediaPort
	shared          atomic.Pointer[mediaPort] // the media port on the tunnel's own socket
}

func (n *node) close() {
	for _, m := range n.media {
		m.close()
		m.socket.Close()
	}
	if n.socket != nil {
		n.socket.Close()
	}
	n.server.Close()
}

func start(dir, control, hostname string) (*node, error) {
	server := &tsnet.Server{
		Dir:        dir,
		ControlURL: control,
		Hostname:   hostname,
		UserLogf:   logger.Discard, // login URLs belong only in the enrollment UI
	}
	client, err := server.LocalClient()
	if err != nil {
		return nil, err
	}
	return &node{server: server, client: client}, nil
}

//export rlts_start_v2
func rlts_start_v2(state, network, hostname *C.char) uintptr {
	dir, control, name := C.GoString(state), C.GoString(network), C.GoString(hostname)
	if !filepath.IsAbs(dir) || buildfeatures.HasLogTail {
		return 0
	}
	if control == "" {
		control = ipn.DefaultControlURL
	}
	if !validURL(control) || !validHostname(name) {
		return 0
	}
	// tsnet otherwise auto-enrolls from the enclosing process environment.
	for _, key := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CLIENT_SECRET", "TS_CLIENT_ID", "TS_ID_TOKEN", "TSNET_FORCE_LOGIN"} {
		if os.Getenv(key) != "" {
			return 0
		}
	}
	n, err := start(dir, control, name)
	if err != nil {
		return 0
	}
	return uintptr(cgo.NewHandle(n))
}

func validHostname(s string) bool {
	if len(s) == 0 || len(s) > 63 || s[0] == '-' || s[len(s)-1] == '-' {
		return false
	}
	for _, c := range []byte(s) {
		if !((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-') {
			return false
		}
	}
	return true
}

// StartLoginInteractive does not clear a previously cached expired AuthURL while
// controlclient mints a new one asynchronously. Wait for the IPN bus BrowseToURL
// notification (without initial state) so rlts_poll reads the fresh URL.
func (n *node) login(ctx context.Context) error {
	watcher, err := n.client.WatchIPNBus(ctx, 0)
	if err != nil {
		return err
	}
	defer watcher.Close()
	if err := n.client.StartLoginInteractive(ctx); err != nil {
		return err
	}
	for {
		notify, err := watcher.Next()
		if err != nil {
			return err
		}
		if notify.BrowseToURL != nil && *notify.BrowseToURL != "" {
			return nil
		}
		if notify.State != nil &&
			*notify.State != ipn.NeedsLogin &&
			*notify.State != ipn.Starting &&
			*notify.State != ipn.NoState {
			return errors.New("not awaiting login")
		}
	}
}

//export rlts_login
func rlts_login(handle uintptr) int32 {
	n := cgo.Handle(handle).Value().(*node)
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	if err := n.login(ctx); err != nil {
		return -1
	}
	return 0
}

func validURL(s string) bool {
	u, err := url.Parse(s)
	return err == nil && u.Scheme == "https" && u.Hostname() != "" && u.User == nil
}

//export rlts_close
func rlts_close(handle uintptr) {
	h := cgo.Handle(handle)
	h.Value().(*node).close()
	h.Delete()
}

func needsLoginAgain(status *ipnstate.Status) bool {
	return status.Self != nil && (status.Self.Expired ||
		(status.Self.KeyExpiry != nil && !status.Self.KeyExpiry.IsZero() && status.Self.KeyExpiry.Before(time.Now())))
}

// Poll only at startup. A running node binds one IPv4 socket on its own
// netstack. Explicitly set RouteAll, whose default varies across systems.
func (n *node) poll(port uint16, routes bool) (netip.AddrPort, string, int32, bool) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Second)
	defer cancel()
	status, err := n.client.StatusWithoutPeers(ctx)
	if err != nil {
		// During enrollment the local API can miss a query while bringing
		// up the netstack. Return to Rust for cancellation before retrying.
		if !n.retryingStartup {
			n.retryingStartup = true
			return netip.AddrPort{}, "", 0, false
		}
		return netip.AddrPort{}, "", -1, false
	}
	n.retryingStartup = false
	expired := needsLoginAgain(status)
	switch status.BackendState {
	case "Running":
		n.loginStarted = false
		_, err = n.client.EditPrefs(ctx, &ipn.MaskedPrefs{Prefs: ipn.Prefs{RouteAll: routes}, RouteAllSet: true})
		if err != nil {
			return netip.AddrPort{}, "", -2, false
		}
		for _, ip := range status.TailscaleIPs {
			if ip.Is4() {
				n.socket, err = n.server.ListenPacket("udp4", netip.AddrPortFrom(ip, port).String())
				if err != nil {
					return netip.AddrPort{}, "", -3, false
				}
				return n.socket.LocalAddr().(*net.UDPAddr).AddrPort(), "", 1, false
			}
		}
		return netip.AddrPort{}, "", -4, false
	case "Stopped":
		return netip.AddrPort{}, "", -5, false
	case "NeedsMachineAuth":
		return netip.AddrPort{}, "", -6, false
	case "NeedsLogin":
		if status.AuthURL == "" {
			if !n.loginStarted {
				n.loginStarted = true
				loginCtx, loginCancel := context.WithTimeout(context.Background(), 2*time.Second)
				if err := n.client.StartLoginInteractive(loginCtx); err != nil {
					n.loginStarted = false
				}
				loginCancel()
			}
			return netip.AddrPort{}, "", 0, expired
		}
		return netip.AddrPort{}, status.AuthURL, 0, expired
	default:
		return netip.AddrPort{}, status.AuthURL, 0, expired
	}
}

// 0 waiting, 1 bound, >1 length of the HTTPS login URL, negative on failure.
// again is set when the node key expired and Tailscale asks to sign in again.
//
//export rlts_poll
func rlts_poll(handle uintptr, port uint16, routes uint8, ip *uint32, bound *uint16, login *byte, size int32, again *byte) int32 {
	addr, auth, code, reauth := cgo.Handle(handle).Value().(*node).poll(port, routes != 0)
	if reauth {
		*again = 1
	}
	if code == 1 {
		*ip, *bound = binary.BigEndian.Uint32(addr.Addr().AsSlice()), addr.Port()
	} else if auth != "" {
		if !validURL(auth) || len(auth) > int(size) {
			return -7
		}
		return int32(copy(unsafe.Slice(login, size), auth))
	}
	return code
}

func ipv4(ip uint32) net.IP {
	return binary.BigEndian.AppendUint32(nil, ip)
}

// Direct packets can continue during a controller outage. Only invalidate
// an established socket on evidence that its authorization or address changed.
// A real packet I/O failure also ends the Rust receive loop.
func keepBinding(status *ipnstate.Status, bound netip.Addr) bool {
	if status == nil {
		return true
	}
	if status.AuthURL != "" || (status.Self != nil && status.Self.Expired) {
		return false
	}
	switch status.BackendState {
	case "NeedsLogin", "NeedsMachineAuth", "Stopped":
		return false
	case "Running":
		if !status.HaveNodeKey {
			return false
		}
		if len(status.TailscaleIPs) != 0 || (status.Self != nil && status.Self.InNetworkMap) {
			return slices.Contains(status.TailscaleIPs, bound)
		}
	}
	return true
}

//export rlts_healthy
func rlts_healthy(handle uintptr, ip uint32) int32 {
	n := cgo.Handle(handle).Value().(*node)
	ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
	defer cancel()
	status, err := n.client.StatusWithoutPeers(ctx)
	bound, _ := netip.AddrFromSlice(ipv4(ip))
	if err == nil && !keepBinding(status, bound) {
		return 0
	}
	return 1
}

//export rlts_send
func rlts_send(handle uintptr, data *byte, size int32, ip uint32, port uint16) int32 {
	socket := cgo.Handle(handle).Value().(*node).socket
	if socket.SetWriteDeadline(time.Now().Add(200*time.Millisecond)) != nil {
		return -1
	}
	n, err := socket.WriteTo(unsafe.Slice(data, size), &net.UDPAddr{IP: ipv4(ip), Port: int(port)})
	if err != nil {
		return -1
	}
	return int32(n)
}

//export rlts_recv
func rlts_recv(handle uintptr, data *byte, size int32, ip *uint32, port *uint16) int32 {
	node := cgo.Handle(handle).Value().(*node)
	socket := node.socket
	if socket.SetReadDeadline(time.Now().Add(200*time.Millisecond)) != nil {
		return -1
	}
	buf := unsafe.Slice(data, size)
	for {
		n, peer, err := socket.ReadFrom(buf)
		if err != nil {
			var e net.Error
			if errors.As(err, &e) && e.Timeout() {
				return -2
			}
			return -1
		}
		addr := peer.(*net.UDPAddr)
		if m := node.shared.Load(); m != nil && !tunnelDatagram(buf[:n]) {
			m.receive(buf[:n], addr.AddrPort())
			continue
		}
		*ip, *port = binary.BigEndian.Uint32(addr.IP.To4()), uint16(addr.Port)
		return int32(n)
	}
}

func peerPath(p *ipnstate.PeerStatus) int32 {
	// Relay is also set for idle nodes (their home DERP), so require activity.
	switch {
	case !p.Active:
		return 0
	case p.PeerRelay != "":
		return 2
	case p.CurAddr != "":
		return 1
	case p.Relay != "":
		return 3
	default:
		return 0
	}
}

//export rlts_path
func rlts_path(handle uintptr, ip uint32) int32 {
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	status, err := cgo.Handle(handle).Value().(*node).client.Status(ctx)
	if err == nil {
		addr, _ := netip.AddrFromSlice(ipv4(ip))
		for _, p := range status.Peer {
			if slices.Contains(p.TailscaleIPs, addr) {
				return peerPath(p)
			}
		}
	}
	return 0
}
