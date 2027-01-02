//! ENet UDP socket wrapper: QoS marking watch, roaming inbox, wake filtering, readiness
//! polling and disconnect intercept.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use rubylight_protocol::roaming::is_roaming;
use rusty_enet::{MTU_MAX, PacketReceived};

use super::Warn;
use crate::priority;

/// Control socket buffers: room for the input a stall on this thread leaves queued in the kernel
/// (receive: the host's replies and rumble; send: a burst of input and acknowledgements).
const CONTROL_RECV_BUFFER: usize = 256 * 1024;
const CONTROL_SEND_BUFFER: usize = 128 * 1024;
/// Roaming datagrams set aside between services at most; the host sends one per PROBE.
const MAX_ROAM_INBOX: usize = 8;
/// Most skipped wakes, non-host datagrams or transient errors drained per [`ControlSocket::receive`]
/// call so a flood cannot starve the control thread's stop check or transmit timers.
const MAX_SKIPPED_PER_RECEIVE: usize = 64;

fn set_control_buffers(socket: &UdpSocket) {
    // rusty_enet's UdpSocket::init leaves the buffer sizes at the OS default (its TODO: std
    // cannot set them), so they are set here. A refusal keeps the default.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let socket = socket2::SockRef::from(socket);
        let _ = socket.set_recv_buffer_size(CONTROL_RECV_BUFFER);
        let _ = socket.set_send_buffer_size(CONTROL_SEND_BUFFER);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = socket;
}

/// Codes of sends and receives that only mean a datagram was lost, which ENet treats as
/// packet loss: unreachable networks and hosts during a roam, ICMP port unreachable,
/// oversized UDP datagrams (`WSAEMSGSIZE` / `EMSGSIZE`), full kernel queues (`ENOBUFS`) and
/// local firewall drops (`EPERM`).
pub(super) fn datagram_lost(error: &io::Error) -> bool {
    #[cfg(windows)]
    const LOST: &[i32] = &[10040, 10050, 10051, 10052, 10055, 10064, 10065];
    // POSIX/Unix (Linux, Android, macOS, iOS): errno codes indicating a dropped UDP datagram.
    #[cfg(unix)]
    const LOST: &[i32] = &[
        libc::EPERM,
        libc::EMSGSIZE,
        libc::ENOBUFS,
        libc::ENETDOWN,
        libc::ENETUNREACH,
        libc::ENETRESET,
        libc::EHOSTDOWN,
        libc::EHOSTUNREACH,
    ];
    // Non-Windows, non-Unix platforms rely solely on std::io::ErrorKind matching below.
    #[cfg(not(any(windows, unix)))]
    const LOST: &[i32] = &[];
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::AddrNotAvailable
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
    ) || error
        .raw_os_error()
        .is_some_and(|code| LOST.contains(&code))
}

/// Whether a datagram addressed to peer 0 is exactly one ENet disconnect command (without a
/// checksum or compression). Returns whether it is unsequenced.
pub(super) fn enet_disconnect(datagram: &[u8]) -> Option<bool> {
    const FLAG_COMPRESSED: u16 = 1 << 14;
    const FLAG_SENT_TIME: u16 = 1 << 15;
    const FLAGS_AND_SESSION: u16 = 0xF000;
    const COMMAND_DISCONNECT: u8 = 4;
    const COMMAND_FLAG_UNSEQUENCED: u8 = 1 << 6;
    const DISCONNECT_BYTES: usize = 8;
    if datagram.len() < 2 {
        return None;
    }
    let peer_id = u16::from_be_bytes([datagram[0], datagram[1]]);
    if peer_id & FLAG_COMPRESSED != 0 || peer_id & !FLAGS_AND_SESSION != 0 {
        return None;
    }
    let header = if peer_id & FLAG_SENT_TIME != 0 { 4 } else { 2 };
    if datagram.len() != header + DISCONNECT_BYTES || datagram[header] & 0x0F != COMMAND_DISCONNECT
    {
        return None;
    }
    Some(datagram[header] & COMMAND_FLAG_UNSEQUENCED != 0)
}

/// The ENet socket: drops wake datagrams, sets roaming datagrams aside, notes when the host
/// was last heard, and holds back a host disconnect so receives queued before it are not
/// lost (Nightjar's disconnect intercept), handing it to ENet once they are processed.
pub(super) struct ControlSocket {
    /// Windows' marking: the qWAVE flow each socket joins at its first send. Declared BEFORE
    /// `socket` so `ControlFlow::drop` removes the flow while the Winsock handle is still open.
    pub(super) flow: Option<priority::ControlFlow>,
    /// OS-native interruptible sub-ms readiness waiter (`WSAEventSelect` + high-res waitable
    /// timer on Windows, `kqueue` on Apple, `ppoll`/`poll` on other Unix). Declared BEFORE
    /// `socket` so its handles close before the socket drops.
    pub(super) waiter: ReadinessWaiter,
    pub(super) socket: UdpSocket,
    /// Connected peer IP for this session (set after ENet handshake completes); datagrams >= 2
    /// bytes from other IPs are ignored.
    pub(super) host_ip: Option<IpAddr>,
    /// Roaming datagrams for [`crate::roaming::Roaming::handle_datagram`]; ENet would drop them.
    pub(super) roam_inbox: VecDeque<Vec<u8>>,
    /// Both sides have roaming on; otherwise roaming datagrams are dropped, not kept.
    pub(super) roaming: bool,
    pub(super) intercept: bool,
    pub(super) held_disconnect: Option<(SocketAddr, Vec<u8>)>,
    pub(super) held_unsequenced: bool,
    pub(super) reinject: Option<(SocketAddr, Vec<u8>)>,
    pub(super) last_receive: Option<Instant>,
    /// When the host was heard again after a silence of [`super::LOST_AFTER_SILENCE`].
    pub(super) back_from_silence: Option<Instant>,
    /// When a host disconnect last went to ENet: the [`rusty_enet::Event::Disconnect`] that
    /// follows within [`super::DISCONNECT_PROCESS_WAIT`] is the host's goodbye
    /// ([`super::is_goodbye`]).
    pub(super) disconnect_handed: Option<Instant>,
    /// Set while the connect is in flight and the socket is still marked.
    pub(super) marking: Option<Marking>,
    /// The QoS marking is on, for a socket the control thread moves to.
    pub(super) marked: bool,
    pub(super) send_failures: SendFailures,
    pub(super) warn: Warn,
}

impl Drop for ControlSocket {
    fn drop(&mut self) {
        self.waiter.detach(&self.socket);
        if let Some(flow) = &mut self.flow {
            flow.remove();
        }
    }
}

/// Sends that failed with a code ENet treats as packet loss ([`datagram_lost`]): a streak is
/// reported once, and a connect none of whose datagrams left fails with the last error
/// instead of a timeout.
#[derive(Debug, Default)]
pub(super) struct SendFailures {
    pub(super) consecutive: u32,
    pub(super) any_sent: bool,
    last: Option<io::Error>,
}

impl SendFailures {
    /// Failures in a row before the streak is reported.
    const REPORT_AFTER: u32 = 3;

    /// Counts a failed send to `to`; returns the warning on the streak's third failure.
    pub(super) fn failed(&mut self, to: SocketAddr, error: io::Error) -> Option<String> {
        self.consecutive = self.consecutive.saturating_add(1);
        let warning = (self.consecutive == Self::REPORT_AFTER)
            .then(|| format!("Control datagrams to {to} are failing: {error}"));
        self.last = Some(error);
        warning
    }

    pub(super) fn sent(&mut self) {
        self.consecutive = 0;
        self.any_sent = true;
    }

    /// The last error, if no send has succeeded yet and at least one failed.
    pub(super) fn take_if_none_sent(&mut self) -> Option<io::Error> {
        if self.any_sent {
            None
        } else {
            self.last.take()
        }
    }
}

/// The connect-time watch over the control socket's QoS marking. ENet drops the marking when
/// three connect attempts in a row get no answer (`enet_protocol_send_outgoing_commands`):
/// some networks discard marked packets, so the fourth goes out plain.
pub(super) struct Marking {
    pub(super) ipv6: bool,
    pub(super) unanswered: u32,
}

/// Marks the control socket and starts the watch over the marking. A refused option is
/// reported, but the watch runs regardless: if one of the options took, it still has to come
/// off for a route that drops marked packets.
pub(super) fn mark_for_connect<S: priority::PriorityTarget>(
    socket: &S,
    ipv6: bool,
    warn: &Warn,
) -> Marking {
    if let Err(e) = priority::mark_control_socket(socket, ipv6, true) {
        warn.say(&format!("Could not mark the control socket for QoS: {e}"));
    }
    Marking {
        ipv6,
        unanswered: 0,
    }
}

/// A poll timeout in whole milliseconds, rounded up so a sub-millisecond timer does not spin.
pub(super) fn poll_millis(timeout: Duration) -> i32 {
    i32::try_from(timeout.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX)
}

pub(super) use waiter::ReadinessWaiter;

#[cfg(windows)]
mod waiter {
    use std::ffi::c_void;
    use std::io;
    use std::net::UdpSocket;
    use std::os::windows::io::AsRawSocket;
    use std::ptr::{null, null_mut};
    use std::time::Duration;

    const POLLRDNORM: i16 = 0x0100;
    const FD_READ: i32 = 1 << 0;
    const FD_MAX_EVENTS: usize = 10;
    const SOCKET_ERROR: i32 = -1;
    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_FAILED: u32 = 0xFFFF_FFFF;

    #[repr(C)]
    struct WsaPollFd {
        fd: usize,
        events: i16,
        revents: i16,
    }

    #[repr(C)]
    struct WsaNetworkEvents {
        l_network_events: i32,
        i_error_code: [i32; FD_MAX_EVENTS],
    }

    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAPoll(fds: *mut WsaPollFd, count: u32, timeout: i32) -> i32;
        fn WSACreateEvent() -> *mut c_void;
        fn WSACloseEvent(event: *mut c_void) -> i32;
        fn WSAEventSelect(s: usize, event: *mut c_void, network_events: i32) -> i32;
        fn WSAEnumNetworkEvents(
            s: usize,
            event: *mut c_void,
            network_events: *mut WsaNetworkEvents,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateWaitableTimerExW(
            timer_attributes: *const c_void,
            timer_name: *const u16,
            flags: u32,
            desired_access: u32,
        ) -> *mut c_void;
        fn SetWaitableTimer(
            timer: *mut c_void,
            due_time: *const i64,
            period: i32,
            completion_routine: *const c_void,
            arg: *const c_void,
            resume: i32,
        ) -> i32;
        fn WaitForMultipleObjects(
            count: u32,
            handles: *const *mut c_void,
            wait_all: i32,
            milliseconds: u32,
        ) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    struct WinHandles {
        event: *mut c_void,
        timer: *mut c_void,
    }

    // SAFETY: Winsock event and Win32 waitable timer handles are kernel objects that are safe
    // to move across threads when `ControlClient` moves to its dedicated control thread.
    unsafe impl Send for WinHandles {}

    impl Drop for WinHandles {
        fn drop(&mut self) {
            // SAFETY: both handles are uniquely owned by `WinHandles` and closed once here.
            unsafe {
                CloseHandle(self.timer);
                WSACloseEvent(self.event);
            }
        }
    }

    fn create_handles(socket: &UdpSocket) -> Option<WinHandles> {
        // SAFETY: allocates a manual-reset Winsock event; closed on error or in Drop.
        let event = unsafe { WSACreateEvent() };
        if event.is_null() {
            return None;
        }
        // SAFETY: null attributes/name create an unnamed waitable timer; closed on error or Drop.
        let mut timer = unsafe {
            CreateWaitableTimerExW(
                null(),
                null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        if timer.is_null() {
            // Older Windows 10 builds (< 1803) without high-resolution waitable timers.
            timer = unsafe { CreateWaitableTimerExW(null(), null(), 0, TIMER_ALL_ACCESS) };
        }
        if timer.is_null() {
            // SAFETY: `event` was created above and is not shared.
            unsafe { WSACloseEvent(event) };
            return None;
        }
        // SAFETY: `socket` is open and `event` is valid; binds FD_READ notifications.
        if unsafe { WSAEventSelect(socket.as_raw_socket() as usize, event, FD_READ) }
            == SOCKET_ERROR
        {
            // SAFETY: both handles were created above and are not shared.
            unsafe {
                CloseHandle(timer);
                WSACloseEvent(event);
            }
            return None;
        }
        Some(WinHandles { event, timer })
    }

    fn wsapoll(socket: &UdpSocket, timeout_ms: i32) -> io::Result<i32> {
        let mut fd = WsaPollFd {
            fd: socket.as_raw_socket() as usize,
            events: POLLRDNORM,
            revents: 0,
        };
        // SAFETY: one valid WSAPOLLFD for a socket that outlives the call.
        let ready = unsafe { WSAPoll(&mut fd, 1, timeout_ms) };
        if ready < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ready)
    }

    pub struct ReadinessWaiter {
        inner: Option<WinHandles>,
    }

    impl ReadinessWaiter {
        pub fn new(socket: &UdpSocket) -> Self {
            Self {
                inner: create_handles(socket),
            }
        }

        pub fn rebind(&mut self, old: &UdpSocket, new: &UdpSocket) {
            if let Some(handles) = &self.inner {
                // SAFETY: detaches old socket before associating the new one.
                unsafe {
                    WSAEventSelect(old.as_raw_socket() as usize, null_mut(), 0);
                }
                // SAFETY: `new` is open and `handles.event` is valid.
                if unsafe { WSAEventSelect(new.as_raw_socket() as usize, handles.event, FD_READ) }
                    == SOCKET_ERROR
                {
                    self.inner = None;
                }
            } else {
                self.inner = create_handles(new);
            }
        }

        pub fn detach(&self, socket: &UdpSocket) {
            if self.inner.is_some() {
                // SAFETY: `socket` is still open during ControlSocket::drop.
                unsafe {
                    WSAEventSelect(socket.as_raw_socket() as usize, null_mut(), 0);
                }
            }
        }

        pub fn wait(&self, socket: &UdpSocket, timeout: Duration) -> io::Result<()> {
            if let Some(handles) = &self.inner
                && self.wait_high_res(handles, socket, timeout).is_ok()
            {
                return Ok(());
            }
            wsapoll(socket, super::poll_millis(timeout)).map(|_| ())
        }

        fn wait_high_res(
            &self,
            handles: &WinHandles,
            socket: &UdpSocket,
            timeout: Duration,
        ) -> io::Result<()> {
            let mut events = WsaNetworkEvents {
                l_network_events: 0,
                i_error_code: [0; FD_MAX_EVENTS],
            };
            // Clear any latched FD_READ event before checking current socket readability.
            // SAFETY: `socket` and `handles.event` are live; `events` is valid writable memory.
            if unsafe {
                WSAEnumNetworkEvents(socket.as_raw_socket() as usize, handles.event, &mut events)
            } == SOCKET_ERROR
            {
                return Err(io::Error::last_os_error());
            }
            // Return immediately if a host or waker datagram is already queued in the buffer.
            if wsapoll(socket, 0)? > 0 {
                return Ok(());
            }
            // Relative wait in 100-ns ticks (negative = relative), at least 100 ns.
            let ticks = -(timeout
                .as_nanos()
                .div_ceil(100)
                .max(1)
                .min(i64::MAX as u128) as i64);
            // SAFETY: `handles.timer` is live and `ticks` outlives the call.
            if unsafe { SetWaitableTimer(handles.timer, &ticks, 0, null(), null(), 0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let wait_handles = [handles.event, handles.timer];
            // SAFETY: both handles in `wait_handles` stay live for the duration of the wait.
            let res = unsafe { WaitForMultipleObjects(2, wait_handles.as_ptr(), 0, INFINITE) };
            if res == WAIT_FAILED {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }
}

#[cfg(target_vendor = "apple")]
mod waiter {
    use std::io;
    use std::net::UdpSocket;
    use std::os::unix::io::AsRawFd;
    use std::time::Duration;

    pub struct ReadinessWaiter {
        kq: Option<libc::c_int>,
    }

    fn create_kqueue(socket: &UdpSocket) -> Option<libc::c_int> {
        // SAFETY: `kqueue()` takes no arguments and returns a new fd or -1.
        let kq = unsafe { libc::kqueue() };
        if kq < 0 {
            return None;
        }
        // SAFETY: `kq` is a live fd owned by us; avoid leaking it into child processes.
        let _ = unsafe { libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC) };
        let change = libc::kevent {
            ident: socket.as_raw_fd() as libc::uintptr_t,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD | libc::EV_ENABLE,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: `kq` and `socket` are live; `change` points to one valid `kevent`.
        if unsafe { libc::kevent(kq, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
            // SAFETY: `kq` was created above and is not shared.
            unsafe { libc::close(kq) };
            return None;
        }
        Some(kq)
    }

    impl Drop for ReadinessWaiter {
        fn drop(&mut self) {
            if let Some(kq) = self.kq.take() {
                // SAFETY: `kq` is uniquely owned by `ReadinessWaiter` and closed once here.
                unsafe { libc::close(kq) };
            }
        }
    }

    impl ReadinessWaiter {
        pub fn new(socket: &UdpSocket) -> Self {
            Self {
                kq: create_kqueue(socket),
            }
        }

        pub fn rebind(&mut self, old: &UdpSocket, new: &UdpSocket) {
            if let Some(kq) = self.kq {
                let del = libc::kevent {
                    ident: old.as_raw_fd() as libc::uintptr_t,
                    filter: libc::EVFILT_READ,
                    flags: libc::EV_DELETE,
                    fflags: 0,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                let add = libc::kevent {
                    ident: new.as_raw_fd() as libc::uintptr_t,
                    filter: libc::EVFILT_READ,
                    flags: libc::EV_ADD | libc::EV_ENABLE,
                    fflags: 0,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                // SAFETY: `kq`, `old`, and `new` are live fds.
                unsafe {
                    let _ = libc::kevent(kq, &del, 1, std::ptr::null_mut(), 0, std::ptr::null());
                    if libc::kevent(kq, &add, 1, std::ptr::null_mut(), 0, std::ptr::null()) < 0 {
                        libc::close(kq);
                        self.kq = None;
                    }
                }
            } else {
                self.kq = create_kqueue(new);
            }
        }

        pub fn detach(&self, _socket: &UdpSocket) {}

        pub fn wait(&self, socket: &UdpSocket, timeout: Duration) -> io::Result<()> {
            if let Some(kq) = self.kq {
                let ts = libc::timespec {
                    tv_sec: timeout.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
                    tv_nsec: timeout.subsec_nanos() as libc::c_long,
                };
                // SAFETY: zeroed `libc::kevent` is valid output storage for `kevent`.
                let mut event: libc::kevent = unsafe { std::mem::zeroed() };
                // SAFETY: `kq` is a live kqueue fd; `event` and `ts` outlive the call.
                let ready = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut event, 1, &ts) };
                if ready >= 0 {
                    return Ok(());
                }
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
            super::poll_readable_unix(socket, timeout)
        }
    }
}

#[cfg(not(any(windows, target_vendor = "apple")))]
mod waiter {
    use std::io;
    use std::net::UdpSocket;
    use std::time::Duration;

    pub struct ReadinessWaiter;

    impl ReadinessWaiter {
        pub fn new(_socket: &UdpSocket) -> Self {
            Self
        }

        pub fn rebind(&mut self, _old: &UdpSocket, _new: &UdpSocket) {}

        pub fn detach(&self, _socket: &UdpSocket) {}

        pub fn wait(&self, socket: &UdpSocket, timeout: Duration) -> io::Result<()> {
            // POSIX/Unix (Linux, Android, BSD): ppoll/poll waits for socket readability.
            #[cfg(unix)]
            {
                super::poll_readable_unix(socket, timeout)
            }
            // Non-Unix platforms without an explicit waiter implementation return Unsupported.
            #[cfg(not(unix))]
            {
                let _ = (socket, timeout);
                Err(io::ErrorKind::Unsupported.into())
            }
        }
    }
}

/// Waits until `socket` is readable or `timeout` passes.
// POSIX/Unix (Linux, Android, macOS, iOS): ppoll/poll waits for socket readability.
#[cfg(unix)]
fn poll_readable_unix(socket: &UdpSocket, timeout: Duration) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let mut fd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if !timeout.is_zero() && timeout < Duration::from_millis(1) {
        let ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: timeout.subsec_nanos() as libc::c_long,
        };
        // SAFETY: one valid pollfd and timespec for a socket that outlives the call.
        if unsafe { libc::ppoll(&mut fd, 1, &ts, std::ptr::null()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok(());
    }
    // SAFETY: one valid pollfd for a socket that outlives the call.
    if unsafe { libc::poll(&mut fd, 1, poll_millis(timeout)) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Receives a UDP datagram on Unix, turning kernel-truncated datagrams (`MSG_TRUNC`) into
/// `EMSGSIZE` so [`ControlSocket::receive`] drops oversized packets cleanly like Winsock's
/// `WSAEMSGSIZE` instead of handing truncated payloads to ENet.
// POSIX/Unix (Linux, Android, macOS, iOS): recvmsg exposes MSG_TRUNC for oversized datagrams.
#[cfg(unix)]
fn recv_datagram(
    socket: &UdpSocket,
    buffer: &mut [u8; MTU_MAX],
) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
    use std::net::SocketAddrV6;
    use std::os::unix::io::AsRawFd;

    // SAFETY: zeroed `sockaddr_storage` and `msghdr` are valid before populating the buffer and address slots.
    let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut iov = libc::iovec {
        iov_base: buffer.as_mut_ptr().cast(),
        iov_len: buffer.len(),
    };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_name = (&raw mut storage).cast();
    msg.msg_namelen = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;

    // SAFETY: `socket` is open and `msg` points to valid `storage` and `buffer` for this call.
    let n = unsafe { libc::recvmsg(socket.as_raw_fd(), &raw mut msg, 0) };
    if n < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let length = n as usize;
    if (msg.msg_flags & libc::MSG_TRUNC) != 0 || length > buffer.len() {
        return Err(io::Error::from_raw_os_error(libc::EMSGSIZE));
    }

    let address = match i32::from(storage.ss_family) {
        x if x == libc::AF_INET
            && (msg.msg_namelen as usize) >= std::mem::size_of::<libc::sockaddr_in>() =>
        {
            // SAFETY: `ss_family == AF_INET` and `msg_namelen` covers `sockaddr_in`.
            let addr = unsafe {
                std::ptr::read_unaligned((&raw const storage).cast::<libc::sockaddr_in>())
            };
            SocketAddr::from((
                std::net::Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes()),
                u16::from_be(addr.sin_port),
            ))
        }
        x if x == libc::AF_INET6
            && (msg.msg_namelen as usize) >= std::mem::size_of::<libc::sockaddr_in6>() =>
        {
            // SAFETY: `ss_family == AF_INET6` and `msg_namelen` covers `sockaddr_in6`.
            let addr = unsafe {
                std::ptr::read_unaligned((&raw const storage).cast::<libc::sockaddr_in6>())
            };
            SocketAddr::V6(SocketAddrV6::new(
                std::net::Ipv6Addr::from(addr.sin6_addr.s6_addr),
                u16::from_be(addr.sin6_port),
                addr.sin6_flowinfo,
                addr.sin6_scope_id,
            ))
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected sender address family",
            ));
        }
    };
    Ok(Some((address, PacketReceived::Complete(length))))
}

impl ControlSocket {
    /// Sleeps until a datagram arrives or `timeout` passes. A readiness poll leaves the socket
    /// non-blocking; if the poll fails, a blocking peek waits instead.
    pub(super) fn wait(&self, timeout: Duration) {
        if self.reinject.is_some() || timeout.is_zero() {
            return;
        }
        match self.waiter.wait(&self.socket, timeout) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => self.wait_blocking(timeout),
            _ => {}
        }
    }

    fn wait_blocking(&self, timeout: Duration) {
        let blocking = self.socket.set_nonblocking(false).is_ok();
        if blocking && self.socket.set_read_timeout(Some(timeout)).is_ok() {
            let _ = self.socket.peek_from(&mut [0; 1]);
        }
        let _ = self.socket.set_nonblocking(true);
    }

    pub(super) fn release_disconnect(&mut self) {
        self.intercept = false;
        self.reinject = self.held_disconnect.take();
    }

    /// Moves to `socket` ([`super::ControlHandle::move_to`]), marked as the old one was. Datagrams
    /// still on their way to the old socket are lost, as on a real network change.
    pub(super) fn replace(&mut self, socket: UdpSocket) {
        if let Some(flow) = &mut self.flow {
            flow.remove();
        }
        if self.marked {
            let ipv6 = socket.local_addr().is_ok_and(|a| a.is_ipv6());
            if let Err(e) = priority::mark_control_socket(&socket, ipv6, true) {
                self.warn.say(&format!(
                    "Could not mark the moved control socket for QoS: {e}"
                ));
            }
        }
        set_control_buffers(&socket);
        self.waiter.rebind(&self.socket, &socket);
        self.socket = socket;
    }
}

impl rusty_enet::Socket for ControlSocket {
    type Address = SocketAddr;
    type Error = io::Error;

    fn init(&mut self, options: rusty_enet::SocketOptions) -> io::Result<()> {
        rusty_enet::Socket::init(&mut self.socket, options)?;
        set_control_buffers(&self.socket);
        Ok(())
    }

    fn send(&mut self, address: SocketAddr, buffer: &[u8]) -> io::Result<usize> {
        if let Some(marking) = &mut self.marking {
            if priority::should_drop_control_marking(marking.unanswered) {
                let ipv6 = marking.ipv6;
                self.marking = None;
                self.marked = false;
                self.flow = None;
                self.warn
                    .say("No answer to the first control connects; sending without QoS marking");
                if let Err(e) = priority::mark_control_socket(&self.socket, ipv6, false) {
                    self.warn
                        .say(&format!("Could not unmark the control socket: {e}"));
                }
            } else {
                marking.unanswered += 1;
            }
        }
        if let Some(flow) = &mut self.flow
            && let Err(e) = flow.add(&self.socket, address)
        {
            self.warn
                .say(&format!("Could not mark the control socket for QoS: {e}"));
        }
        let result = rusty_enet::Socket::send(&mut self.socket, address, buffer);
        #[cfg(test)]
        let result = super::tests::send_result().map_or(result, |injected| {
            injected.map_err(io::Error::from_raw_os_error)
        });
        match result {
            Err(error) if datagram_lost(&error) => {
                if let Some(warning) = self.send_failures.failed(address, error) {
                    self.warn.say(&warning);
                }
                Ok(0)
            }
            // Ok(0) is a full send buffer (WouldBlock): nothing left.
            Ok(sent) if sent > 0 => {
                self.send_failures.sent();
                Ok(sent)
            }
            result => result,
        }
    }

    fn receive(
        &mut self,
        buffer: &mut [u8; MTU_MAX],
    ) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
        if let Some((address, datagram)) = self.reinject.take() {
            self.disconnect_handed = Some(Instant::now());
            buffer[..datagram.len()].copy_from_slice(&datagram);
            return Ok(Some((address, PacketReceived::Complete(datagram.len()))));
        }
        let mut skipped = 0usize;
        loop {
            // POSIX/Unix (Linux, Android, macOS, iOS): use recvmsg so MSG_TRUNC maps to EMSGSIZE.
            #[cfg(unix)]
            let received = recv_datagram(&self.socket, buffer);
            // Non-Unix platforms (Windows): Winsock surfaces oversized datagrams via WSAEMSGSIZE directly.
            #[cfg(not(unix))]
            let received = rusty_enet::Socket::receive(&mut self.socket, buffer);
            let (address, length) = match received {
                Ok(Some((address, PacketReceived::Complete(length)))) => (address, length),
                Ok(other) => return Ok(other),
                Err(error) if datagram_lost(&error) => {
                    skipped += 1;
                    if skipped >= MAX_SKIPPED_PER_RECEIVE {
                        return Ok(None);
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            // A wake, or anything else shorter than ENet's 2-byte peer ID: not ENet's (ENet
            // drops it), so it does not count as the host. The waker's source address is
            // the OS's choice, so the length tells a wake apart.
            if length < 2 {
                skipped += 1;
                if skipped >= MAX_SKIPPED_PER_RECEIVE {
                    return Ok(None);
                }
                continue;
            }
            if let Some(expected_ip) = self.host_ip
                && address.ip().to_canonical() != expected_ip.to_canonical()
            {
                skipped += 1;
                if skipped >= MAX_SKIPPED_PER_RECEIVE {
                    return Ok(None);
                }
                continue;
            }
            // Roaming datagrams are not ENet's, and count as the host only once they open.
            if is_roaming(&buffer[..length]) {
                if self.roaming && self.roam_inbox.len() < MAX_ROAM_INBOX {
                    self.roam_inbox.push_back(buffer[..length].to_vec());
                }
                skipped += 1;
                if skipped >= MAX_SKIPPED_PER_RECEIVE {
                    return Ok(None);
                }
                continue;
            }
            // Anything else after connecting belongs to the verified host peer (supporting
            // multi-homed replies learned at handshake while rejecting unrelated senders).
            if self.host_ip.is_some() {
                let now = Instant::now();
                if self
                    .last_receive
                    .is_some_and(|at| now.duration_since(at) >= super::LOST_AFTER_SILENCE)
                {
                    self.back_from_silence = Some(now);
                }
                self.last_receive = Some(now);
            }
            // The host answered: the marking works, so stop watching it.
            self.marking = None;
            let disconnect = enet_disconnect(&buffer[..length]);
            if self.intercept
                && self.held_disconnect.is_none()
                && let Some(unsequenced) = disconnect
            {
                self.held_disconnect = Some((address, buffer[..length].to_vec()));
                self.held_unsequenced = unsequenced;
                continue;
            }
            if disconnect.is_some() {
                self.disconnect_handed = Some(Instant::now());
            }
            return Ok(Some((address, PacketReceived::Complete(length))));
        }
    }
}
