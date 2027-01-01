# Changelog

Notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.10.1

## Added

- `GossipMonitorRequest::forward_all` to forward all transactions received by gossip

## Changed

- Minimum clamp for `Builder::maximum_event_queue_size` lowered to 25 MiB, default remains 128 MiB
- Updated the achow101 DNS seed

## Fixed

- Clear pending filter requests on rescan (Loupe report)
- Ignore CF header commitments from transaction relay peers (Loupe report)
- Select address buckets based on netgroup (Loupe report)

## 0.10.0

## Added

- `Snapshot` type, validated to be a non-empty, contiguous run of headers
- `Snapshot::genesis` to start a sync from the genesis block
- `Builder::maximum_event_queue_size` to configure the size of pending events
- `Warning::PeerMisbehaved` with a `Misbehavior` enum
- `Warning::ConnectionFailed` with a `ConnectionFailure` enum
- `TrustedPeer::with_services`
- `From` IPv4 and IPv6 address types for `TrustedPeer`
- `std::error::Error` for `PackageError`
- Derive common traits on public types
- `Security` section in the `README`

## Changed

- `HashCheckpoint` renamed to `Checkpoint`, with fields sealed behind `height` and `block_hash`
- String-based `TryFrom` impls for `Checkpoint` removed
- `Checkpoint::from_genesis` removed in favor of `Snapshot::genesis`
- `ChainState::Snapshot` takes a `Snapshot`
- The default chain state is a genesis `Snapshot`, so a rescan includes the genesis filter
- `Warning::UnexpectedSyncError` and `Warning::UnsolicitedMessage` replaced by `Warning::PeerMisbehaved`
- `Warning::CouldNotConnect`, `Warning::PeerTimedOut` and `Warning::NoCompactFilters` replaced by `Warning::ConnectionFailed`
- `TrustedPeer::new` takes a `u16` port
- `SendError` and `RecvError` variants renamed to `Send` and `Recv` on `ClientError` and `FetchBlockError`
- Error enums are `#[non_exhaustive]`
- `From<SendError<T>>` for `ClientError` removed
- `UnboundedReceiver` re-export removed
- `SyncUpdate` fields are private
- Height-only `Ord` removed from `IndexedFilter` and `IndexedHeader`
- `IndexedFilter::block_filter` renamed to `into_block_filter`
- `IndexedFilter::contains_any` accepts `IntoIterator`
- `GossipMonitorRequestBuilder` methods renamed to `from_expected_outpoints` and `add_output_scripts`
- Maximum pending events depend on the event channel size
- Replaced `bitcoin-address-book` with an internal address manager
- Removed `Work` field from `BlockNode` to reduce memory usage
- Bumped `hashes` to `1.0.0`

## Fixed

- Inform user of reorganized block request
- Stop handling `reject` messages
- Do not ban peers for unconnectable headers during initial sync
- Prevent trusted peers from rotating
- Error on client requests for stale blocks early (Loupe report)
- Reject filters above the current stop height (Loupe report)
- Treat gossip peers as usual in the address table (Loupe report)

## 0.9.0

## Added

- `EventReceiver` now handles emitted events

## Changed

- `UnboundedReceiver` removed from `Client`

## Fixed

- Avoid connecting to the same peer multiple times
- Only refresh timeout for valid responses (Loupe report)
- Only refresh the filter rate for new requests (Loupe report)
- Send block locators from the tip backwards (Loupe report)
- Keep requesting headers after a reorganization (Loupe report)
- Changing CF header range discards stale batch (Loupe report)

## 0.8.1

## Added

- Internal binary search for creating `getcfheaders` and `getcfilters` messages

## 0.8.0

## Added

- Two variants on the `Info` message for CF header and CFilter progress
- CPFP regression test

## Changed

- `Info::Progress` and `Progress` are removed
- `bitcoin::Address` re-export removed
- `Warning` channel is now bounded
- Bumped `addrman` to `0.2.1`
- Switch from `corepc` to `bitcoind = 0.43.1`

## Fixed

- End `Peer` task when the reader exits
- Do not reset the stale block timer on empty headers (Loupe report)
- Cancel readers on connection exit (Loupe report)
- Fix Socks5 domain parsing (Loupe report)
- Only disconnect offending peers when CF headers are malformed (Loupe report)
- Scan every input and output when matching gossiped transactions (Loupe report)
- Only remove header after checking work (Loupe report)
- Theoretic short but high work chains can be reorged to (Loupe report)
- Bound `write_bytes` by an absolute timeout (Loupe report)
- Adjust difficulty based on ancestor hashes (Loupe report)
- Drop peers with a full outbound buffer (Loupe report)
- Out of order filters do not stall node (Loupe report)
- Space block retries based on config (Loupe report)
- Track CFHeaders messages by hash (Loupe report)
- Prevent `getdata` probing (Loupe report)
- Ignore stale filters for recently reorged blocks (Loupe report)
- Always fetch witness block for feerates (Loupe report)
- Check witness commitment when estimating fees (Loupe report)
- Same peer cannot share the same CF headers (Loupe report)
- Reissue same stophash request for incomplete filters
- Reject CFHeaders for the current stop hash with a stale prev header
- Route DNS over Socks5 when proxy is set (Loupe report)

## 0.7.0

## Added

- Experimental transaction gossip observer, to watch for unconfirmed transactions
- "headers only sync" added to the node builder

## Changed

- `data_dir` has been removed. No persistence occurs in the node
- Restrict the test debug output behind an environment variable
- `bip324` dependency updated

## 0.6.3

## Added

- `IndexedFilter` now holds the corresponding block header

## Fixed

- Fixed potential deadlock when info messages cannot be sent

## 0.6.2

## Changed

- Unpin `bitcoin` from `0.32.8`

## 0.6.1

## Fixed

- Block announcements via `inv` trigger a `getheaders` request instead of being ignored
- `HashCheckpoint` default constructors correspond to mainnet

## 0.6.0

## Changed

- `HeaderCheckpoint` renamed to `HashCheckpoint`

## 0.5.0

## Added

- `Socks5Proxy::new`
- `get_header` added to client
- `height_of_hash` added to client
- `whitelist_only` to restrict peer discovery to trusted peers
- `Package` type to broadcast 1P1C and single transaction packages
- `rescan_from` metnod to rescan after a specified height
- `TrustedPeer` can resolve a DNS seed

## Changed

- Redundant `Event::Block` removed
- `broadcast_tx` is now `submit_package`

## Fixed

- New/tried peer fallbacks fixed
- Peers are not banned for late CF header responses
- BIP-130 `sendheaders` are used instead of `inv`

## 0.4.2

## Fixed

- Unchecked division in average fee rate calculation

## 0.4.1

## Added

- Re-add support for fetching witness data with blocks

## 0.4.0

## Added

- Connections to Tor hidden services possible with Tor proxy
- `Socks5Proxy` newtype introduced
- `peer_info` method introduced
- `chain_tip` method introduced
- `FilterType` enum exposed
- `achow` added to Signet DNS seeds

## Changed

- `AllPeers` transaction broadcast removed
- `example` folder renamed to `examples`
- `corepc-node` updated to `0.10.0`

## Fixes

- `MessageGenerator` made infallible
- V1 transport used when using a Tor proxy

## 0.3.4

## Fixes

- Re-add support for 32 bit architectures, commonly old Android devices.

## 0.3.3

## Fixes

- Reduce the stack allocation of the address manager
- Use `BufReader` for `TcpStream`

## 0.3.0

## Changed

- Broadcasting a transaction waits for the transaction to be gossiped
- DNS resolver no longer configurable (determined by OS)
- `Progress` now includes chain height, removes public fields

## Fixes

- Interal DNS implementation removed in favor of `tokio`
- `Builder` derives `Debug`

## 0.2.0

## Added

- `ChainState` may be configured to initialize the `Builder`
- `bitcoin-address-book` `0.1.0` added as a dependency

## Changed

- MSRV changed to `1.84`
- `rusqlite` dependency removed, along with the underlying header and peer stores
- Generics removed from `Node`
- `Header` emitted as `Event` when the block header chain updates
- `Requester` no longer fetches `Header` data
- `NodeError` has a single variant
- `Builder::build` consumes `Self`
- Some `Warning` variants removed

## Fixes

- Internal `Filter` is infallible

## 0.1.0

## Added

- Take the inner `BlockFilter` from `IndexedFilter`
- `Info::BlockReceived` to convey the node is doing work

## Changed

- `Node::run` consumes `self`
- Most checkpoints are removed, less segwit and taproot activations
- `NodeState` is now internal to the library
- `NodeBuilder` is renamed `Builder`
- Scripts are no longer add, only filters are emitted

## Fixes

- Interior mutexes removed
- Remove `ScriptBuf` from internals to avoid filter check race conditions
- Additional mining delay

## 0.14.0

## Changed

- Debug logs are now internally compiled in debug builds only
- "rescan" and "testnet4"

## Fixes

- Remove all unused data and methods on `PeerMap`
- Use static test variables in unit tests

## 0.13.2

## Fixes

- Increase the variety of filters(s) on DNS queries for more reliable results

## 0.13.1

## Added

- Query the average fee rate for a block

## 0.13.0

## Added

- Add `lookup_host` Bitcoin DNS seeder querying function
- Any feature configuration may request a block
- Add test to ensure all relevant blocks are fetched
- Add "BDK Tech Talk" slides
- Add unit test for `LastBlockMonitor` to ensure stale blocks are noticed
- More details in `Contributing` doc
- `check` weekly job to check new nightly lints

## Changed

- Add `NewHeight` and `NewFork` variants to `Info`

## Fixes

- Ignore difficulty adjustment on `Testnet4`
- Add `PingState` to ping peers that may have gone stale

## 0.12.1

## Added

- Add convenience methods to get blockhash and prev blockhash on `IndexedHeader`

## 0.12.0

## Added

- Add an explicit transaction broadcasting test
- Add `bitcoin` example

## Changed

- Added `Info::SuccessfulHandshake` message when versions/veracks are exchanged with a peer
- Update `bitcoin` to `0.32.6`
- Add `test-utils` dependency from `tokio` to simulate passage of time
- `testnet4` uses DNS seeds for peers
- `impl_sourceless_error` is private

## Fixes

- Introduce the `ReaderMessage`
- Show the actual percentage for `Progress`
- Introduce `MessageState` for state management within `Peer`
- Using `MessageState`, gossiped peers are initially added on a separate `tokio::task`
- Introduce `BroadcastQueue` for higher transaction broadcast reliability

## 0.11.0

## Added

- Fetch the `Network` from the node builder
- Configure the initial TCP connection timeout when trying new peers
- Add BDK integration links to the `README`
- Updated resource usage and profiling in `DETAILS.md`

## Changed

- Use `HeightExt` internally for bitcoin related math on `u32`
- `anchor_checkpoint` is renamed to `after_checkpoint`
- Drop the `FilterSyncPolicy` and associated configurations
- Block header implementations now have separate "stage" and "write" steps
- `TxSent` info message is now `TxGossiped`, and is sent after a transaction is requested from the remote node

## Fixes

- Migrate the live sync CI task to a weekly job
- Remove `await` points when syncing `CFHeaders` and `CFilters`
- Fetch the headers required to handle _both_ reorganizations and difficulty adjustments when the node starts
- Drop dynamic dispatch in the `network` in favor of explicit `V1` and `V2` transport

## 0.10.0

## Added

- Template issue for bugs, enhancement requests, releases
- Mainnet, signet, testnet4 checkpoints
- Testnet4 DNS seeds
- Socks5 proxy connections supported
- `justfile` improvements

## Changed

- Removed the crate lockfile
- Removed the `core` module
- Removed the `filter` module
- Renamed `DisconnectedHeader` to `IndexedHeader`
- `database` feature is now `rusqlite`
- Remove `arti` and Tor feature in favor of a Socks5 proxy
- Folder for data storage is now `light_client_data`
- SQL header schema has been changed to store `BLOB` of consensus encoded header bytes
- New log level introduced and `Log` has been renamed to `Info`
- Debug strings sent on a separate channel
- Sending messages to the node is synchronous
- Checking `IndexedFilter` for matches is immutable

## Fixes
- Introduce `BlockTree` to manage chain data
    - Constant time data access when indexed by height or hash
    - Consolidated block headers, filter headers/hashes, filter checks into a single struct
    - Management of candidate forks
    - Constant time fork comparison
- CI refactors and improvements

## 0.9.0

## Added

- Introduce log level and optimize release builds to remove heap allocations for debug messages
- Configure a custom DNS resolver

## Changed

- `Dialog` field renamed to `Debug`
- `dns` feature is removed and DNS is used by default
- Better naming on the fields of `Warning`
- `NodeBuilder` uses declarative naming for methods

## Fixes

- Tor and Signet examples updated
- Adding scripts or peers twice does not overwrite past changes in `NodeBuilder`
- Remove invalid assessment of median time past in fork scenario
- Use the proper `inv` -> `getdata` -> `tx` message exchange to broadcast transactions

## 0.8.0

## Added

- Request the broadcast minimum fee rate from connected peers.

## Changed

- Removed the `StatelessPeerStore`, used primarily for development
- Export the `tokio` crate
- Further split `Log` and `Event` enumerations into `Log`, `Warning`, and `Event`

## Fixes

- Update the port and services when peers are gossiped
- Reset the timer after disconnecting from peers due to a stale block
- Remove case for invalid median time check

## 0.7.0

## Added

- Request a block using the `Client`
- Add `broadcast_random` convenience method on `Client`
- Request a `Range` of block headers from `Client`

## Changed

- Separate logs from events into different event channels
    - The `Log` channel is bounded in size and contains informational, but non-critical information
    - The `Event` channel is unbounded and contains data that must be handled, like `IndexedBlock`
- Switch to `corepc-node` instead of unmaintained `bitcoincore-rpc`
- Load block headers with `RangeBounds`

## Fixes

- Remove unnecessary `unwrap` when managing filter headers
- Clamp connections to a defined range

## v0.6.0

## Added

- Pass `FeeFilter` to client
- Add Signet and Bitcoin checkpoints

## Changed

- Upgrade `bip324` to `0.6.0`
- Switch to `corepc-node` to start `bitcoind` in CI
- Use `into_payload` in `bitcoin 0.32.5`

## Fixes

- Add check to bits before adjustment
- Remove explicit `serde` feature

## v0.5.0

## Added

- Client may fetch a `Header` at a particular height
- Support for Testnet4 with new example

## Changed

- `HeaderStore` has additional `header_at` method
- Removed unused `IndexedTransaction` variant on `NodeMessage`
- New `Progress` variant on `NodeMessage`

## Fixes

- Use inline docs for rustdoc
- Check the `CompactTarget` of the block headers received with far stricter requirements with respect to the difficulty adjustment
- Bump `bip324` to `0.5.0` and `bitcoin` to `0.32.4`

## v0.4.0

## Added

- New `HeaderCheckpoint` constructor from height
- `shutdown`, `add_scripts`, `broadcast_transaction` methods have blocking APIs
- Add a `TrustedPeer` while the node is running
- Add change the peer timeout while the node is running

## Changed

- Use `impl Into` whenever possible on `NodeBuilder` and `Client` APIs
- Remove the misleading `wait_for_broadcast` method on `Client`

## Fixes

- Remove `Option` from `Whitelist` as it is already a `Vec`
- Limit the amount of `ADDR` messages a single peer can send

## v0.3.0

## Added

- Type alias for `Node` in `builder` with default generics

## Changed

- `HeaderStore` and `PeerStore` traits now have an associated error type
- `Node` is now generic over `H: HeaderStore` and `P: PeerStore`
- Move `NodeError` subvariants into `core`

## v0.2.0

## Added

- `just` and `justfile` for local development
- Additional SQL tests with `tempfile`
- Additional context to database read and write errors
- Support for a new silent payments feature-flag:
  - Receive block filters directly
  - Request blocks directly
  - Pause the node state before downloading filters

## Changed

- Disconnect peers if no block is found after 30 minutes
- Find new peers after 3 hour connections
- `Node::run` is an immutable method
- Check block merkle root
- Download blocks in parallel with filters
- Single `ScriptBuf` may be added at a time
- `Client` and `ClientSender` share methods

## Fixes

- Only request headers for `inv` the node does not have
- Max v2 handshake buffer size increased
- Changes to `BlockQueue` to not spam peers with requests
- Internal module renames

## v0.1.0

## Added

- `NodeBuilder` offers configuration options to build a compact block filters `Node` and `Client`
- `Client` is further split into `ClientSender` and `Receiver<NodeMessage>`
- `ClientSender` may: add scripts, broadcast transactions, rescan block filters, stop the node
- `Node` may run and send `NodeMessage`, `Warning` while running
- Connections to peers are encrypted if `ServiceFlags::P2P_V2` is signaled
- Connections are terminated if peers do not respond within a custom `Duration`
- Peers are selected at random with a target preference of 50% new and 50% tried
- Connections are terminated after long duration times to find new reliable peers
- Blocks are considered "stale" if there has not been a new inv message after 30 minutes. Block headers are requested again to ensure no inv were missed.
- Transactions are broadcast according to a configurable policy, either to all connections for higher reliability, or to a random peer for better privacy
- Default implementers of `PeerStore` and `HeaderStore` are `SqlitePeerDb` and `SqliteHeaderDb`
- Nodes will no peers will bootstrap with DNS
- Experimental support for connections routed over Tor
