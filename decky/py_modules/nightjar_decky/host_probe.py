"""Non-blocking HTTPS/HTTP status probe for paired Nightjar / Sunshine / Rubylight hosts."""

from __future__ import annotations

import base64
import concurrent.futures
import hashlib
import hmac
import http.client
import os
import socket
import ssl
import tempfile
import uuid
from dataclasses import dataclass
from typing import Any, Sequence
from urllib.parse import urlencode

from ._compat import ET
from .config import CachedApp, ClientIdentity, PairedHost

DEFAULT_PROBE_TIMEOUT_SECS = 1.5
MAX_RESPONSE_BYTES = 512 * 1024
MAX_QUICK_APPS = 8


@dataclass(frozen=True)
class HostProbeResult:
    """Live reachability and running-game snapshot for one paired host."""

    host: PairedHost
    online: bool
    paired_live: bool | None
    running_app_id: int
    running_app_name: str | None
    running_app_uuid: str | None
    active_address: str | None
    transport: str
    apps: tuple[CachedApp, ...]
    hostname_live: str | None = None
    app_version: str | None = None
    error: str | None = None

    @property
    def running_app_ref(self) -> str | None:
        if self.running_app_uuid:
            return self.running_app_uuid
        return self.running_app_name

    def to_dict(self) -> dict[str, Any]:
        return {
            "unique_id": self.host.unique_id,
            "cli_ref": self.host.cli_ref,
            "name": self.host.display_name,
            "host_name": self.hostname_live or self.host.name,
            "address": self.active_address or self.host.address,
            "online": self.online,
            "paired": self.host.paired if self.paired_live is None else self.paired_live,
            "can_wake": self.host.can_wake,
            "running_app_id": self.running_app_id,
            "running_app_name": self.running_app_name,
            "running_app_ref": self.running_app_ref,
            "transport": self.transport,
            "app_version": self.app_version,
            "apps": [app.to_dict() for app in self.apps[:MAX_QUICK_APPS]],
            "error": self.error,
        }


def pem_cert_sha256(pem: str) -> bytes | None:
    """Compute the SHA-256 digest of the first X.509 certificate in a PEM string."""
    begin = "-----BEGIN CERTIFICATE-----"
    end = "-----END CERTIFICATE-----"
    start_idx = pem.find(begin)
    if start_idx < 0:
        return None
    end_idx = pem.find(end, start_idx + len(begin))
    if end_idx < 0:
        return None
    body = "".join(pem[start_idx + len(begin) : end_idx].split())
    if not body:
        return None
    try:
        der = base64.b64decode(body, validate=True)
    except ValueError:
        return None
    return hashlib.sha256(der).digest()


def build_client_ssl_context(identity: ClientIdentity) -> ssl.SSLContext:
    """Create a TLS client context using Nightjar's paired client certificate & key.

    GameStream / Sunshine / Rubylight hosts present self-signed certificates that
    clients pin by certificate digest rather than a public CA, so hostname and CA
    checks are disabled here and the peer DER SHA-256 fingerprint is verified
    explicitly against `host.server_certificate` after the handshake.
    """
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE

    tmp_path: str | None = None
    try:
        fd, tmp_path = tempfile.mkstemp(prefix="nightjar-decky-", suffix=".pem")
        try:
            if os.name == "posix":
                os.fchmod(fd, 0o600)
            payload = (
                identity.certificate_pem.strip()
                + "\n"
                + identity.private_key_pem.strip()
                + "\n"
            ).encode("utf-8")
            os.write(fd, payload)
        finally:
            os.close(fd)
        ctx.load_cert_chain(certfile=tmp_path, keyfile=tmp_path)
    finally:
        if tmp_path:
            try:
                os.unlink(tmp_path)
            except OSError:
                pass
    return ctx


class _CertificatePinError(ssl.SSLError):
    """Raised when peer TLS certificate pinning fails for a candidate address."""


def _is_pin_error(exc: ssl.SSLError) -> bool:
    if isinstance(exc, _CertificatePinError):
        return True
    msg = str(exc).lower()
    return (
        "mismatch" in msg
        or "no tls certificate" in msg
        or "certificate verification" in msg
    )


class _PinnedHTTPSConnection(http.client.HTTPSConnection):
    """HTTPSConnection that enforces a pinned server certificate SHA-256 digest."""

    def __init__(
        self,
        host: str,
        port: int,
        *,
        timeout: float,
        context: ssl.SSLContext,
        expected_sha256: bytes,
    ) -> None:
        super().__init__(host=host, port=port, timeout=timeout, context=context)
        self._expected_sha256 = expected_sha256

    def connect(self) -> None:
        super().connect()
        sock = self.sock
        if not isinstance(sock, ssl.SSLSocket):
            self.close()
            raise _CertificatePinError("TLS socket unavailable for certificate verification")
        peer_der = sock.getpeercert(binary_form=True)
        if not peer_der:
            self.close()
            raise _CertificatePinError("Peer presented no TLS certificate")
        actual = hashlib.sha256(peer_der).digest()
        if not hmac.compare_digest(actual, self._expected_sha256):
            self.close()
            raise _CertificatePinError("Pinned host certificate mismatch")


def parse_serverinfo_xml(body: bytes) -> dict[str, Any] | None:
    """Parse `/serverinfo` XML into a compact dictionary."""
    try:
        root = ET.fromstring(body)
    except ET.ParseError:
        return None
    if root.tag != "root":
        return None
    status_code = (root.attrib.get("status_code") or "").strip()
    if status_code and status_code != "200":
        return None

    def text(tag: str) -> str:
        el = root.find(tag)
        return (el.text or "").strip() if el is not None else ""

    state = text("state")
    try:
        current_game = int(text("currentgame") or "0")
    except ValueError:
        current_game = 0
    if not state.endswith("_BUSY"):
        current_game = 0

    current_game_uuid = (text("currentgameuuid") or None) if current_game > 0 else None

    pair_raw = text("PairStatus")
    paired_live = pair_raw == "1" if pair_raw in ("0", "1") else None

    try:
        https_port = int(text("HttpsPort") or "0")
    except ValueError:
        https_port = 0

    return {
        "hostname": text("hostname") or None,
        "state": state,
        "current_game": max(0, current_game),
        "current_game_uuid": current_game_uuid,
        "paired_live": paired_live,
        "app_version": text("appversion") or None,
        "https_port": https_port if 1 <= https_port <= 65535 else 0,
    }


def parse_applist_xml(body: bytes, running_app_id: int = 0) -> tuple[CachedApp, ...]:
    """Parse `/applist` XML into `CachedApp` tuples."""
    try:
        root = ET.fromstring(body)
    except ET.ParseError:
        return ()
    if root.tag != "root":
        return ()

    apps: list[CachedApp] = []
    seen: set[int] = set()
    for app_el in root.findall("App"):
        id_el = app_el.find("ID")
        title_el = app_el.find("AppTitle")
        uuid_el = app_el.find("UUID")
        if id_el is None or title_el is None:
            continue
        try:
            app_id = int((id_el.text or "").strip())
        except ValueError:
            continue
        title = (title_el.text or "").strip().lstrip("\u200b\u200c")
        if app_id <= 0 or not title or app_id in seen:
            continue
        seen.add(app_id)
        apps.append(
            CachedApp(
                id=app_id,
                name=title,
                uuid=(uuid_el.text or "").strip() if uuid_el is not None else "",
                running=(running_app_id > 0 and app_id == running_app_id),
            )
        )
    return tuple(apps)


def _request_path(endpoint: str, unique_id: str) -> str:
    query = urlencode({"uniqueid": unique_id, "uuid": uuid.uuid4().hex})
    return f"/{endpoint}?{query}"


def _fetch_https(
    address: str,
    port: int,
    path: str,
    *,
    timeout: float,
    ssl_ctx: ssl.SSLContext,
    expected_sha256: bytes,
) -> bytes:
    conn = _PinnedHTTPSConnection(
        address,
        port,
        timeout=timeout,
        context=ssl_ctx,
        expected_sha256=expected_sha256,
    )
    try:
        conn.request("GET", path, headers={"Connection": "close"})
        resp = conn.getresponse()
        if resp.status != 200:
            raise OSError(f"HTTP {resp.status}")
        return resp.read(MAX_RESPONSE_BYTES)
    finally:
        conn.close()


def _fetch_http(address: str, port: int, path: str, *, timeout: float) -> bytes:
    conn = http.client.HTTPConnection(address, port, timeout=timeout)
    try:
        conn.request("GET", path, headers={"Connection": "close"})
        resp = conn.getresponse()
        if resp.status != 200:
            raise OSError(f"HTTP {resp.status}")
        return resp.read(MAX_RESPONSE_BYTES)
    finally:
        conn.close()


def _resolve_running_app(
    running_app_id: int,
    live_apps: Sequence[CachedApp],
    cached_apps: Sequence[CachedApp],
) -> tuple[str | None, str | None]:
    if running_app_id <= 0:
        return None, None
    for source in (live_apps, cached_apps):
        for app in source:
            if app.id == running_app_id:
                return app.name, (app.uuid or None)
    return None, None


def probe_host(
    host: PairedHost,
    identity: ClientIdentity | None,
    *,
    timeout: float = DEFAULT_PROBE_TIMEOUT_SECS,
    ssl_ctx: ssl.SSLContext | None = None,
) -> HostProbeResult:
    """Probe a single host over pinned HTTPS (when paired) with HTTP fallback."""
    addresses = host.candidate_addresses or ((host.address,) if host.address else ())
    if not addresses:
        return HostProbeResult(
            host=host,
            online=False,
            paired_live=None,
            running_app_id=0,
            running_app_name=None,
            running_app_uuid=None,
            active_address=None,
            transport="none",
            apps=host.cached_apps,
            error="No address saved for host",
        )

    uid = identity.unique_id if identity else "0123456789ABCDEF"
    pinned_sha = pem_cert_sha256(host.server_certificate) if host.server_certificate else None
    client_ctx = ssl_ctx
    if client_ctx is None and identity is not None and pinned_sha is not None:
        try:
            client_ctx = build_client_ssl_context(identity)
        except (OSError, ssl.SSLError):
            client_ctx = None

    last_error: str | None = None

    # Prefer pinned mutual-TLS HTTPS when paired identity & host cert exist.
    if client_ctx is not None and pinned_sha is not None:
        pin_failure: tuple[str, str] | None = None
        for addr in addresses:
            try:
                body = _fetch_https(
                    addr,
                    host.https_port,
                    _request_path("serverinfo", uid),
                    timeout=timeout,
                    ssl_ctx=client_ctx,
                    expected_sha256=pinned_sha,
                )
                info = parse_serverinfo_xml(body)
                if info is None:
                    last_error = "Invalid /serverinfo XML"
                    continue
                running_id = info["current_game"]
                live_apps: tuple[CachedApp, ...] = ()
                if info["paired_live"] is not False:
                    try:
                        applist_body = _fetch_https(
                            addr,
                            host.https_port,
                            _request_path("applist", uid),
                            timeout=timeout,
                            ssl_ctx=client_ctx,
                            expected_sha256=pinned_sha,
                        )
                        live_apps = parse_applist_xml(applist_body, running_app_id=running_id)
                    except (OSError, ssl.SSLError, http.client.HTTPException):
                        live_apps = ()

                apps = live_apps or tuple(
                    CachedApp(
                        id=app.id,
                        name=app.name,
                        uuid=app.uuid,
                        running=(running_id > 0 and app.id == running_id),
                    )
                    for app in host.cached_apps
                )
                running_name, running_uuid = _resolve_running_app(
                    running_id, live_apps, host.cached_apps
                )
                if not running_uuid and info["current_game_uuid"]:
                    running_uuid = info["current_game_uuid"]
                return HostProbeResult(
                    host=host,
                    online=True,
                    paired_live=info["paired_live"],
                    running_app_id=running_id,
                    running_app_name=running_name,
                    running_app_uuid=running_uuid,
                    active_address=addr,
                    transport="https",
                    apps=apps,
                    hostname_live=info["hostname"],
                    app_version=info["app_version"],
                    error=None,
                )
            except ssl.SSLError as exc:
                last_error = str(exc)
                # Record any pin error so we never downgrade to unauthenticated HTTP, while
                # still probing the remaining candidate addresses in case an old IP was reassigned.
                if _is_pin_error(exc) and pin_failure is None:
                    pin_failure = (addr, last_error)
            except (OSError, socket.timeout, http.client.HTTPException) as exc:
                last_error = str(exc)

        if pin_failure is not None:
            return HostProbeResult(
                host=host,
                online=False,
                paired_live=False,
                running_app_id=0,
                running_app_name=None,
                running_app_uuid=None,
                active_address=pin_failure[0],
                transport="https",
                apps=host.cached_apps,
                error=pin_failure[1],
            )

    # HTTP /serverinfo fallback for hosts where HTTPS is unavailable or identity is absent.
    for addr in addresses:
        try:
            body = _fetch_http(
                addr,
                host.http_port,
                _request_path("serverinfo", uid),
                timeout=timeout,
            )
            info = parse_serverinfo_xml(body)
            if info is None:
                last_error = "Invalid /serverinfo XML"
                continue
            running_id = info["current_game"]
            apps = tuple(
                CachedApp(
                    id=app.id,
                    name=app.name,
                    uuid=app.uuid,
                    running=(running_id > 0 and app.id == running_id),
                )
                for app in host.cached_apps
            )
            running_name, running_uuid = _resolve_running_app(running_id, (), host.cached_apps)
            if not running_uuid and info["current_game_uuid"]:
                running_uuid = info["current_game_uuid"]
            return HostProbeResult(
                host=host,
                online=True,
                paired_live=info["paired_live"],
                running_app_id=running_id,
                running_app_name=running_name,
                running_app_uuid=running_uuid,
                active_address=addr,
                transport="http",
                apps=apps,
                hostname_live=info["hostname"],
                app_version=info["app_version"],
                error=None,
            )
        except (OSError, socket.timeout, http.client.HTTPException) as exc:
            last_error = str(exc)

    return HostProbeResult(
        host=host,
        online=False,
        paired_live=None,
        running_app_id=0,
        running_app_name=None,
        running_app_uuid=None,
        active_address=None,
        transport="offline",
        apps=host.cached_apps,
        error=last_error,
    )


def probe_hosts(
    hosts: Sequence[PairedHost],
    identity: ClientIdentity | None,
    *,
    timeout: float = DEFAULT_PROBE_TIMEOUT_SECS,
) -> list[HostProbeResult]:
    """Probe all hosts concurrently, preserving input order."""
    if not hosts:
        return []

    shared_ctx: ssl.SSLContext | None = None
    if identity is not None:
        try:
            shared_ctx = build_client_ssl_context(identity)
        except (OSError, ssl.SSLError):
            shared_ctx = None

    max_workers = min(8, len(hosts))
    with concurrent.futures.ThreadPoolExecutor(max_workers=max_workers) as pool:
        futures = [
            pool.submit(probe_host, host, identity, timeout=timeout, ssl_ctx=shared_ctx)
            for host in hosts
        ]
        return [future.result() for future in futures]
