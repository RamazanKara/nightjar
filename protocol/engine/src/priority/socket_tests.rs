//! Socket option readers for priority and GameStream driver tests.
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos"
))]
pub fn read_option<S: std::os::fd::AsRawFd>(socket: &S, level: i32, name: i32) -> i32 {
    let mut value: i32 = -1;
    let mut length = std::mem::size_of::<i32>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            level,
            name,
            (&mut value as *mut i32).cast(),
            &mut length,
        )
    };
    assert_eq!(result, 0);
    value
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn read_priority<S: std::os::fd::AsRawFd>(socket: &S) -> i32 {
    read_option(socket, libc::SOL_SOCKET, libc::SO_PRIORITY)
}
