use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::Arc,
    time::Duration,
};

use crate::network::addrman::{Record, Table};
use bitcoin::{
    block::Header,
    consensus::Decodable,
    hashes::Hash,
    io::Read,
    key::rand,
    p2p::{
        address::{AddrV2, AddrV2Message},
        message::CommandString,
        message_blockdata::GetHeadersMessage,
        message_filter::{CFHeaders, CFilter, GetCFHeaders, GetCFilters},
        message_network::VersionMessage,
        Magic,
    },
    Block, BlockHash, FeeRate, Transaction, Txid, Wtxid,
};
use socks::{create_socks5, SocksConnection};
use tokio::{net::TcpStream, sync::Mutex, time::Instant};

use error::PeerError;

use crate::{broadcaster::TxIdentifier, network::gossip::GossipMonitor, BlockType, Socks5Proxy};

pub(crate) mod addrman;
pub(crate) mod dns;
pub(crate) mod error;
pub(crate) mod gossip;
pub(crate) mod inbound;
pub(crate) mod outbound;
pub(crate) mod peer;
pub(crate) mod peer_map;
pub(crate) mod reader;
pub(crate) mod socks;

pub const PROTOCOL_VERSION: u32 = 70016;
pub const KYOTO_VERSION: &str = "0.10.0";
pub const RUST_BITCOIN_VERSION: &str = "0.32.102";

const THIRTY_MINS: Duration = Duration::from_secs(60 * 30);
const MESSAGE_TIMEOUT_SECS: Duration = Duration::from_secs(5);
//                                            sec  min  hour
const TWO_HOUR: Duration = Duration::from_secs(60 * 60 * 2);
const TCP_CONNECTION_TIMEOUT: Duration = Duration::from_secs(2);
// Ping the peer if we have not exchanged messages for two minutes
const SEND_PING: Duration = Duration::from_secs(60 * 2);
// An absolute maximum timeout to respond to a batch filter request
const MAX_FILTER_RESPONSE_TIME_SEC: Duration = Duration::from_secs(20);

// These are the parameters of the "tried" and "new" tables
const B_TRIED: usize = 4;
const S_TRIED: usize = 16;
const W_TRIED: usize = 2;

const B_NEW: usize = 16;
const S_NEW: usize = 16;
const W_NEW: usize = 8;

const MAX_TRIED_FAILURES: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PeerId(pub(crate) u32);

impl PeerId {
    fn increment(&mut self) {
        self.0 = self.0.wrapping_add(1)
    }
}

impl From<u32> for PeerId {
    fn from(value: u32) -> Self {
        PeerId(value)
    }
}

impl std::fmt::Display for PeerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Peer {}", self.0)
    }
}

// Configuration for peer connection timeouts
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub(crate) struct PeerTimeoutConfig {
    // How long to wait for a peer to respond to a request
    pub(crate) response_timeout: Duration,
    // Maximum time to maintain a connection with a peer
    pub(crate) max_connection_time: Duration,
    // How much time does the peer have to make the initial TCP handshake
    pub(crate) handshake_timeout: Duration,
}

impl Default for PeerTimeoutConfig {
    fn default() -> Self {
        Self {
            response_timeout: MESSAGE_TIMEOUT_SECS,
            max_connection_time: TWO_HOUR,
            handshake_timeout: TCP_CONNECTION_TIMEOUT,
        }
    }
}

pub(crate) struct LastBlockMonitor {
    last_block: Option<Instant>,
}

impl LastBlockMonitor {
    pub(crate) fn new() -> Self {
        Self { last_block: None }
    }

    pub(crate) fn reset(&mut self) {
        self.last_block = Some(Instant::now())
    }

    pub(crate) fn stale(&self) -> bool {
        if let Some(time) = self.last_block {
            return time.elapsed() > THIRTY_MINS;
        }
        false
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) enum ConnectionType {
    #[default]
    ClearNet,
    Socks5Proxy(Socks5Proxy),
}

impl ConnectionType {
    pub(crate) fn can_connect(&self, addr: &AddrV2) -> bool {
        match &self {
            Self::ClearNet => matches!(addr, AddrV2::Ipv4(_) | AddrV2::Ipv6(_)),
            Self::Socks5Proxy(_) => {
                matches!(addr, AddrV2::Ipv4(_) | AddrV2::Ipv6(_) | AddrV2::TorV3(_))
            }
        }
    }

    pub(crate) async fn connect(
        &self,
        addr: AddrV2,
        port: u16,
        handshake_timeout: Duration,
    ) -> Result<TcpStream, PeerError> {
        match &self {
            Self::ClearNet => {
                let socket_addr = match addr {
                    AddrV2::Ipv4(ip) => IpAddr::V4(ip),
                    AddrV2::Ipv6(ip) => IpAddr::V6(ip),
                    _ => return Err(PeerError::UnreachableSocketAddr),
                };
                let timeout = tokio::time::timeout(
                    handshake_timeout,
                    TcpStream::connect((socket_addr, port)),
                )
                .await
                .map_err(|_| PeerError::ConnectionFailed)?;
                let tcp_stream = timeout.map_err(|_| PeerError::ConnectionFailed)?;
                Ok(tcp_stream)
            }
            Self::Socks5Proxy(proxy) => {
                let addr = match addr {
                    AddrV2::Ipv4(ipv4) => SocksConnection::ClearNet(IpAddr::V4(ipv4)),
                    AddrV2::Ipv6(ipv6) => SocksConnection::ClearNet(IpAddr::V6(ipv6)),
                    AddrV2::TorV3(onion) => SocksConnection::OnionService(onion),
                    _ => return Err(PeerError::UnreachableSocketAddr),
                };
                let socks5_timeout =
                    tokio::time::timeout(handshake_timeout, create_socks5(proxy.0, addr, port))
                        .await
                        .map_err(|_| PeerError::ConnectionFailed)?;
                let tcp_stream = socks5_timeout.map_err(PeerError::Socks5)?;
                Ok(tcp_stream)
            }
        }
    }

    fn is_proxy(&self) -> bool {
        matches!(self, ConnectionType::Socks5Proxy(_))
    }
}

#[derive(Debug, Clone)]
pub(crate) enum RelayPolicy {
    BlocksOnly,
    Transactions(Arc<Mutex<GossipMonitor>>),
}

#[derive(Debug, Clone)]
struct MessageState {
    general_timeout: Duration,
    version_handshake: VersionHandshakeState,
    verack: VerackState,
    announced_txs: HashSet<Wtxid>,
    announced_input_txs: HashSet<Txid>,
    timed_message_state: HashMap<TimeSensitiveId, Instant>,
    ping_state: PingState,
    filter_rate: FilterRate,
}

impl MessageState {
    fn new(general_timeout: Duration) -> Self {
        Self {
            general_timeout,
            version_handshake: Default::default(),
            verack: Default::default(),
            announced_txs: Default::default(),
            announced_input_txs: Default::default(),
            timed_message_state: Default::default(),
            ping_state: PingState::default(),
            filter_rate: FilterRate::default(),
        }
    }

    fn start_version_handshake(&mut self) {
        self.version_handshake = self.version_handshake.start();
    }

    fn finish_version_handshake(&mut self) {
        self.version_handshake = self.version_handshake.finish();
    }

    fn receive_version(&mut self) -> bool {
        match self.version_handshake.receive_version() {
            Some(state) => {
                self.version_handshake = state;
                true
            }
            None => false,
        }
    }

    fn sent_tx(&mut self, transaction: &Transaction) {
        self.announced_input_txs.extend(
            transaction
                .input
                .iter()
                .map(|input| input.previous_output.txid),
        );
    }

    fn announced_txs(&mut self, wtxids: &[Wtxid]) {
        self.announced_txs.extend(wtxids);
    }

    fn was_announced(&self, id: TxIdentifier) -> bool {
        match id {
            TxIdentifier::Legacy(txid) => self.announced_input_txs.contains(&txid),
            TxIdentifier::Witness(wtxid) => self.announced_txs.contains(&wtxid),
        }
    }

    fn unresponsive(&self) -> bool {
        self.timed_message_state
            .values()
            .any(|time| time.elapsed() > self.general_timeout)
            || self.version_handshake.is_unresponsive(self.general_timeout)
    }
}

#[derive(Debug, Clone, Copy, Default)]
enum VersionHandshakeState {
    #[default]
    NotStarted,
    Started {
        at: tokio::time::Instant,
    },
    VersionReceived {
        at: tokio::time::Instant,
    },
    Completed,
}

impl VersionHandshakeState {
    fn start(self) -> Self {
        Self::Started {
            at: tokio::time::Instant::now(),
        }
    }

    fn receive_version(self) -> Option<Self> {
        match self {
            Self::Started { at } => Some(Self::VersionReceived { at }),
            _ => None,
        }
    }

    fn finish(self) -> Self {
        Self::Completed
    }

    fn is_complete(&self) -> bool {
        matches!(self, Self::Completed)
    }

    fn is_unresponsive(&self, timeout: Duration) -> bool {
        match self {
            Self::Started { at } | Self::VersionReceived { at } => at.elapsed() > timeout,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct VerackState {
    got_ack: bool,
    sent_ack: bool,
}

impl VerackState {
    fn got_ack(&mut self) {
        self.got_ack = true
    }

    fn sent_ack(&mut self) {
        self.sent_ack = true
    }

    fn both_acks(&self) -> bool {
        self.got_ack && self.sent_ack
    }
}

#[derive(Debug, Clone, Copy)]
enum PingState {
    WaitingFor { nonce: u64 },
    LastMessageReceived { then: Instant },
}

impl PingState {
    fn send_ping(&mut self) -> Option<u64> {
        match self {
            Self::WaitingFor { nonce: _ } => None,
            Self::LastMessageReceived { then } => {
                if then.elapsed() > SEND_PING {
                    let nonce = rand::random();
                    *self = Self::WaitingFor { nonce };
                    Some(nonce)
                } else {
                    None
                }
            }
        }
    }

    fn check_pong(&mut self, pong: u64) -> bool {
        match self {
            Self::WaitingFor { nonce } => {
                if pong.eq(&*nonce) {
                    *self = Self::LastMessageReceived {
                        then: Instant::now(),
                    };
                    true
                } else {
                    false
                }
            }
            Self::LastMessageReceived { then: _ } => false,
        }
    }

    fn update_last_message(&mut self) {
        match self {
            Self::WaitingFor { nonce: _ } => (),
            Self::LastMessageReceived { then: _ } => {
                *self = Self::LastMessageReceived {
                    then: Instant::now(),
                }
            }
        }
    }
}

impl Default for PingState {
    fn default() -> Self {
        Self::LastMessageReceived {
            then: Instant::now(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct FilterRate {
    waiting_for: Option<(BlockHash, Instant)>,
}

impl FilterRate {
    fn batch_requested(&mut self, stop_hash: BlockHash) {
        if let Some((hash, _)) = self.waiting_for {
            if hash.eq(&stop_hash) {
                return;
            }
        }
        self.waiting_for = Some((stop_hash, Instant::now()))
    }

    fn filter_received(&mut self, block_hash: BlockHash) {
        if let Some((hash, _)) = self.waiting_for {
            self.waiting_for = if hash.eq(&block_hash) {
                None
            } else {
                Some((hash, Instant::now()))
            };
        }
    }

    fn slow_peer(&self) -> bool {
        if let Some((_, then)) = self.waiting_for {
            let elapsed = then.elapsed();
            if elapsed > MAX_FILTER_RESPONSE_TIME_SEC {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone, Copy, std::hash::Hash, PartialEq, Eq, PartialOrd, Ord)]
enum TimeSensitiveId {
    Headers,
    FilterHeaders([u8; 32]),
    Filters,
    Ping,
    Block([u8; 32]),
}

impl TimeSensitiveId {
    const HEADER_MSG: Self = Self::Headers;

    const C_FILTER_MSG: Self = Self::Filters;

    const PING: Self = Self::Ping;

    fn from_slice(slice: [u8; 32]) -> Self {
        Self::Block(slice)
    }

    fn from_cf_headers_stop_hash(stop_hash: BlockHash) -> Self {
        Self::FilterHeaders(stop_hash.to_byte_array())
    }
}

#[derive(Debug, Clone)]
pub(crate) enum MainThreadMessage {
    GetAddr,
    SendAddrV2,
    WtxidRelay,
    #[allow(unused)]
    SendHeaders,
    GetHeaders(GetHeadersMessage),
    GetFilterHeaders(GetCFHeaders),
    GetFilters(GetCFilters),
    GetBlock(BlockHash, Option<BlockType>),
    Disconnect,
    BroadcastPending,
    Verack,
}

impl MainThreadMessage {
    pub(in crate::network) fn time_sensitive_message_start(
        &self,
    ) -> Option<(TimeSensitiveId, Instant)> {
        match self {
            MainThreadMessage::GetHeaders(_) => Some((TimeSensitiveId::HEADER_MSG, Instant::now())),
            MainThreadMessage::GetFilterHeaders(get_cf_headers) => Some((
                TimeSensitiveId::from_cf_headers_stop_hash(get_cf_headers.stop_hash),
                Instant::now(),
            )),
            MainThreadMessage::GetFilters(_) => {
                Some((TimeSensitiveId::C_FILTER_MSG, Instant::now()))
            }
            MainThreadMessage::GetBlock(hash, _) => {
                let id = hash.to_raw_hash().to_byte_array();
                Some((TimeSensitiveId::from_slice(id), Instant::now()))
            }
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct PeerThreadMessage {
    pub nonce: PeerId,
    pub message: PeerMessage,
}

#[derive(Debug)]
pub(crate) enum PeerMessage {
    Version(VersionMessage),
    Headers(Vec<Header>),
    FilterHeaders(CFHeaders),
    Filter(CFilter),
    Block(Block),
    NewBlocks(Vec<BlockHash>),
    FeeFilter(FeeRate),
}

#[derive(Debug)]
struct V1Header {
    magic: Magic,
    _command: CommandString,
    length: u32,
    _checksum: u32,
}

impl Decodable for V1Header {
    fn consensus_decode<R: Read + ?Sized>(
        reader: &mut R,
    ) -> Result<Self, bitcoin::consensus::encode::Error> {
        let magic = Magic::consensus_decode(reader)?;
        let _command = CommandString::consensus_decode(reader)?;
        let length = u32::consensus_decode(reader)?;
        let _checksum = u32::consensus_decode(reader)?;
        Ok(Self {
            magic,
            _command,
            length,
            _checksum,
        })
    }
}

#[derive(Debug)]
pub(crate) struct AddressBook {
    new: Table<B_NEW, S_NEW, W_NEW>,
    tried: Table<B_TRIED, S_TRIED, W_TRIED>,
}

impl AddressBook {
    fn new() -> Self {
        Self {
            new: Table::new(),
            tried: Table::new(),
        }
    }

    pub(crate) fn add_gossiped(
        &mut self,
        gossip: impl Iterator<Item = AddrV2Message>,
        source: &AddrV2,
    ) {
        for addr in gossip {
            let record =
                Record::new_from_addrv2_source(addr.addr, addr.port, addr.services, source);
            self.new.add(&record);
        }
    }

    pub(crate) fn add_from_dns(&mut self, addrs: impl Iterator<Item = AddrV2>, port: u16) {
        for addr in addrs {
            let record = Record::new_from_dns(addr, port);
            self.new.add(&record);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.new.is_empty() && self.tried.is_empty()
    }

    pub(crate) fn select(&self) -> Option<Record> {
        if self.tried.is_empty() && self.new.is_empty() {
            return None;
        }
        if rand::random() {
            self.tried.select().or_else(|| self.new.select())
        } else {
            self.new.select().or_else(|| self.tried.select())
        }
    }

    pub(crate) fn failed(&mut self, record: &Record) {
        self.new.remove(record);
        if self
            .tried
            .failed_connection(record)
            .is_some_and(|failures| failures >= MAX_TRIED_FAILURES)
        {
            self.tried.remove(record);
        }
    }

    pub(crate) fn tried(&mut self, record: &Record) {
        self.new.remove(record);
        if let Some(conflict) = self.tried.add(record) {
            if conflict.network_addr() != record.network_addr() {
                self.tried.remove(&conflict);
                self.tried.add(record);
                self.new.add(&conflict);
            }
        }
        self.tried.successful_connection(record);
    }

    pub(crate) fn ban(&mut self, record: &Record) {
        self.new.remove(record);
        self.tried.remove(record);
    }
}

#[cfg(test)]
mod tests {
    use std::{net::Ipv4Addr, time::Duration};

    use bitcoin::{
        hashes::Hash,
        p2p::{
            address::{AddrV2, AddrV2Message},
            ServiceFlags,
        },
        BlockHash,
    };

    use crate::network::{LastBlockMonitor, MessageState, PingState};

    use super::{AddressBook, FilterRate, Record, MAX_TRIED_FAILURES};

    fn gossip_from_sources(book: &mut AddressBook, sources: u8) {
        for source in 0..sources {
            let message = AddrV2Message {
                time: 0,
                services: ServiceFlags::NONE,
                addr: AddrV2::Ipv4(Ipv4Addr::new(9, 9, 9, 9)),
                port: 8333,
            };
            let source = AddrV2::Ipv4(Ipv4Addr::new(10 + source, 0, 0, 1));
            book.add_gossiped(std::iter::once(message), &source);
        }
    }

    #[test]
    fn test_ban_removes_every_copy() {
        let mut book = AddressBook::new();
        gossip_from_sources(&mut book, 8);
        let record = book.select().unwrap();
        book.ban(&record);
        assert!(book.is_empty());
    }

    #[test]
    fn test_failed_removes_new_peer() {
        let mut book = AddressBook::new();
        gossip_from_sources(&mut book, 8);
        let record = book.select().unwrap();
        book.failed(&record);
        assert!(book.is_empty());
    }

    #[test]
    fn test_tried_conflicts_move_to_new() {
        let mut book = AddressBook::new();
        let source = AddrV2::Ipv4(Ipv4Addr::new(10, 0, 0, 1));
        for host in 0..=255 {
            let addr = AddrV2::Ipv4(Ipv4Addr::new(9, 9, 9, host));
            let record = Record::new_from_addrv2_source(addr, 8333, ServiceFlags::NONE, &source);
            book.tried(&record);
        }
        assert!(!book.new.is_empty());
    }

    #[test]
    fn test_tried_peer_survives_failure_burst() {
        let mut book = AddressBook::new();
        gossip_from_sources(&mut book, 1);
        let record = book.select().unwrap();
        book.tried(&record);
        for _ in 0..MAX_TRIED_FAILURES * 2 {
            book.failed(&record);
        }
        assert!(!book.tried.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn test_tried_peer_evicted_after_spaced_failures() {
        let mut book = AddressBook::new();
        gossip_from_sources(&mut book, 1);
        let record = book.select().unwrap();
        book.tried(&record);
        for _ in 1..MAX_TRIED_FAILURES {
            tokio::time::advance(Duration::from_secs(120)).await;
            book.failed(&record);
        }
        assert!(!book.tried.is_empty());
        tokio::time::advance(Duration::from_secs(120)).await;
        book.failed(&record);
        assert!(book.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn test_version_message_state() {
        let timeout = Duration::from_secs(1);
        let mut message_state = MessageState::new(timeout);
        assert!(!message_state.unresponsive());
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!message_state.unresponsive());
        message_state.start_version_handshake();
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(message_state.unresponsive());
        let mut message_state = MessageState::new(timeout);
        message_state.start_version_handshake();
        message_state.finish_version_handshake();
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!message_state.unresponsive());
        assert!(message_state.version_handshake.is_complete());
    }

    #[test]
    fn test_verack_state() {
        let timeout = Duration::from_secs(1);
        let mut message_state = MessageState::new(timeout);
        message_state.version_handshake.start();
        message_state.verack.got_ack();
        assert!(!message_state.verack.both_acks());
        message_state.verack.sent_ack();
        assert!(message_state.verack.both_acks());
    }

    #[tokio::test(start_paused = true)]
    async fn test_ping_state() {
        // Detect we need a ping
        let mut ping_state = PingState::default();
        assert!(ping_state.send_ping().is_none());
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(ping_state.send_ping().is_none());
        tokio::time::sleep(Duration::from_secs(70)).await;
        assert!(ping_state.send_ping().is_some());
        // Do not spam
        assert!(ping_state.send_ping().is_none());
        // We match pings and update the state correctly
        let mut ping_state = PingState::default();
        tokio::time::sleep(Duration::from_secs(60 * 3)).await;
        let ping = ping_state.send_ping().unwrap();
        tokio::time::sleep(Duration::from_secs(60 * 3)).await;
        assert!(ping_state.check_pong(ping));
        assert!(!ping_state.check_pong(ping));
        assert!(ping_state.send_ping().is_none());
        tokio::time::sleep(Duration::from_secs(60 * 3)).await;
        assert!(ping_state.send_ping().is_some());
        // Receiving a message without a `Pong` does not update the state
        let mut ping_state = PingState::default();
        tokio::time::sleep(Duration::from_secs(60 * 3)).await;
        let ping = ping_state.send_ping().unwrap();
        ping_state.update_last_message();
        assert!(ping_state.check_pong(ping));
        // Time updates properly
        let mut ping_state = PingState::default();
        assert!(ping_state.send_ping().is_none());
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(ping_state.send_ping().is_none());
        ping_state.update_last_message();
        tokio::time::sleep(Duration::from_secs(70)).await;
        assert!(ping_state.send_ping().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn test_block_detected_stale() {
        let mut last_block = LastBlockMonitor::new();
        tokio::time::sleep(Duration::from_secs(60 * 40)).await;
        // No blocks received yet.
        assert!(!last_block.stale());
        last_block.reset();
        tokio::time::sleep(Duration::from_secs(60 * 20)).await;
        // Has not been thirty minutes
        assert!(!last_block.stale());
        // Should get a block by now
        tokio::time::sleep(Duration::from_secs(60 * 20)).await;
        assert!(last_block.stale());
        last_block.reset();
        assert!(!last_block.stale());
    }

    #[tokio::test(start_paused = true)]
    async fn test_filter_rate_stale() {
        let mut filter_rate = FilterRate::default();
        let block_hash_bytes = [1; 32];
        let block_hash = BlockHash::from_byte_array(block_hash_bytes);
        filter_rate.batch_requested(block_hash);
        assert!(!filter_rate.slow_peer());
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert!(!filter_rate.slow_peer());
        tokio::time::sleep(Duration::from_secs(21)).await;
        assert!(filter_rate.slow_peer());
    }

    #[tokio::test(start_paused = true)]
    async fn test_filter_rate_resets_on_progress() {
        let mut filter_rate = FilterRate::default();
        let stop_hash = BlockHash::from_byte_array([1; 32]);
        let intermediate = BlockHash::from_byte_array([2; 32]);
        filter_rate.batch_requested(stop_hash);
        tokio::time::sleep(Duration::from_secs(15)).await;
        filter_rate.filter_received(intermediate);
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert!(!filter_rate.slow_peer());
        tokio::time::sleep(Duration::from_secs(6)).await;
        assert!(filter_rate.slow_peer());
        filter_rate.filter_received(stop_hash);
        assert!(!filter_rate.slow_peer());
    }
}
