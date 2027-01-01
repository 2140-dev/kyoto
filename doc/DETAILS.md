# Description

While [Neutrino](https://github.com/lightninglabs/neutrino/blob/master) is the standard SPV for [LND](https://github.com/lightningnetwork/lnd), integrations with existing Rust clients for [LDK](https://github.com/lightningdevkit) and [BDK](https://github.com/bitcoindevkit) haven't come to fruition. The [Nakamoto](https://github.com/cloudhead/nakamoto) project is complete with some very modular, elegant programming, but the lead maintainer has other projects to focus on. [Murmel](https://github.com/rust-bitcoin/murmel) is yet another light client in Rust, but the last commit was 4 years ago at the time of writing. The Rust community of crates has evolved quickly in terms of asynchronous frameworks and runtime executors. Like the [LDK node](https://github.com/lightningdevkit/ldk-node) project, this project leverages the use of `tokio`. By leveraging how futures and executors have developed over the years, the hope is a light client in Rust should be significantly easier to maintain.

This document outlines some miscellaneous information about the project and some recommendations for implementation. The goal for Kyoto is to run on mobile devices with a low-enough memory footprint to allow users to interact with Lightning Network applications as well. To that end, some assumptions and design goals were made to cater to low-resource devices. Neutrino and LND are the current standard of server-style, SPV Lightning Node implementation, so Kyoto is generally compliment and not a substitution.

Some lower-level architecture decisions are documented in a blog series over at [blog.yonson.dev](https://blog.yonson.dev/series/kyoto/).

# Scope

### Functional Goals

- [x] Provide an on-demand interface to download compact block filters and blocks.
- [x] Provide an interface to the P2P network, particularly to allow for new transaction broadcasting. Messages will be encrypted if remote nodes advertise support for BIP-324. Tor routing is supported via `Socks5` proxy.
- [x] Provide basic fee information, including the minimum broadcast fee and average fee-rate of requested blocks.
- [x] Provide a testing ground for experimentation and research into the Bitcoin P2P network. Particularly in tradeoffs between finding reliable peers, trying new peers, and eclipse attacks.
- [x] Provide rudimentary blockchain data, like the height of the chain, the "chainwork", the `CompactTarget` of the last block, etc.

### Out of Scope

- Persistence of block header data has been removed in pervious versions. Including such disk I/O creates development challenges, namely dependency management and scope creep. Disk I/O is left to the underlying wallet developer, so failures may be handled on an application-to-application basis.
- Any wallet functionality beyond indexing chain data. This includes balances, transaction construction, etc. Bitcoin wallets are complex for a number of reasons, and additional functionality within this scope would detract from other improvements.

# Recommendations

While Kyoto is configurable, there are tradeoffs to each configuration, and some may be better than others. The main advantage to using a light client is increased privacy, but the hope is Kyoto may even lead to a better user experience than standard server-client setups. If you are not familiar with how the compact block filter protocol works, try reading [this blog](https://bookofbdk.com/design/cbf/) for more context.

### Usage patterns

_My users are concerned about privacy_: Syncing with peers over the Tor is available via Socks5 proxy. The usual Tor daemon exposes a Socks5 proxy, typically at port 9050. DNS over Socks5 is also available. Maximum privacy will typically increase sync times substainially. As much as possible, this tradeoff should be conveyed to users.

_My users want to sync fast_: The typical limitations of the compact block filter protocol are finding good peers and user bandwidth. Running dedicated DNS seeders can help serve reliable peers, and thus lower the sync time for users. By default, Kyoto uses DNS to find peers that are likely online. If users are comfortable with trading off more privacy for faster sync times, you may want to host your own dedicated DNS seeder. The canonical one is [written by sipa](https://github.com/sipa/bitcoin-seeder). [This seeder](https://github.com/rustaceanrob/seeder) serves peers that serve compact block filters quickly and reliably, specific to the region where the seeder is run. For example, if you host your DNS seeder on a VPS in Germany, users in the Netherlands, Austria, Poland, Denmark, etc. will experience faster sync times.

Bandwidth is a harder limitation. Syncing on WiFi is the usual recommendation. Other options, depending on the type of application, are to run Kyoto as a daemon (always on), or to periodically sync on a background process, scheduled with the OS. For example, iOS allows running [tasks in the background](https://developer.apple.com/documentation/backgroundtasks).

_My users have limited storage_: No problem. The node runs are completely stateless. No disk I/O occurs.

_My users are on a desktop_: That's great! The power and CPU usage will be minimal.

_My users are on a mobile phone_:  For usual syncs, the experience should be seemless. For wallet recoveries, the user will likely want to be on WiFi, and potentially connected to a power source. This is only a concern when a user has years of data to catch up on.

_My users have (extrememly) limited memory_: For a full sync from segwit activation, the memory footprint can start to hit 100-200 megabytes. There is active work to bring this down to ~10 megabytes.


### Runtime

Kyoto exposes two components, `node` and `client`, which have different runtime requirements.

1. **`Node`** Requires a tokio runtime since it internally uses the `tokio::task::spawn` hook. So the `node.run()` method must run within a tokio runtime context. The standard multithread runtime is recommended for best performance.

```rust
tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .build()
    .unwrap()
    .block_on(async move {
        node.run().await;
    })
```

2. **`Client`** Provides async functions that must be executed within some async runtime, but it doesn't rely on tokio-specific features like `tokio::task::spawn`. This means the client can be used with any async runtime (tokio, async-std, etc.) or even a minimal future executor.

# Implementation

This section details what behavior to expect when using Kyoto, and why such decisions were made.

### Peer Selection

Kyoto will first connect to all of the configured peers to maintain the connection requirement, and will use peers gleaned from the peer-to-peer gossip thereafter. If no peers are configured when building the node, and no peers are in the database, Kyoto will resort to DNS. When selecting a new peer from the database, a random preference will be selected between a "new" peer and a peer that has been "tried." Rational is derived from [this research](https://www.ethanheilman.com/p/eclipse/index.html). The organization of the "new" and "tried" tables consist of a number of buckets and slots. When hearing about a new potential peer, a bucket and slot is derived deterministically. When there is a conflicting peer that exists in that bucket and slot, evictions are hanlded uniquely in the "new" and "tried" cases. This design is heavily inspired by Bitcoin Core's `AddrMan` class. 

### Block Headers and Storage

The underlying node does not store block headers between syncing sessions. The rationale for this is derived from the fact that a wallet will need to persist some minimal form of block data to make sense of the transactions relevant to the wallet. All that is required to sync is a block hash and associated height. The chain of most work (during that session) will be selected automatically. All block headers and heights are emitted during a sync.

### Filters

Block filters for a full block may be 30-40 kilobytes, and the entire index is roughly 12 gigabytes at the time of writing. As such, the filters are _not_ stored in memory as they are emitted from the node. This reduces the memory footprint greatly, and most wallets will only need to check a filter once.

### Project Structure

As of `v0.10.0`:
```
kyoto
├── doc/                     # Design notes and conference talks
├── examples/
│   ├── bitcoin.rs           # Sync on mainnet
│   └── signet.rs            # Sync on signet
├── src/
│   ├── lib.rs               # Crate root, public re-exports, indexed blocks and filters
│   ├── builder.rs           # `Builder` to configure and construct a `Node` and `Client`
│   ├── node.rs              # `Node` main event loop, driving sync and peer messages
│   ├── client.rs            # `Client`, `Requester` and `EventReceiver` handles
│   ├── messages.rs          # Events, info messages, and client requests
│   ├── broadcaster.rs       # Queue of transactions pending broadcast
│   ├── error.rs             # Public error types
│   ├── chain/
│   │   ├── mod.rs           # Checkpoints, chain state, and header types
│   │   ├── chain.rs         # Header, filter header, and filter sync
│   │   ├── graph.rs         # `BlockTree` of headers, forks, and reorganizations
│   │   ├── block_queue.rs   # Pending block requests and timeouts
│   │   └── error.rs         # Chain sync errors
│   └── network/
│       ├── mod.rs           # Connection types, peer IDs, and timeouts
│       ├── peer_map.rs      # Manages the set of connected peers
│       ├── peer.rs          # Per-peer task handling the connection lifecycle
│       ├── addrman.rs       # Address book with "new" and "tried" tables
│       ├── dns.rs           # DNS seed bootstrapping
│       ├── socks.rs         # Socks5 proxy connections
│       ├── inbound.rs       # Parses messages from V1 and V2 transports
│       ├── outbound.rs      # Serializes messages for V1 and V2 transports
│       ├── reader.rs        # Reads and validates messages from a remote peer
│       ├── gossip.rs        # Forwards gossiped transactions matching watched scripts
│       └── error.rs         # Network errors
└── tests/
    ├── core.rs              # Integration tests against `bitcoind`
    └── data/                # Test vectors for chain and graph scenarios
```
