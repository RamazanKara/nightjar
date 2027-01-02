"""Lightweight private-LAN discovery for Rubylight PCs (_nvstream._tcp.local.).

Uses only Python 3.8+ standard library sockets so it works on both Kodi 21 (Omega) and
Kodi 22 (Piers) without extra dependencies. Strictly accepts only RFC1918 private IPv4
addresses (rejecting public, loopback, link-local, and multicast addresses) and honors
the advertised SRV port.
"""

import ipaddress
import socket
import struct
import time

MDNS_ADDR = ("224.0.0.251", 5353)
SERVICE = "_nvstream._tcp.local"
DEFAULT_HTTP_PORT = 47989

_RFC1918_NETWORKS = (
    ipaddress.IPv4Network("10.0.0.0/8"),
    ipaddress.IPv4Network("172.16.0.0/12"),
    ipaddress.IPv4Network("192.168.0.0/16"),
)


def is_private_lan_ipv4(ip_text):
    """Return True strictly for RFC1918 private unicast IPv4 addresses."""
    try:
        addr = ipaddress.IPv4Address(ip_text)
    except ValueError:
        return False
    if (
        addr.is_loopback
        or addr.is_link_local
        or addr.is_multicast
        or addr.is_unspecified
        or addr.is_reserved
    ):
        return False
    return any(addr in net for net in _RFC1918_NETWORKS)


def _encode_qname(name):
    out = bytearray()
    for label in name.strip(".").split("."):
        raw = label.encode("utf-8")
        out.append(len(raw))
        out.extend(raw)
    out.append(0)
    return bytes(out)


def build_ptr_query(service=SERVICE):
    header = struct.pack("!HHHHHH", 0, 0, 1, 0, 0, 0)
    return header + _encode_qname(service) + struct.pack("!HH", 12, 1)


def _read_name(packet, offset):
    labels = []
    seen = set()
    pos = offset
    jumped = False
    end_pos = offset
    while pos < len(packet):
        if pos in seen:
            break
        seen.add(pos)
        length = packet[pos]
        if length == 0:
            if not jumped:
                end_pos = pos + 1
            break
        if (length & 0xC0) == 0xC0:
            if pos + 1 >= len(packet):
                break
            ptr = ((length & 0x3F) << 8) | packet[pos + 1]
            if not jumped:
                end_pos = pos + 2
            pos = ptr
            jumped = True
            continue
        pos += 1
        labels.append(packet[pos : pos + length].decode("utf-8", errors="replace"))
        pos += length
    return ".".join(labels), end_pos


def parse_mdns_response(packet):
    """Extract SRV/A/PTR records describing private-LAN _nvstream._tcp.local. hosts."""
    if len(packet) < 12:
        return []
    _tid, _flags, qdcount, ancount, nscount, arcount = struct.unpack("!HHHHHH", packet[:12])
    pos = 12
    for _ in range(qdcount):
        _, pos = _read_name(packet, pos)
        pos += 4

    ptrs = []
    srvs = {}
    addrs = {}
    for _ in range(ancount + nscount + arcount):
        if pos >= len(packet):
            break
        name, pos = _read_name(packet, pos)
        if pos + 10 > len(packet):
            break
        rtype, _rclass, _ttl, rdlen = struct.unpack("!HHIH", packet[pos : pos + 10])
        pos += 10
        rdata_start = pos
        rdata_end = pos + rdlen
        if rdata_end > len(packet):
            break
        if rtype == 12 and name.lower().startswith(SERVICE.lower()):
            instance, _ = _read_name(packet, rdata_start)
            if instance:
                ptrs.append(instance)
        elif rtype == 33 and rdlen >= 6:
            _prio, _weight, port = struct.unpack("!HHH", packet[rdata_start : rdata_start + 6])
            target, _ = _read_name(packet, rdata_start + 6)
            srvs[name.lower()] = (target.lower(), port)
        elif rtype == 1 and rdlen == 4:
            addrs[name.lower()] = socket.inet_ntoa(packet[rdata_start:rdata_end])
        pos = rdata_end

    found = []
    for instance in ptrs:
        srv = srvs.get(instance.lower())
        if not srv:
            continue
        target, port = srv
        ip = addrs.get(target)
        if not ip or not is_private_lan_ipv4(ip):
            continue
        short_name = instance.split("._nvstream", 1)[0].strip()
        if not short_name:
            continue
        http_port = port if 1 <= port <= 65535 else DEFAULT_HTTP_PORT
        found.append(
            {
                "id": "",
                "name": short_name,
                "address": ip,
                "http_port": http_port,
                "state": "unpaired",
                "paired": False,
                "can_wake": False,
            }
        )
    return found


def discover_lan(timeout=1.5):
    """Send a single _nvstream._tcp.local. mDNS query and collect responding LAN PCs."""
    results = {}
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
    sock.settimeout(0.25)
    try:
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_TTL, 2)
        sock.sendto(build_ptr_query(), MDNS_ADDR)
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                data, _addr = sock.recvfrom(4096)
            except socket.timeout:
                continue
            except OSError:
                break
            for host in parse_mdns_response(data):
                key = (host["address"], host["http_port"], host["name"].lower())
                results[key] = host
    except OSError:
        return []
    finally:
        sock.close()
    return list(results.values())
