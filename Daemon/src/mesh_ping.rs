//! ICMP echo through the Meshnet interface only. The socket never blocks.
use anyhow::{Context, Result};
use std::{
    ffi::CString,
    net::Ipv4Addr,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

const ECHO_REQUEST: u8 = 8;
const ECHO_REPLY: u8 = 0;
const HEADER: usize = 8;
const TOKEN: usize = 16;
/// Work per poll is bounded; the rest waits for the next one.
const MAX_REPLIES: usize = 128;

pub struct Pinger {
    socket: OwnedFd,
    /// Unpredictable, so that nobody else can fake an answer.
    token: [u8; TOKEN],
    sequence: u16,
}
impl Pinger {
    pub fn new(interface: &str) -> Result<Self> {
        let error = || std::io::Error::last_os_error();
        let name = CString::new(interface)?;
        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        anyhow::ensure!(index != 0, "Meshnet interface is missing");
        let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, libc::IPPROTO_ICMP) };
        if raw < 0 {
            return Err(error()).context("Cannot open a ping socket");
        }
        let socket = unsafe { OwnedFd::from_raw_fd(raw) };
        let configured = unsafe {
            libc::fcntl(raw, libc::F_SETFL, libc::O_NONBLOCK) == 0
                && libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) == 0
                && libc::setsockopt(
                    raw,
                    libc::IPPROTO_IP,
                    libc::IP_BOUND_IF,
                    (&index as *const libc::c_uint).cast(),
                    std::mem::size_of_val(&index) as libc::socklen_t,
                ) == 0
        };
        if !configured {
            return Err(error()).context("Cannot set up the ping socket");
        }
        Ok(Self { socket, token: *uuid::Uuid::new_v4().as_bytes(), sequence: 0 })
    }
    /// A failure to send counts as an unanswered ping.
    pub fn send(&mut self, address: Ipv4Addr) {
        self.sequence = self.sequence.wrapping_add(1);
        let packet = echo(ECHO_REQUEST, self.sequence, &self.token);
        let target = libc::sockaddr_in {
            sin_len: std::mem::size_of::<libc::sockaddr_in>() as u8,
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: 0,
            sin_addr: libc::in_addr { s_addr: u32::from(address).to_be() },
            sin_zero: [0; 8],
        };
        unsafe {
            libc::sendto(
                self.socket.as_raw_fd(),
                packet.as_ptr().cast(),
                packet.len(),
                0,
                (&target as *const libc::sockaddr_in).cast(),
                std::mem::size_of_val(&target) as libc::socklen_t,
            );
        }
    }
    /// Addresses that answered since the last call.
    pub fn receive(&self) -> Vec<Ipv4Addr> {
        let mut answers = Vec::new();
        let mut buffer = [0u8; 256];
        for _ in 0..MAX_REPLIES {
            let mut source: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            let mut length = std::mem::size_of_val(&source) as libc::socklen_t;
            let size = unsafe {
                libc::recvfrom(
                    self.socket.as_raw_fd(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    0,
                    (&mut source as *mut libc::sockaddr_in).cast(),
                    &mut length,
                )
            };
            if size <= 0 {
                break;
            }
            if is_reply(&buffer[..size as usize], &self.token) {
                answers.push(Ipv4Addr::from(u32::from_be(source.sin_addr.s_addr)));
            }
        }
        answers
    }
}
fn echo(kind: u8, sequence: u16, token: &[u8; TOKEN]) -> [u8; HEADER + TOKEN] {
    let mut packet = [0; HEADER + TOKEN];
    packet[0] = kind;
    packet[4..6].copy_from_slice(&token[..2]);
    packet[6..8].copy_from_slice(&sequence.to_be_bytes());
    packet[HEADER..].copy_from_slice(token);
    let sum: u32 = packet
        .chunks(2)
        .map(|pair| u32::from(u16::from_be_bytes([pair[0], pair[1]])))
        .sum();
    let folded = (sum & 0xffff) + (sum >> 16);
    let checksum = !((folded & 0xffff) + (folded >> 16)) as u16;
    packet[2..4].copy_from_slice(&checksum.to_be_bytes());
    packet
}
/// macOS delivers the IPv4 header in front of the ICMP message.
fn is_reply(packet: &[u8], token: &[u8; TOKEN]) -> bool {
    let message = match packet.first() {
        Some(first) if first >> 4 == 4 => packet.get(usize::from(first & 15) * 4..),
        _ => Some(packet),
    };
    message.is_some_and(|message| {
        message.len() == HEADER + TOKEN
            && message[0] == ECHO_REPLY
            && message[1] == 0
            && message[HEADER..] == token[..]
    })
}

#[cfg(test)]
#[path = "mesh_ping_tests.rs"]
mod tests;
