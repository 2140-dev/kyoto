use std::{
    net::{IpAddr, SocketAddrV4},
    path::PathBuf,
    time::Duration,
};

use bip157::{
    chain::{checkpoints::Checkpoint, BlockHeaderChanges, ChainState},
    client::{Client, EventReceiver},
    node::Node,
    BlockHash, Event, GossipMonitorRequestBuilder, Info, Package, ServiceFlags, Snapshot,
    Transaction, TrustedPeer, Warning,
};
use bitcoin::{
    absolute,
    address::NetworkChecked,
    key::{
        rand::{rngs::StdRng, SeedableRng},
        Keypair, Secp256k1, TapTweak,
    },
    secp256k1::SecretKey,
    sighash::{Prevouts, SighashCache},
    Address, Amount, KnownHrp, OutPoint, ScriptBuf, Sequence, TapSighashType, TxIn, TxOut, Witness,
};
use bitcoind::serde_json;
use bitcoind::{anyhow, exe_path};
use tokio::sync::mpsc::Receiver;

fn setup_debug_output() {
    std::env::set_var("KYOTO_DEBUG_OUTPUT", "1");
}

// Start the bitcoin daemon either through an environment variable or by download
fn start_bitcoind(with_v2_transport: bool) -> anyhow::Result<(bitcoind::BitcoinD, SocketAddrV4)> {
    let path = exe_path()?;
    let mut conf = bitcoind::Conf::default();
    conf.p2p = bitcoind::P2P::Yes;
    conf.args.push("--txindex");
    conf.args.push("--blockfilterindex");
    conf.args.push("--peerblockfilters");
    conf.args.push("--rest=1");
    conf.args.push("--server=1");
    conf.args.push("--listen=1");
    let tempdir = tempfile::TempDir::new()?;
    conf.tmpdir = Some(tempdir.path().to_owned());
    if with_v2_transport {
        conf.args.push("--v2transport=1")
    } else {
        conf.args.push("--v2transport=0");
    }
    let bitcoind = bitcoind::BitcoinD::with_conf(path, &conf)?;
    let socket_addr = bitcoind.params.p2p_socket.unwrap();
    Ok((bitcoind, socket_addr))
}

fn new_node(
    socket_addr: SocketAddrV4,
    _tempdir_path: PathBuf,
    chain_state: ChainState,
) -> (Node, Client) {
    let host = (IpAddr::V4(*socket_addr.ip()), socket_addr.port());
    let mut trusted: TrustedPeer = host.into();
    trusted.set_services(ServiceFlags::P2P_V2);
    let builder = bip157::builder::Builder::new(bitcoin::Network::Regtest);
    let builder = builder.chain_state(chain_state);
    let (node, client) = builder.add_peer(host).build();
    (node, client)
}

fn num_blocks(rpc: &bitcoind::Client) -> i64 {
    rpc.get_blockchain_info().unwrap().blocks
}

fn best_hash(rpc: &bitcoind::Client) -> BlockHash {
    rpc.get_best_block_hash().unwrap().block_hash().unwrap()
}

async fn mine_blocks(
    rpc: &bitcoind::Client,
    miner: &bitcoin::Address<NetworkChecked>,
    num_blocks: usize,
    time: u64,
) {
    rpc.generate_to_address(num_blocks, miner).unwrap();
    tokio::time::sleep(Duration::from_secs(time)).await;
}

async fn invalidate_block(rpc: &bitcoind::Client, hash: &bitcoin::BlockHash) {
    let value = serde_json::to_value(hash).unwrap();
    rpc.call::<()>("invalidateblock", &[value]).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
}

async fn sync_assert(best: &bitcoin::BlockHash, channel: &mut EventReceiver) {
    loop {
        tokio::select! {
            event = channel.recv() => {
                if let Some(Event::FiltersSynced(update)) = event {
                    assert_eq!(update.tip().block_hash(), *best);
                    println!("Correct sync");
                    break;
                };
            }
        }
    }
}

async fn print_logs(mut info_rx: Receiver<Info>, mut warn_rx: Receiver<Warning>) {
    loop {
        tokio::select! {
            log = info_rx.recv() => {
                if let Some(log) = log {
                    println!("{log}")
                }
            }
            warn = warn_rx.recv() => {
                if let Some(warn) = warn {
                    println!("{warn}")
                }
            }
        }
    }
}

#[tokio::test]
async fn live_reorg() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir = tempfile::TempDir::new().unwrap().path().to_owned();
    // Mine some blocks
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    // Reorganize the blocks
    let old_best = best;
    let old_height = num_blocks(rpc);
    invalidate_block(rpc, &best).await;
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    // Make sure the reorg was caught
    while let Some(message) = channel.recv().await {
        match message {
            bip157::messages::Event::ChainUpdate(BlockHeaderChanges::Reorganized {
                accepted: _,
                reorganized: blocks,
            }) => {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks.first().unwrap().header.block_hash(), old_best);
                assert_eq!(old_height as u32, blocks.first().unwrap().height);
            }
            bip157::messages::Event::FiltersSynced(update) => {
                assert_eq!(update.tip().block_hash(), best);
                requester.shutdown().unwrap();
                break;
            }
            _ => {}
        }
    }
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn live_reorg_additional_sync() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir = tempfile::TempDir::new().unwrap().path().to_owned();
    // Mine some blocks
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    // Reorganize the blocks
    let old_best = best;
    let old_height = num_blocks(rpc);
    invalidate_block(rpc, &best).await;
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    // Make sure the reorg was caught
    while let Some(message) = channel.recv().await {
        match message {
            bip157::messages::Event::ChainUpdate(BlockHeaderChanges::Reorganized {
                accepted: _,
                reorganized: blocks,
            }) => {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks.first().unwrap().header.block_hash(), old_best);
                assert_eq!(old_height as u32, blocks.first().unwrap().height);
            }
            bip157::messages::Event::FiltersSynced(update) => {
                assert_eq!(update.tip().block_hash(), best);
                break;
            }
            _ => {}
        }
    }
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    sync_assert(&best, &mut channel).await;
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn various_client_methods() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir = tempfile::TempDir::new().unwrap().path().to_owned();
    // Mine a lot of blocks
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 500, 15).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    let _ = requester.broadcast_min_feerate().await.unwrap();
    let cp = requester.chain_tip().await.unwrap();
    assert_eq!(cp.block_hash(), best);
    let peers = requester.peer_info().await.unwrap();
    assert_eq!(peers.len(), 1);
    assert!(requester.is_running());
    // get_header should return a header within the synced range
    let header_at_1 = requester.get_header(1).await.unwrap();
    assert!(header_at_1.is_some());
    let header_at_1 = header_at_1.unwrap();
    assert_eq!(header_at_1.height, 1);
    // get_header at the tip should match the chain tip hash
    let tip_header = requester.get_header(cp.height()).await.unwrap();
    assert!(tip_header.is_some());
    let tip_header = tip_header.unwrap();
    assert_eq!(tip_header.height, cp.height());
    assert_eq!(tip_header.block_hash(), cp.block_hash());
    // get_header beyond the chain should return None
    let too_high = requester.get_header(cp.height() + 1).await.unwrap();
    assert!(too_high.is_none());
    // height_of_hash for the chain tip should return the tip height
    let tip_height = requester.height_of_hash(cp.block_hash()).await.unwrap();
    assert!(tip_height.is_some());
    assert_eq!(tip_height.unwrap(), cp.height());
    // height_of_hash for an unknown hash should return None
    let fake_hash: BlockHash = bitcoin::hashes::Hash::all_zeros();
    let unknown = requester.height_of_hash(fake_hash).await.unwrap();
    assert!(unknown.is_none());
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn stop_reorg_resync() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir: PathBuf = tempfile::TempDir::new().unwrap().path().to_owned();
    // Mine some blocks.
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    requester.shutdown().unwrap();
    // Reorganize the blocks
    let old_best = best;
    let old_height = num_blocks(rpc);
    invalidate_block(rpc, &best).await;
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    // Spin up the node on a cold start
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    let handle = tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    // Make sure the reorganization is caught after a cold start
    while let Some(message) = channel.recv().await {
        match message {
            bip157::messages::Event::ChainUpdate(BlockHeaderChanges::Reorganized {
                accepted: _,
                reorganized: blocks,
            }) => {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks.first().unwrap().header.block_hash(), old_best);
                assert_eq!(old_height as u32, blocks.first().unwrap().height);
            }
            bip157::messages::Event::FiltersSynced(update) => {
                println!("Done");
                assert_eq!(update.tip().block_hash(), best);
                break;
            }
            _ => {}
        }
    }
    requester.shutdown().unwrap();
    drop(handle);
    // Mine more blocks
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    // Make sure the node does not have any corrupted headers
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    // The node properly syncs after persisting a reorg
    sync_assert(&best, &mut channel).await;
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn stop_reorg_two_resync() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir: PathBuf = tempfile::TempDir::new().unwrap().path().to_owned();
    // Mine some blocks.
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    let handle = tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    requester.shutdown().unwrap();
    // Reorganize the blocks
    let old_height = num_blocks(rpc);
    let old_best = best;
    invalidate_block(rpc, &best).await;
    let best = best_hash(rpc);
    invalidate_block(rpc, &best).await;
    mine_blocks(rpc, &miner, 3, 1).await;
    let best = best_hash(rpc);
    drop(handle);
    // Make sure the reorganization is caught after a cold start
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    let handle = tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    while let Some(message) = channel.recv().await {
        match message {
            bip157::messages::Event::ChainUpdate(BlockHeaderChanges::Reorganized {
                accepted: _,
                reorganized: blocks,
            }) => {
                assert_eq!(blocks.len(), 2);
                assert_eq!(blocks.last().unwrap().header.block_hash(), old_best);
                assert_eq!(old_height as u32, blocks.last().unwrap().height);
            }
            bip157::messages::Event::FiltersSynced(update) => {
                println!("Done");
                assert_eq!(update.tip().block_hash(), best);
                break;
            }
            _ => {}
        }
    }
    drop(handle);
    requester.shutdown().unwrap();
    // Mine more blocks
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    // Make sure the node does not have any corrupted headers
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    // The node properly syncs after persisting a reorg
    sync_assert(&best, &mut channel).await;
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn stop_reorg_start_on_orphan() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir: PathBuf = tempfile::TempDir::new().unwrap().path().to_owned();
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 17, 3).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    let handle = tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    drop(handle);
    requester.shutdown().unwrap();
    // Reorganize the blocks
    let old_best = best;
    let old_height = num_blocks(rpc);
    invalidate_block(rpc, &best).await;
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    // Spin up the node on a cold start with a stale tip
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    let handle = tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    let mut headers = Vec::new();
    // Ensure SQL is able to catch the fork by loading in headers from the database
    while let Some(message) = channel.recv().await {
        match message {
            bip157::messages::Event::ChainUpdate(BlockHeaderChanges::Connected(header)) => {
                headers.push(header);
            }
            bip157::messages::Event::ChainUpdate(BlockHeaderChanges::Reorganized {
                accepted: _,
                reorganized: blocks,
            }) => {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks.first().unwrap().header.block_hash(), old_best);
                assert_eq!(old_height as u32, blocks.first().unwrap().height);
            }
            bip157::messages::Event::FiltersSynced(update) => {
                println!("Done");
                assert_eq!(update.tip().block_hash(), best);
                break;
            }
            _ => {}
        }
    }
    drop(handle);
    requester.shutdown().unwrap();
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Snapshot(Snapshot::new(headers.clone()).unwrap()),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    let handle = tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    // The node properly syncs after persisting a reorg
    sync_assert(&best, &mut channel).await;
    drop(handle);
    requester.shutdown().unwrap();
    mine_blocks(rpc, &miner, 2, 1).await;
    let best = best_hash(rpc);
    // Make sure the node does not have any corrupted headers
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Snapshot(Snapshot::new(headers.clone()).unwrap()),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    // The node properly syncs after persisting a reorg
    sync_assert(&best, &mut channel).await;
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
#[ignore = "local test only due to long runtime"]
async fn reorg_larger_than_header_batch_syncs_to_tip() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir: PathBuf = tempfile::TempDir::new().unwrap().path().to_owned();
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    let handle = tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    let mut headers = Vec::new();
    while let Some(message) = channel.recv().await {
        match message {
            bip157::messages::Event::ChainUpdate(BlockHeaderChanges::Connected(header)) => {
                headers.push(header);
            }
            bip157::messages::Event::FiltersSynced(update) => {
                assert_eq!(update.tip().block_hash(), best);
                break;
            }
            _ => {}
        }
    }
    drop(handle);
    requester.shutdown().unwrap();
    // Replace the stale chain with one that is more than a full `headers` message longer
    let fork_point = headers.iter().find(|header| header.height == 5).unwrap();
    invalidate_block(rpc, &fork_point.header.block_hash()).await;
    for _ in 0..5 {
        mine_blocks(rpc, &miner, 500, 0).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Snapshot(Snapshot::new(headers).unwrap()),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn tx_can_broadcast() {
    setup_debug_output();
    let amount_to_us = Amount::from_sat(100_000);
    let amount_to_op_return = Amount::from_sat(50_000);
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir = tempfile::TempDir::new().unwrap().path().to_owned();
    // Build a random address to send to. The Regtest wallet should not own this
    let mut rng = StdRng::seed_from_u64(10001);
    let secret = SecretKey::new(&mut rng);
    let secp = Secp256k1::new();
    let keypair = Keypair::from_secret_key(&secp, &secret);
    let (internal_key, _) = keypair.x_only_public_key();
    let send_to_this_address = Address::p2tr(&secp, internal_key, None, KnownHrp::Regtest);
    // Mine some blocks and send to this address
    println!("Mining blocks to an internal address...");
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 110, 10).await;
    let tx_info = rpc
        .send_to_address(&send_to_this_address, amount_to_us)
        .unwrap();
    // Find the vout that the address owns
    let txid = tx_info.txid().unwrap();
    println!("Sent to {send_to_this_address}");
    let tx_details = rpc.get_transaction(txid).unwrap().details;
    let (vout, amt) = tx_details
        .iter()
        .find(|detail| detail.address.eq(&send_to_this_address.to_string()))
        .map(|detail| (detail.vout, detail.amount))
        .unwrap();
    println!("{amt} Bitcoin locked at {vout} vout in {txid}");
    // Build a transaction that Regtest does not know about
    let bytes = b"Am I spam?";
    let op_return = ScriptBuf::new_op_return(bytes);
    let txout = TxOut {
        script_pubkey: op_return.clone(),
        value: amount_to_op_return,
    };
    let outpoint = OutPoint { txid, vout };
    let txin = TxIn {
        previous_output: outpoint,
        script_sig: ScriptBuf::default(),
        sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
        witness: Witness::default(),
    };
    let mut unsigned_tx = Transaction {
        version: bitcoin::transaction::Version::TWO,
        lock_time: absolute::LockTime::ZERO,
        input: vec![txin],
        output: vec![txout],
    };
    // Sign the transaction, taken from: https://github.com/rust-bitcoin/rust-bitcoin/blob/master/bitcoin/examples/sign-tx-taproot.rs
    let input_index = 0;
    let sighash_type = TapSighashType::Default;
    let prevout = TxOut {
        script_pubkey: send_to_this_address.script_pubkey(),
        value: Amount::from_btc(amt.abs()).unwrap(),
    };
    let prevouts = vec![prevout];
    let prevouts = Prevouts::All(&prevouts);
    let mut sighasher = SighashCache::new(&mut unsigned_tx);
    let sighash = sighasher
        .taproot_key_spend_signature_hash(input_index, &prevouts, sighash_type)
        .unwrap();
    let tweaked: bitcoin::key::TweakedKeypair = keypair.tap_tweak(&secp, None);
    let msg = bitcoin::secp256k1::Message::from(sighash);
    let signature = secp.sign_schnorr(&msg, &tweaked.to_keypair());
    let signature = bitcoin::taproot::Signature {
        signature,
        sighash_type,
    };
    *sighasher.witness_mut(input_index).unwrap() = Witness::p2tr_key_spend(&signature);
    let tx = sighasher.into_transaction().to_owned();
    println!("Signed transaction");
    // Build a node to broadcast the transaction
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx: _,
        warn_rx: _,
        event_rx: _,
    } = client;
    tokio::time::timeout(Duration::from_secs(60), requester.submit_package(tx))
        .await
        .unwrap()
        .unwrap();
}

fn sign_key_spend(unsigned_tx: Transaction, keypair: &Keypair, prevout: TxOut) -> Transaction {
    let secp = Secp256k1::new();
    let sighash_type = TapSighashType::Default;
    let prevouts = vec![prevout];
    let prevouts = Prevouts::All(&prevouts);
    let mut unsigned_tx = unsigned_tx;
    let mut sighasher = SighashCache::new(&mut unsigned_tx);
    let sighash = sighasher
        .taproot_key_spend_signature_hash(0, &prevouts, sighash_type)
        .unwrap();
    let tweaked: bitcoin::key::TweakedKeypair = keypair.tap_tweak(&secp, None);
    let msg = bitcoin::secp256k1::Message::from(sighash);
    let signature = secp.sign_schnorr(&msg, &tweaked.to_keypair());
    let signature = bitcoin::taproot::Signature {
        signature,
        sighash_type,
    };
    *sighasher.witness_mut(0).unwrap() = Witness::p2tr_key_spend(&signature);
    sighasher.into_transaction().to_owned()
}

#[tokio::test]
async fn one_parent_one_child_can_broadcast() {
    setup_debug_output();
    let amount_to_us = Amount::from_sat(100_000);
    let child_fee = Amount::from_sat(2_000);
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir = tempfile::TempDir::new().unwrap().path().to_owned();
    let mut rng = StdRng::seed_from_u64(10002);
    let secret = SecretKey::new(&mut rng);
    let secp = Secp256k1::new();
    let keypair = Keypair::from_secret_key(&secp, &secret);
    let (internal_key, _) = keypair.x_only_public_key();
    let address = Address::p2tr(&secp, internal_key, None, KnownHrp::Regtest);
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 110, 10).await;
    let funding_txid = rpc
        .send_to_address(&address, amount_to_us)
        .unwrap()
        .txid()
        .unwrap();
    let vout = rpc
        .get_transaction(funding_txid)
        .unwrap()
        .details
        .iter()
        .find(|detail| detail.address.eq(&address.to_string()))
        .map(|detail| detail.vout)
        .unwrap();
    mine_blocks(rpc, &miner, 1, 1).await;
    let utxo = TxOut {
        script_pubkey: address.script_pubkey(),
        value: amount_to_us,
    };
    let unsigned_parent = Transaction {
        version: bitcoin::transaction::Version(3),
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: funding_txid,
                vout,
            },
            script_sig: ScriptBuf::default(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::default(),
        }],
        output: vec![utxo.clone()],
    };
    let parent = sign_key_spend(unsigned_parent, &keypair, utxo.clone());
    let parent_txid = parent.compute_txid();
    let unsigned_child = Transaction {
        version: bitcoin::transaction::Version(3),
        lock_time: absolute::LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint {
                txid: parent_txid,
                vout: 0,
            },
            script_sig: ScriptBuf::default(),
            sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
            witness: Witness::default(),
        }],
        output: vec![TxOut {
            script_pubkey: address.script_pubkey(),
            value: amount_to_us - child_fee,
        }],
    };
    let child = sign_key_spend(unsigned_child, &keypair, utxo);
    let child_txid = child.compute_txid();
    let package = Package::new_one_parent_one_child(parent, child).unwrap();
    let (node, client) = new_node(
        socket_addr,
        tempdir.clone(),
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx: _,
        warn_rx: _,
        event_rx: _,
    } = client;
    tokio::time::timeout(Duration::from_secs(60), requester.submit_package(package))
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while rpc.get_mempool_entry(parent_txid).is_err()
            || rpc.get_mempool_entry(child_txid).is_err()
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn gossip_subscription() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 110, 5).await;

    let host = (IpAddr::V4(*socket_addr.ip()), socket_addr.port());
    let builder = bip157::builder::Builder::new(bitcoin::Network::Regtest)
        .chain_state(ChainState::Checkpoint(Checkpoint::from_genesis(
            bitcoin::Network::Regtest,
        )))
        .add_peer(host)
        .add_peer(host);
    let (node, client) = builder.build();
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });

    let best = best_hash(rpc);
    sync_assert(&best, &mut channel).await;

    let mut rng = StdRng::seed_from_u64(20002);
    let secret = SecretKey::new(&mut rng);
    let secp = Secp256k1::new();
    let keypair = Keypair::from_secret_key(&secp, &secret);
    let (internal_key, _) = keypair.x_only_public_key();
    let watch_address = Address::p2tr(&secp, internal_key, None, KnownHrp::Regtest);
    let scripts = vec![watch_address.script_pubkey()];

    let mut receiver = requester
        .subscribe_to_gossip(
            GossipMonitorRequestBuilder::from_expected_output_scripts(scripts).build(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receiver.max_capacity(), 64);

    tokio::time::sleep(Duration::from_secs(5)).await;

    let repeat = requester
        .subscribe_to_gossip(
            GossipMonitorRequestBuilder::from_expected_output_scripts(Vec::new()).build(),
        )
        .await
        .unwrap();
    assert!(
        repeat.is_none(),
        "subscribing while active should extend in place and return None"
    );

    let sent = rpc
        .send_to_address(&watch_address, Amount::from_sat(50_000))
        .unwrap();
    let expected_txid = sent.txid().unwrap();

    let received = tokio::time::timeout(Duration::from_secs(30), receiver.recv())
        .await
        .expect("timed out waiting for gossip transaction")
        .expect("gossip channel closed unexpectedly");
    assert_eq!(received.compute_txid(), expected_txid);

    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn whitelist_only_sync() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let host = (IpAddr::V4(*socket_addr.ip()), socket_addr.port());
    let builder = bip157::builder::Builder::new(bitcoin::Network::Regtest)
        .chain_state(ChainState::Checkpoint(Checkpoint::from_genesis(
            bitcoin::Network::Regtest,
        )))
        .add_peer(host)
        .whitelist_only();
    let (node, client) = builder.build();
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    let cp = requester.chain_tip().await.unwrap();
    assert_eq!(cp.block_hash(), best);
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
    // No peer available, white list only.
    let builder = bip157::builder::Builder::new(bitcoin::Network::Regtest)
        .chain_state(ChainState::Checkpoint(Checkpoint::from_genesis(
            bitcoin::Network::Regtest,
        )))
        .whitelist_only();
    let (node, _client) = builder.build();
    let result = node.run().await;
    assert!(result.is_err());
    // Peer resolved from hostname.
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let peer = TrustedPeer::from_hostname(socket_addr.ip().to_string(), socket_addr.port());
    let builder = bip157::builder::Builder::new(bitcoin::Network::Regtest)
        .chain_state(ChainState::Checkpoint(Checkpoint::from_genesis(
            bitcoin::Network::Regtest,
        )))
        .add_peer(peer)
        .whitelist_only();
    let (node, client) = builder.build();
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    let cp = requester.chain_tip().await.unwrap();
    assert_eq!(cp.block_hash(), best);
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
async fn headers_only_sync_then_rescan() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let host = (IpAddr::V4(*socket_addr.ip()), socket_addr.port());
    let builder = bip157::builder::Builder::new(bitcoin::Network::Regtest)
        .chain_state(ChainState::Checkpoint(Checkpoint::from_genesis(
            bitcoin::Network::Regtest,
        )))
        .add_peer(host)
        .headers_only_sync();
    let (node, client) = builder.build();
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    let mut filters_before = 0usize;
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match channel.recv().await {
                Some(Event::IndexedFilter(_)) => filters_before += 1,
                Some(Event::FiltersSynced(update)) => {
                    assert_eq!(update.tip().block_hash(), best);
                    break;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("headers-only sync timed out");
    assert_eq!(
        filters_before, 0,
        "no filters should be delivered during headers-only sync"
    );
    // A block mined after the initial catchup should stream a filter, since the flag
    // only skips the initial sync and flips off once the tip is reached.
    mine_blocks(rpc, &miner, 1, 2).await;
    let best = best_hash(rpc);
    let mut new_block_filters = 0usize;
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match channel.recv().await {
                Some(Event::IndexedFilter(_)) => new_block_filters += 1,
                Some(Event::FiltersSynced(update)) => {
                    assert_eq!(update.tip().block_hash(), best);
                    break;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("new-block filter sync timed out");
    assert_eq!(
        new_block_filters, 1,
        "one filter should be delivered for the newly mined block"
    );
    requester.rescan().unwrap();
    let mut filters_after = 0usize;
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match channel.recv().await {
                Some(Event::IndexedFilter(_)) => filters_after += 1,
                Some(Event::FiltersSynced(update)) => {
                    assert_eq!(update.tip().block_hash(), best);
                    break;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("rescan sync timed out");
    assert_eq!(
        filters_after, 11,
        "rescan should deliver filters for the synced chain"
    );
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}

#[tokio::test]
#[ignore = "races bitcoind's block filter index on localhost"]
async fn inv_fallback_after_burst_mine() {
    setup_debug_output();
    let (bitcoind, socket_addr) = start_bitcoind(true).unwrap();
    let rpc = &bitcoind.client;
    let tempdir = tempfile::TempDir::new().unwrap().path().to_owned();
    let miner = rpc.new_address().unwrap();
    mine_blocks(rpc, &miner, 10, 2).await;
    let best = best_hash(rpc);
    let (node, client) = new_node(
        socket_addr,
        tempdir,
        ChainState::Checkpoint(Checkpoint::from_genesis(bitcoin::Network::Regtest)),
    );
    tokio::task::spawn(async move { node.run().await });
    let Client {
        requester,
        info_rx,
        warn_rx,
        event_rx: mut channel,
    } = client;
    tokio::task::spawn(async move { print_logs(info_rx, warn_rx).await });
    sync_assert(&best, &mut channel).await;
    invalidate_block(rpc, &best).await;
    let stale = best_hash(rpc);
    invalidate_block(rpc, &stale).await;
    mine_blocks(rpc, &miner, 9, 1).await;
    let best = best_hash(rpc);
    tokio::time::timeout(Duration::from_secs(120), sync_assert(&best, &mut channel))
        .await
        .expect("node did not learn the new tip after a block burst");
    requester.shutdown().unwrap();
    rpc.stop().unwrap();
}
