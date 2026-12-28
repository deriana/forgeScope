//! Reads the tables of sockets that Windows keeps for the whole computer.
//!
//! This needs no access to the processes that own them.

use std::ffi::c_void;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN,
    MIB_TCP_STATE_SYN_RCVD, MIB_TCP_STATE_SYN_SENT, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
    MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{ADDRESS_FAMILY, AF_INET, AF_INET6};

use crate::{Error, Result, Socket, SocketKind};

/// Lists the TCP and UDP sockets of all processes.
pub fn sockets() -> Result<Vec<Socket>> {
    let mut sockets = Vec::new();
    // SAFETY: each type is the row of the table that is asked for.
    unsafe {
        for row in tcp::<MIB_TCPROW_OWNER_PID>(AF_INET)? {
            sockets.push(Socket {
                pid: row.dwOwningPid,
                kind: tcp_kind(row.dwState, v4(row.dwRemoteAddr, row.dwRemotePort)),
                local: v4(row.dwLocalAddr, row.dwLocalPort),
            });
        }
        for row in tcp::<MIB_TCP6ROW_OWNER_PID>(AF_INET6)? {
            let remote = v6(row.ucRemoteAddr, row.dwRemotePort, row.dwRemoteScopeId);
            sockets.push(Socket {
                pid: row.dwOwningPid,
                kind: tcp_kind(row.dwState, remote),
                local: v6(row.ucLocalAddr, row.dwLocalPort, row.dwLocalScopeId),
            });
        }
        for row in udp::<MIB_UDPROW_OWNER_PID>(AF_INET)? {
            sockets.push(Socket {
                pid: row.dwOwningPid,
                kind: SocketKind::Udp,
                local: v4(row.dwLocalAddr, row.dwLocalPort),
            });
        }
        for row in udp::<MIB_UDP6ROW_OWNER_PID>(AF_INET6)? {
            sockets.push(Socket {
                pid: row.dwOwningPid,
                kind: SocketKind::Udp,
                local: v6(row.ucLocalAddr, row.dwLocalPort, row.dwLocalScopeId),
            });
        }
    }
    Ok(sockets)
}

/// # Safety
///
/// `T` has to be the row of the TCP table with owners for this `family`.
unsafe fn tcp<T>(family: ADDRESS_FAMILY) -> Result<Vec<T>> {
    let class = TCP_TABLE_OWNER_PID_ALL;
    // SAFETY: `rows` passes a buffer that is writable for the given size, and
    // the caller vouches for the type.
    unsafe { rows(|table, size| GetExtendedTcpTable(table, size, 0, u32::from(family), class, 0)) }
}

/// # Safety
///
/// `T` has to be the row of the UDP table with owners for this `family`.
unsafe fn udp<T>(family: ADDRESS_FAMILY) -> Result<Vec<T>> {
    let class = UDP_TABLE_OWNER_PID;
    // SAFETY: as for TCP.
    unsafe { rows(|table, size| GetExtendedUdpTable(table, size, 0, u32::from(family), class, 0)) }
}

/// Reads a table, which is the number of rows followed by the rows.
///
/// # Safety
///
/// `fill` has to write a table with rows of type `T`, which consist of
/// integers only, and not more bytes than the size that it gets.
unsafe fn rows<T>(fill: impl Fn(*mut c_void, *mut u32) -> u32) -> Result<Vec<T>> {
    let mut table = vec![0u32; 4096];
    loop {
        let mut size = size_of_val(&table[..]) as u32;
        match fill(table.as_mut_ptr().cast(), &mut size) {
            NO_ERROR => break,
            // It can grow again before the next try.
            ERROR_INSUFFICIENT_BUFFER => table.resize(size as usize / 4 + 1024, 0),
            code => {
                let error = io::Error::from_raw_os_error(code as i32);
                return Err(Error::os("list network connections", error));
            }
        }
    }
    let (count, rows) = (table[0] as usize, &table[1..]);
    let count = count.min(size_of_val(rows) / size_of::<T>());
    let first: *const T = rows.as_ptr().cast();
    // SAFETY: `count` rows fit into the buffer, and any bytes are valid
    // integers.
    Ok((0..count)
        .map(|index| unsafe { first.add(index).read_unaligned() })
        .collect())
}

fn tcp_kind(state: u32, remote: SocketAddr) -> SocketKind {
    match state as i32 {
        MIB_TCP_STATE_LISTEN => SocketKind::Listening,
        MIB_TCP_STATE_SYN_SENT | MIB_TCP_STATE_SYN_RCVD => SocketKind::Connecting(remote),
        MIB_TCP_STATE_ESTAB => SocketKind::Connected(remote),
        _ => SocketKind::Closing(remote),
    }
}

/// Address and port are in network byte order.
fn v4(address: u32, port: u32) -> SocketAddr {
    (Ipv4Addr::from(address.to_ne_bytes()), to_port(port)).into()
}

fn v6(address: [u8; 16], port: u32, scope: u32) -> SocketAddr {
    SocketAddrV6::new(Ipv6Addr::from(address), to_port(port), 0, scope).into()
}

/// Only the lower half of the field means something.
fn to_port(port: u32) -> u16 {
    u16::from_be(port as u16)
}
