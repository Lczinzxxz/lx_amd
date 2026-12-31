//! Stable Winsock 2 import ordinals used by both host implementations.
//! Resolve names through the normal dispatch, including the loopback policy.
pub(crate) fn ordinal_name(ordinal: &str) -> Option<&'static str> {
    Some(match ordinal.parse::<u16>().ok()? {
        1 => "accept",
        2 => "bind",
        3 => "closesocket",
        4 => "connect",
        5 => "getpeername",
        6 => "getsockname",
        7 => "getsockopt",
        9 => "htons",
        10 => "ioctlsocket",
        11 => "inet_addr",
        13 => "listen",
        16 => "recv",
        17 => "recvfrom",
        18 => "select",
        19 => "send",
        20 => "sendto",
        21 => "setsockopt",
        22 => "shutdown",
        23 => "socket",
        52 => "gethostbyname",
        57 => "gethostname",
        111 => "WSAGetLastError",
        112 => "WSASetLastError",
        115 => "WSAStartup",
        116 => "WSACleanup",
        151 => "__WSAFDIsSet",
        _ => return None,
    })
}
