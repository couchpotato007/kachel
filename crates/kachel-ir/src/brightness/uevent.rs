//! The kernel's uevents (ADR 0114): a netlink socket of `NETLINK_KOBJECT_UEVENT` on the kernel's group 1. Each message is
//! NUL-separated: a header `ACTION@DEVPATH`, then `KEY=VALUE` parts. A backlight message (`SUBSYSTEM=backlight`, with the
//! action add, change or remove) tells that the displays must be read again. `drain` reads what waits on a descriptor,
//! without blocking; the sender check (the kernel is `nl_pid` 0) is made only for a netlink socket.

use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

/// What one drain of a socket found: a backlight message, or messages lost (ENOBUFS, or a message too long for the buffer),
/// which the displays are read again for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Drain {
    pub backlight: bool,
    pub drm: bool,
    pub overflow: bool,
}

/// The `KEY=VALUE` parts of a message, in order. The header and any part without `=` are left out.
pub fn parse(message: &[u8]) -> Vec<(String, String)> {
    message
        .split(|byte| *byte == 0)
        .filter_map(|part| std::str::from_utf8(part).ok())
        .filter_map(|part| part.split_once('='))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// Whether a message is a backlight event: its `SUBSYSTEM` is `backlight` and its `ACTION` is add, change or remove.
pub fn is_backlight(message: &[u8]) -> bool {
    let parts = parse(message);
    let value = |wanted: &str| parts.iter().find(|(key, _)| key == wanted).map(|(_, value)| value.as_str());
    value("SUBSYSTEM") == Some("backlight") && matches!(value("ACTION"), Some("add" | "change" | "remove"))
}

/// Whether a message is a DRM event: its `SUBSYSTEM` is `drm` and its `ACTION` is add, change or remove. A connector that is
/// plugged or unplugged is one of them (the external monitors are read again, ADR 0114 as amended for M17).
pub fn is_drm(message: &[u8]) -> bool {
    let parts = parse(message);
    let value = |wanted: &str| parts.iter().find(|(key, _)| key == wanted).map(|(_, value)| value.as_str());
    value("SUBSYSTEM") == Some("drm") && matches!(value("ACTION"), Some("add" | "change" | "remove"))
}

/// Reads every datagram that waits on `fd`, without blocking, until it is empty. With `from_kernel` a datagram whose
/// sender is not the kernel (a netlink `nl_pid` other than 0) is skipped.
pub fn drain(fd: RawFd, from_kernel: bool) -> Drain {
    let mut drain = Drain::default();
    let mut buf = vec![0u8; 8192];
    loop {
        let mut name: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        let mut iov = libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: buf.len() };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_name = (&mut name as *mut libc::sockaddr_nl).cast();
        msg.msg_namelen = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        let received = unsafe { libc::recvmsg(fd, &mut msg, libc::MSG_DONTWAIT) };
        if received < 0 {
            match io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => continue,
                // Messages were lost: the displays are read again, and the socket is read on.
                Some(libc::ENOBUFS) => {
                    drain.overflow = true;
                    continue;
                }
                _ => break,
            }
        }
        let from_other =
            from_kernel && !(msg.msg_namelen as usize >= std::mem::size_of::<libc::sockaddr_nl>() && name.nl_pid == 0);
        if from_other {
            continue;
        }
        if msg.msg_flags & libc::MSG_TRUNC != 0 {
            drain.overflow = true;
            continue;
        }
        if is_backlight(&buf[..received as usize]) {
            drain.backlight = true;
        }
        if is_drm(&buf[..received as usize]) {
            drain.drm = true;
        }
    }
    drain
}

/// Opens the netlink socket of the kernel's uevents (group 1), non-blocking and close-on-exec.
pub fn open_netlink() -> io::Result<OwnedFd> {
    use std::os::fd::FromRawFd;
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            libc::NETLINK_KOBJECT_UEVENT,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a new descriptor that nothing else owns.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_groups = 1;
    let bound = unsafe {
        libc::bind(
            owned.as_raw_fd(),
            (&addr as *const libc::sockaddr_nl).cast(),
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    };
    if bound < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixDatagram;

    const CHANGE: &[u8] = b"change@/devices/pci0000:00/backlight/intel_backlight\0ACTION=change\0DEVPATH=/devices/pci0000:00/backlight/intel_backlight\0SUBSYSTEM=backlight\0DEVNAME=\0SEQNUM=42\0";
    const POWER: &[u8] = b"change@/devices/power_supply/BAT0\0ACTION=change\0SUBSYSTEM=power_supply\0";

    #[test]
    fn the_parts_are_key_and_value_after_the_header() {
        let parts = parse(CHANGE);
        assert_eq!(parts[0], ("ACTION".to_string(), "change".to_string()));
        assert!(parts.contains(&("SUBSYSTEM".to_string(), "backlight".to_string())));
        assert!(parts.contains(&("SEQNUM".to_string(), "42".to_string())));
        assert_eq!(parts.len(), 5, "the header and the empty DEVNAME are not in it: {parts:?}");
    }

    #[test]
    fn a_backlight_change_is_a_backlight_message_and_another_subsystem_is_not() {
        assert!(is_backlight(CHANGE));
        assert!(!is_backlight(POWER));
        assert!(is_backlight(b"add@/x\0ACTION=add\0SUBSYSTEM=backlight\0"));
        assert!(is_backlight(b"remove@/x\0ACTION=remove\0SUBSYSTEM=backlight\0"));
        assert!(!is_backlight(b"bind@/x\0ACTION=bind\0SUBSYSTEM=backlight\0"));
        assert!(!is_backlight(b"garbage without any parts"));
    }

    /// One end of a pair of datagram sockets stands for the kernel: the messages that the other end sends arrive on it.
    fn pair() -> (UnixDatagram, UnixDatagram) {
        UnixDatagram::pair().expect("a pair of datagram sockets")
    }

    #[test]
    fn a_drain_reads_what_waits_and_reports_a_backlight_message() {
        let (kernel, us) = pair();
        kernel.send(POWER).expect("sent");
        assert_eq!(
            drain(us.as_raw_fd(), false),
            Drain { backlight: false, drm: false, overflow: false },
            "another subsystem reads nothing"
        );
        kernel.send(POWER).expect("sent");
        kernel.send(CHANGE).expect("sent");
        assert_eq!(drain(us.as_raw_fd(), false), Drain { backlight: true, drm: false, overflow: false });
        assert_eq!(drain(us.as_raw_fd(), false), Drain::default(), "the socket is empty after one drain");
    }

    #[test]
    fn a_drm_connector_message_is_a_drm_message() {
        assert!(is_drm(b"change@/devices/pci/drm/card1\0ACTION=change\0SUBSYSTEM=drm\0"));
        assert!(!is_drm(CHANGE), "a backlight message is not a drm message");
        assert!(!is_drm(b"bind@/x\0ACTION=bind\0SUBSYSTEM=drm\0"));
    }

    #[test]
    fn a_drain_of_an_empty_socket_returns_at_once() {
        let (_kernel, us) = pair();
        assert_eq!(drain(us.as_raw_fd(), false), Drain::default());
    }

    #[test]
    fn a_netlink_socket_opens_non_blocking_and_closes_on_exec() {
        let fd = open_netlink().expect("the kernel's uevent socket opens");
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
        assert!(flags & libc::O_NONBLOCK != 0, "the socket is non-blocking");
        let fd_flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        assert!(fd_flags & libc::FD_CLOEXEC != 0, "the socket is close-on-exec");
    }
}
