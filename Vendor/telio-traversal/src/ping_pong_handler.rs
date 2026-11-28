use crate::endpoint_providers::Error;
use rand::rngs::StdRng;
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use telio_crypto::{
    PublicKey, SecretKey,
    encryption::{decrypt_request, decrypt_response, encrypt_request, encrypt_response},
};
use telio_model::features::EndpointProvider;
use telio_proto::{
    CodecError, PacketRelayed, PacketTypeRelayed, PingerMsg, Session, Timestamp, WGPort,
};
use telio_task::io::chan;
use telio_utils::{telio_log_debug, telio_log_warn};
use tokio::{net::UdpSocket, sync::Mutex};

use crate::endpoint_providers::PongEvent;

/// Attempts before a socket that keeps refusing a datagram is reported as `WouldBlock`.
const SEND_ATTEMPTS: usize = 4;

/// Sends one datagram once the socket can take it.
///
/// `attempt` makes a single nonblocking send. Any transport scope check belongs in
/// that same synchronous call, so authorization and the send stay linearized; an
/// outer `Err` (the scope's refusal) is returned at once and never retried. Only the
/// wait for socket readiness is awaited here. Without it, a nonblocking send on a
/// socket the runtime has not yet observed as writable fails with `WouldBlock`
/// although the kernel would accept the datagram, and the probe or reply is lost.
pub(crate) async fn send_when_writable<D>(
    socket: &UdpSocket,
    mut attempt: impl FnMut() -> Result<std::io::Result<usize>, D>,
) -> Result<std::io::Result<usize>, D> {
    for _ in 0..SEND_ATTEMPTS {
        if let Err(error) = socket.writable().await {
            return Ok(Err(error));
        }
        match attempt() {
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
            outcome => return outcome,
        }
    }
    Ok(Err(std::io::ErrorKind::WouldBlock.into()))
}

/// PingPongHandler will send and receive encrypted Pinger and Ponger messages.
///
/// When Pinger is received it will be validated against configured set of allowed
/// keys. When Ponger message is received it will validate against the set of live
/// sessions.
pub struct PingPongHandler {
    scope: northstar_transport::ScopeReader,
    sent: std::sync::Mutex<
        HashMap<
            (PublicKey, SocketAddr, Session, Timestamp),
            (std::time::Instant, Option<northstar_transport::ScopeStamp>),
        >,
    >,
    secret_key: SecretKey,
    known_keys: HashSet<PublicKey>,
    known_sessions: HashMap<Session, PublicKey>,
    rng: Mutex<StdRng>,
}

impl PingPongHandler {
    /// Create new instance with our secret key to be used during encryption.
    pub fn new(secret_key: SecretKey) -> Self {
        Self::new_scoped(secret_key, northstar_transport::ScopeReader::vpn())
    }
    pub fn new_scoped(secret_key: SecretKey, scope: northstar_transport::ScopeReader) -> Self {
        Self {
            scope,
            sent: Default::default(),
            secret_key,
            known_keys: Default::default(),
            known_sessions: Default::default(),
            rng: Mutex::new(rand::make_rng()),
        }
    }

    pub fn transport_scope(&self) -> northstar_transport::ScopeReader {
        self.scope.clone()
    }

    /// Configure list of allowed sessions together with maching public keys of peer.
    pub fn configure(&mut self, known_sessions: HashMap<Session, PublicKey>) {
        self.known_keys = known_sessions.values().copied().collect();
        self.known_sessions = known_sessions;
    }

    /// Send a encrypted Pinger message via `udp_socket` to `addr`.
    pub async fn send_ping(
        &mut self,
        addr: SocketAddr,
        wg_port: WGPort,
        udp_socket: &UdpSocket,
        session_id: Session,
        public_key: &PublicKey,
    ) -> Result<(), Error> {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;

        telio_log_debug!("Sending ping to {:?}", addr);
        let ping = PingerMsg::ping(wg_port, session_id, ts);
        let mut rng = self.rng.lock().await;

        let encrypt_transform = |b: &[u8]| {
            encrypt_request(b, &mut *rng, &self.secret_key, public_key)
                .map_err(|e| CodecError::EncryptionFailed(e.to_string()))
        };

        let buf = ping.encode_and_encrypt(encrypt_transform)?;
        // Read the stamp in the same attempt that sends, after any readiness wait, so
        // the recorded provenance matches the scope state the datagram left under.
        let mut transport_stamp = None;
        send_when_writable(udp_socket, || {
            transport_stamp = self.scope.stamp();
            self.scope.with_ready(
                public_key.0,
                addr,
                northstar_transport::Purpose::Probe,
                || udp_socket.try_send_to(&buf, addr),
            )
        })
        .await
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::WouldBlock))??;
        let now = std::time::Instant::now();
        let mut sent = self.sent.lock().unwrap();
        sent.retain(|_, (t, _)| now.duration_since(*t) < Duration::from_secs(10));
        if sent.len() < 128 {
            sent.insert((*public_key, addr, session_id, ts), (now, transport_stamp));
        }

        Ok(())
    }

    fn consume_verified_witness(
        &self,
        peer: PublicKey,
        addr: SocketAddr,
        session: Session,
        started: Timestamp,
        now: Timestamp,
    ) -> Option<(northstar_transport::ScopeStamp, Duration)> {
        let age = now.checked_sub(started)?;
        if age > 10_000_000 {
            return None;
        }
        let (sent, stamp) = self
            .sent
            .lock()
            .unwrap()
            .remove(&(peer, addr, session, started))?;
        let stamp = stamp?;
        (sent.elapsed() <= Duration::from_secs(10) && Some(stamp) == self.scope.stamp())
            .then_some((stamp, Duration::from_micros(age)))
    }

    /// Handle incomming message of type Pinger or Ponger.
    ///
    /// Other message types are discarded.
    pub async fn handle_rx_packet(
        &self,
        encrypted_buf: &[u8],
        addr: &SocketAddr,
        wg_port: WGPort,
        udp_socket: &UdpSocket,
        pong_publisher: &Option<chan::Tx<PongEvent>>,
        endpoint_provider: EndpointProvider,
    ) -> Result<(), Error> {
        let decrypt_transform = |packet_type, buf: &[u8]| {
            match packet_type {
                PacketTypeRelayed::Pinger => {
                    decrypt_request(buf, &self.secret_key, |k| self.known_keys.contains(k))
                        .map_err(|e| CodecError::DecryptionFailed(e.to_string()))
                        .map(|(buf, pk)| (buf, Some(pk)))
                }
                // keep inner proto encrypted for now, later on we will decrypt it when we will have access to session to public key mapping
                PacketTypeRelayed::Ponger => Ok((buf.to_vec(), None)),
                _ => Err(CodecError::InvalidType),
            }
        };
        match PacketRelayed::decode_and_decrypt(encrypted_buf, decrypt_transform)? {
            (PacketRelayed::Pinger(packet), Some(remote_pk)) => {
                // Respond with pong
                telio_log_debug!(
                    "Received ping from {:?} ({}), responding from {endpoint_provider:?} ({:?})",
                    addr,
                    packet.get_session(),
                    udp_socket.local_addr()
                );
                let pong = packet
                    .pong(wg_port, &addr.ip(), endpoint_provider)
                    .ok_or(Error::FailedToBuildPongPacket)?;
                let mut rng = self.rng.lock().await;
                let encrypt_transform = |b: &[u8]| {
                    encrypt_response(b, &mut *rng, &self.secret_key, &remote_pk)
                        .map_err(|e| CodecError::EncryptionFailed(e.to_string()))
                };
                let buf = pong.encode_and_encrypt(encrypt_transform)?;
                send_when_writable(udp_socket, || {
                    self.scope.with_ready(
                        remote_pk.0,
                        *addr,
                        northstar_transport::Purpose::Probe,
                        || udp_socket.try_send_to(&buf, *addr),
                    )
                })
                .await
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::WouldBlock))??;
            }
            (PacketRelayed::Ponger(packet), _) => {
                if let Some(pong_publisher) = pong_publisher.as_ref() {
                    if let Some(remote_pk) = self.known_sessions.get(&packet.get_session()) {
                        let decrypt_transform = |b: &[u8]| {
                            decrypt_response(b, &self.secret_key, remote_pk)
                                .map_err(|e| CodecError::DecryptionFailed(e.to_string()))
                        };
                        let msg = packet.decrypt(decrypt_transform)?;
                        telio_log_debug!("Received pong from {:?}, notifying", addr);
                        let ts = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_micros() as Timestamp;
                        let Some((transport_stamp, rtt)) = self.consume_verified_witness(
                            *remote_pk,
                            *addr,
                            msg.get_session(),
                            msg.get_start_timestamp(),
                            ts,
                        ) else {
                            return Ok(());
                        };
                        pong_publisher
                            .send(PongEvent {
                                transport_stamp: Some(transport_stamp),
                                addr: *addr,
                                rtt,
                                msg,
                            })
                            .await?;
                    } else {
                        telio_log_warn!(
                            "Received pong for unknown session: {}",
                            packet.get_session()
                        );
                    }
                } else {
                    telio_log_warn!(
                        "Received pong from {:?}, No one subscribed for notifications",
                        addr
                    );
                }
            }
            p => {
                telio_log_warn!("Received unknown packet on local endpoint provider {:?}", p);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
#[path = "ping_pong_handler_tests.rs"]
mod transport_tests;
