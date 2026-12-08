use std::collections::{BTreeMap, HashMap};

use crate::Checkpoint;
use crate::Snapshot;

use bitcoin::{block::Header, BlockHash, CompactTarget, FilterHash, Network, Work};

use super::{FilterCommitment, HeightExt, IndexedHeader, ZerolikeExt};

type Height = u32;

const LOCATOR_INDEX: &[Height] = &[1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024];

#[derive(Debug, Clone)]
pub(crate) enum AcceptHeaderChanges {
    Accepted {
        connected_at: IndexedHeader,
    },
    Duplicate,
    ExtendedFork {
        connected_at: IndexedHeader,
    },
    Reorganization {
        accepted: Vec<IndexedHeader>,
        disconnected: Vec<IndexedHeader>,
    },
    Rejected(HeaderRejection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderRejection {
    InvalidPow {
        expected: CompactTarget,
        got: CompactTarget,
    },
    UnknownPrevHash(BlockHash),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Tip {
    pub hash: BlockHash,
    pub height: Height,
    pub next_work_required: Option<CompactTarget>,
    pub acc_work: Work,
}

impl Tip {
    pub(crate) fn from_checkpoint(height: Height, hash: BlockHash) -> Self {
        Self {
            hash,
            height,
            next_work_required: None,
            acc_work: Work::zero(),
        }
    }
}

impl From<Checkpoint> for Tip {
    fn from(value: Checkpoint) -> Self {
        Tip::from_checkpoint(value.height(), value.block_hash())
    }
}

impl From<IndexedHeader> for Tip {
    fn from(value: IndexedHeader) -> Self {
        Self {
            hash: value.block_hash(),
            height: value.height,
            next_work_required: Some(value.header.bits),
            acc_work: Work::zero(),
        }
    }
}

#[derive(Debug, Clone, Hash)]
pub(crate) struct BlockNode {
    pub height: Height,
    pub header: Header,
    pub filter_commitment: Option<FilterCommitment>,
    pub filter_checked: bool,
    pub cf_header_assumed: bool,
}

impl BlockNode {
    fn new(height: Height, header: Header) -> Self {
        Self {
            height,
            header,
            filter_commitment: None,
            filter_checked: false,
            cf_header_assumed: false,
        }
    }
}

#[derive(Debug)]
pub struct BlockTree {
    canonical_hashes: BTreeMap<Height, BlockHash>,
    headers: HashMap<BlockHash, BlockNode>,
    active_tip: Tip,
    candidate_forks: Vec<Tip>,
    network: Network,
}

#[allow(unused)]
impl BlockTree {
    pub(crate) fn new(tip: impl Into<Tip>, network: Network) -> Self {
        let tip = tip.into();
        Self {
            canonical_hashes: BTreeMap::new(),
            headers: HashMap::with_capacity(20_000),
            active_tip: tip,
            candidate_forks: Vec::with_capacity(2),
            network,
        }
    }

    // Inserts all headers from the snapshot.
    pub(crate) fn from_snapshot(snapshot: Snapshot, network: Network) -> Self {
        let mut headers = snapshot.into_headers().into_iter();
        let first = headers.next().expect("a snapshot is never empty");
        let mut tree = Self::new(first, network);
        let hash = first.block_hash();
        tree.headers
            .insert(hash, BlockNode::new(first.height, first.header));
        tree.canonical_hashes.insert(first.height, hash);
        for indexed in headers {
            let _ = tree.accept_header(indexed.header);
        }
        tree
    }

    pub(crate) fn from_genesis(network: Network) -> Self {
        Self::from_snapshot(Snapshot::genesis(network), network)
    }

    pub(crate) fn accept_header(&mut self, new_header: Header) -> AcceptHeaderChanges {
        let new_hash = new_header.block_hash();
        let prev_hash = new_header.prev_blockhash;

        if self.active_tip.hash.eq(&prev_hash) {
            let new_height = self.active_tip.height.increment();
            let params = self.network.params();
            let next_work = if !params.no_pow_retargeting
                && !params.allow_min_difficulty_blocks
                && new_height.is_adjustment_multiple(self.network)
            {
                self.compute_next_work_required(prev_hash)
            } else {
                self.active_tip.next_work_required
            };
            if let Some(work) = next_work {
                if new_header.bits.ne(&work) {
                    return AcceptHeaderChanges::Rejected(HeaderRejection::InvalidPow {
                        expected: work,
                        got: new_header.bits,
                    });
                }
            }
            let new_tip = Tip {
                hash: new_hash,
                height: new_height,
                next_work_required: next_work,
                acc_work: self.active_tip.acc_work + new_header.work(),
            };
            let new_block_node = BlockNode::new(new_height, new_header);
            self.headers.insert(new_hash, new_block_node);
            self.active_tip = new_tip;
            self.canonical_hashes.insert(new_height, new_hash);
            return AcceptHeaderChanges::Accepted {
                connected_at: IndexedHeader::new(new_height, new_header),
            };
        }

        if self.headers.contains_key(&new_hash) {
            return AcceptHeaderChanges::Duplicate;
        }

        if let Some(fork_index) = self
            .candidate_forks
            .iter()
            .position(|fork| fork.hash.eq(&prev_hash))
        {
            let fork = self.candidate_forks[fork_index];
            if let Some(node) = self.headers.get(&fork.hash) {
                let new_height = node.height.increment();
                let params = self.network.params();
                let next_work = if !params.no_pow_retargeting
                    && !params.allow_min_difficulty_blocks
                    && new_height.is_adjustment_multiple(self.network)
                {
                    self.compute_next_work_required(prev_hash)
                } else {
                    fork.next_work_required
                };
                if let Some(work) = next_work {
                    if new_header.bits.ne(&work) {
                        return AcceptHeaderChanges::Rejected(HeaderRejection::InvalidPow {
                            expected: work,
                            got: new_header.bits,
                        });
                    }
                }
                self.candidate_forks.swap_remove(fork_index);
                let new_tip = Tip {
                    hash: new_hash,
                    height: new_height,
                    next_work_required: next_work,
                    acc_work: fork.acc_work + new_header.work(),
                };
                let new_block_node = BlockNode::new(new_height, new_header);
                self.headers.insert(new_hash, new_block_node);
                if new_tip.acc_work > self.active_tip.acc_work {
                    self.candidate_forks.push(self.active_tip);
                    self.active_tip = new_tip;
                    let (accepted, disconnected) = self.switch_to_fork(&new_tip);
                    return AcceptHeaderChanges::Reorganization {
                        accepted,
                        disconnected,
                    };
                } else {
                    self.candidate_forks.push(new_tip);
                    return AcceptHeaderChanges::ExtendedFork {
                        connected_at: IndexedHeader::new(new_height, new_header),
                    };
                }
            }
        }

        match self.headers.get(&prev_hash) {
            // A new fork was detected
            Some(node) => {
                let new_height = node.height.increment();
                let params = self.network.params();
                let next_work = if !params.no_pow_retargeting
                    && !params.allow_min_difficulty_blocks
                    && new_height.is_adjustment_multiple(self.network)
                {
                    self.compute_next_work_required(prev_hash)
                } else {
                    Some(node.header.bits)
                };
                if let Some(work) = next_work {
                    if new_header.bits.ne(&work) {
                        return AcceptHeaderChanges::Rejected(HeaderRejection::InvalidPow {
                            expected: work,
                            got: new_header.bits,
                        });
                    }
                }
                let fork_height = self
                    .ancestors(prev_hash)
                    .find(|ancestor| {
                        self.block_hash_at_height(ancestor.height)
                            == Some(ancestor.header.block_hash())
                    })
                    .map(|ancestor| ancestor.height)
                    .unwrap_or_default();
                let active_work_above_fork = self
                    .iter_data()
                    .take_while(|ancestor| ancestor.height > fork_height)
                    .fold(Work::zero(), |acc, ancestor| acc + ancestor.header.work());
                let fork_work_above_fork = self
                    .ancestors(prev_hash)
                    .take_while(|ancestor| ancestor.height > fork_height)
                    .fold(Work::zero(), |acc, ancestor| acc + ancestor.header.work());
                let new_tip = Tip {
                    hash: new_hash,
                    height: new_height,
                    next_work_required: next_work,
                    // Swap the active branch's work above the fork point for the new branch's work.
                    acc_work: self.active_tip.acc_work - active_work_above_fork
                        + fork_work_above_fork
                        + new_header.work(),
                };
                self.candidate_forks.push(new_tip);
                let new_block_node = BlockNode::new(new_height, new_header);
                self.headers.insert(new_hash, new_block_node);
                AcceptHeaderChanges::ExtendedFork {
                    connected_at: IndexedHeader::new(new_height, new_header),
                }
            }
            // This chain doesn't link to ours in any known way
            None => AcceptHeaderChanges::Rejected(HeaderRejection::UnknownPrevHash(prev_hash)),
        }
    }

    fn switch_to_fork(&mut self, new_best: &Tip) -> (Vec<IndexedHeader>, Vec<IndexedHeader>) {
        let mut curr_hash = new_best.hash;
        let mut connections = Vec::new();
        let mut disconnections = Vec::new();
        while let Some((&height, &hash)) = self.canonical_hashes.last_key_value() {
            if height <= new_best.height {
                break;
            }
            self.canonical_hashes.remove(&height);
            if let Some(node) = self.headers.get(&hash) {
                disconnections.push(IndexedHeader::new(node.height, node.header));
            }
        }
        loop {
            match self.headers.get(&curr_hash) {
                Some(node) => {
                    let next = node.header.prev_blockhash;
                    match self.canonical_hashes.get_mut(&node.height) {
                        Some(canonical_hash) => {
                            let reorged_hash = *canonical_hash;
                            if reorged_hash.ne(&curr_hash) {
                                if let Some(reorged) = self.headers.get(&reorged_hash) {
                                    disconnections
                                        .push(IndexedHeader::new(reorged.height, reorged.header));
                                }
                                *canonical_hash = curr_hash;
                                connections.push(IndexedHeader::new(node.height, node.header));
                                curr_hash = next;
                            } else {
                                return (connections, disconnections);
                            }
                        }
                        None => {
                            self.canonical_hashes.insert(node.height, curr_hash);
                            connections.push(IndexedHeader::new(node.height, node.header));
                            curr_hash = next;
                        }
                    }
                }
                None => return (connections, disconnections),
            }
        }
    }

    fn compute_next_work_required(&self, parent: BlockHash) -> Option<CompactTarget> {
        // Do not audit the diffulty for `Testnet`. Auditing the difficulty properly for a testnet
        // will result in convoluted logic. This is a critical code block for mainnet and should be
        // as readable as possible
        if self.network.params().allow_min_difficulty_blocks {
            return None;
        }
        let adjustment_period =
            Height::from_u64_checked(self.network.params().difficulty_adjustment_interval())?;
        let epoch_end = self.headers.get(&parent)?;
        let epoch_start_height = epoch_end
            .height
            .increment()
            .checked_sub(adjustment_period)?;
        let epoch_start = self
            .ancestors(parent)
            .find(|node| node.height == epoch_start_height)?;
        let new_target = CompactTarget::from_header_difficulty_adjustment(
            epoch_start.header,
            epoch_end.header,
            self.network,
        );
        Some(new_target)
    }

    pub(crate) fn block_hash_at_height(&self, height: Height) -> Option<BlockHash> {
        if self.active_tip.height.eq(&height) {
            return Some(self.active_tip.hash);
        }
        self.canonical_hashes.get(&height).copied()
    }

    pub(crate) fn header_at_height(&self, height: Height) -> Option<Header> {
        let hash = self.canonical_hashes.get(&height)?;
        self.headers.get(hash).map(|node| node.header)
    }

    // Returns the height of `hash` only when it sits on the canonical chain of most work.
    // Returns `None` for unknown hashes and for hashes on stale/reorganized branches.
    pub(crate) fn height_of_hash_canonical_only(&self, hash: BlockHash) -> Option<Height> {
        let height = self.headers.get(&hash).map(|node| node.height)?;
        let canonical = self.block_hash_at_height(height)?;
        (canonical == hash).then_some(height)
    }

    pub(crate) fn height_of_hash(&self, hash: BlockHash) -> Option<Height> {
        self.headers.get(&hash).map(|node| node.height)
    }

    pub(crate) fn header_at_hash(&self, hash: BlockHash) -> Option<Header> {
        self.headers.get(&hash).map(|node| node.header)
    }

    pub(crate) fn height(&self) -> Height {
        self.active_tip.height
    }

    pub(crate) fn contains(&self, hash: BlockHash) -> bool {
        self.headers.contains_key(&hash) || self.active_tip.hash.eq(&hash)
    }

    pub(crate) fn tip_hash(&self) -> BlockHash {
        self.active_tip.hash
    }

    pub(crate) fn filter_hash(&self, block_hash: BlockHash) -> Option<FilterHash> {
        Some(
            self.headers
                .get(&block_hash)?
                .filter_commitment?
                .filter_hash,
        )
    }

    pub(crate) fn filter_commitment(&self, block_hash: BlockHash) -> Option<&FilterCommitment> {
        self.headers.get(&block_hash)?.filter_commitment.as_ref()
    }

    pub(crate) fn filter_hash_at_height(&self, height: impl Into<Height>) -> Option<FilterHash> {
        let height = height.into();
        let hash = self.canonical_hashes.get(&height)?;
        Some(self.headers.get(hash)?.filter_commitment?.filter_hash)
    }

    pub(crate) fn set_commitment(&mut self, commitment: FilterCommitment, hash: BlockHash) {
        if let Some(node) = self.headers.get_mut(&hash) {
            node.filter_commitment = Some(commitment)
        }
    }

    pub(crate) fn check_filter(&mut self, hash: BlockHash) {
        if let Some(node) = self.headers.get_mut(&hash) {
            node.filter_checked = true
        }
    }

    pub(crate) fn assume_checked_to(&mut self, assumed_height: Height) {
        let mut curr = self.tip_hash();
        while let Some(node) = self.headers.get_mut(&curr) {
            if node.height <= assumed_height {
                node.filter_checked = true;
                node.cf_header_assumed = true;
            }
            curr = node.header.prev_blockhash
        }
    }

    pub(crate) fn is_filter_checked(&self, hash: &BlockHash) -> bool {
        if let Some(node) = self.headers.get(hash) {
            return node.filter_checked;
        }
        false
    }

    pub(crate) fn reset_filter_state(&mut self) {
        for node in self.headers.values_mut() {
            node.filter_checked = false;
            node.cf_header_assumed = false;
            node.filter_commitment = None;
        }
    }

    pub(crate) fn filter_headers_synced(&self) -> bool {
        self.iter_data()
            .all(|node| node.filter_commitment.is_some() || node.cf_header_assumed)
    }

    pub(crate) fn filters_synced(&self) -> bool {
        self.iter_data().all(|node| node.filter_checked)
    }

    pub(crate) fn locators(&self) -> Vec<BlockHash> {
        let mut locators = Vec::new();
        locators.push(self.active_tip.hash);
        for locator in LOCATOR_INDEX {
            let height = self.active_tip.height.checked_sub(*locator);
            match height {
                Some(height) => match self.block_hash_at_height(height) {
                    Some(hash) => locators.push(hash),
                    None => return locators,
                },
                None => return locators,
            }
        }
        locators
    }

    pub(crate) fn iter_data(&self) -> BlockNodeIterator<'_> {
        self.ancestors(self.active_tip.hash)
    }

    // The lowest height of the canonical chain, or the tip if there is none.
    pub(crate) fn lowest_stored_block_height(&self) -> Height {
        self.canonical_hashes
            .first_key_value()
            .map(|(&height, _)| height)
            .unwrap_or(self.active_tip.height)
    }

    //For contiguous properties (being known, filter checked, etc.) we use binary search to find
    //the `BlockNode` for which it holds.
    pub(crate) fn highest_block_node_where(
        &self,
        pred: impl Fn(&BlockNode) -> bool,
    ) -> Option<&BlockNode> {
        let mut low = self
            .canonical_hashes
            .first_key_value()
            .map(|(&height, _)| height)?;
        let mut high = self.active_tip.height;
        let mut found = None;
        while low <= high {
            let mid = low + (high - low) / 2;
            match self
                .canonical_hashes
                .get(&mid)
                .and_then(|hash| self.headers.get(hash))
            {
                Some(node) if pred(node) => {
                    found = Some(node);
                    low = mid + 1;
                }
                _ => match mid.checked_sub(1) {
                    Some(below) => high = below,
                    None => break,
                },
            }
        }
        found
    }

    fn ancestors(&self, hash: BlockHash) -> BlockNodeIterator<'_> {
        BlockNodeIterator {
            block_tree: self,
            current: hash,
        }
    }

    pub(crate) fn iter_headers(&self) -> BlockHeaderIterator<'_> {
        BlockHeaderIterator {
            block_tree: self,
            current: self.active_tip.hash,
        }
    }
}

pub(crate) struct BlockHeaderIterator<'a> {
    block_tree: &'a BlockTree,
    current: BlockHash,
}

impl Iterator for BlockHeaderIterator<'_> {
    type Item = IndexedHeader;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.block_tree.headers.get(&self.current)?;
        self.current = node.header.prev_blockhash;
        Some(IndexedHeader::new(node.height, node.header))
    }
}

pub(crate) struct BlockNodeIterator<'a> {
    block_tree: &'a BlockTree,
    current: BlockHash,
}

impl<'a> Iterator for BlockNodeIterator<'a> {
    type Item = &'a BlockNode;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.block_tree.headers.get(&self.current)?;
        self.current = node.header.prev_blockhash;
        Some(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::constants::genesis_block;
    use bitcoind::serde_json;
    use std::fs::File;
    use std::str::FromStr;

    #[derive(Debug, Clone)]
    struct HexHeader(Header);
    crate::impl_deserialize!(HexHeader, Header);

    #[derive(Debug, Clone, serde::Deserialize)]
    struct GraphScenario {
        // Blocks that do not get reorged.
        base: Vec<HexHeader>,
        // Blocks that get reorged or become old
        stale: Vec<HexHeader>,
        // New competiting blocks
        new: Vec<HexHeader>,
    }

    #[derive(Debug, Clone, serde::Deserialize)]
    struct GraphTestFile {
        scenarios: Vec<GraphScenario>,
    }

    fn get_graph_scenario(index: usize) -> GraphScenario {
        let file = File::open("./tests/data/graph_scenarios.json").unwrap();
        let graph_cases: GraphTestFile = serde_json::from_reader(&file).unwrap();
        graph_cases.scenarios[index].clone()
    }

    #[test]
    fn test_depth_one_reorg() {
        let GraphScenario { base, stale, new } = get_graph_scenario(0);
        let tip = Tip::from_checkpoint(
            7,
            BlockHash::from_str("62c28f380692524a3a8f1fc66252bc0eb31d6b6a127d2263bdcbee172529fe16")
                .unwrap(),
        );
        let mut chain = BlockTree::new(tip, Network::Regtest);
        for header in &base {
            let accept = chain.accept_header(header.0);
            assert!(matches!(
                accept,
                AcceptHeaderChanges::Accepted { connected_at: _ }
            ));
        }
        for header in &stale {
            let accept = chain.accept_header(header.0);
            assert!(matches!(
                accept,
                AcceptHeaderChanges::Accepted { connected_at: _ }
            ));
        }
        // We just added 3 headers starting at height 7, so this should check out.
        assert_eq!(chain.height(), 10);
        let mut new_header_iter = new.into_iter().map(|hex| hex.0);
        let new_block_10 = new_header_iter.next().unwrap();
        let accept_new_10 = chain.accept_header(new_block_10);
        assert!(matches!(
            accept_new_10,
            AcceptHeaderChanges::ExtendedFork { connected_at: _ }
        ));
        assert_eq!(chain.height(), 10);
        let old_block_10 = stale.first().unwrap().0;
        assert_eq!(chain.header_at_height(10), Some(old_block_10));
        let block_11 = new_header_iter.next().unwrap();
        let accept_11 = chain.accept_header(block_11);
        match accept_11 {
            AcceptHeaderChanges::Reorganization {
                accepted,
                disconnected,
            } => {
                assert_eq!(
                    accepted,
                    vec![
                        IndexedHeader::new(11, block_11),
                        IndexedHeader::new(10, new_block_10)
                    ]
                );
                assert_eq!(old_block_10, disconnected.first().unwrap().header);
                assert_eq!(10, disconnected.first().unwrap().height);
                assert_eq!(1, disconnected.len())
            }
            _ => panic!("reorganization should have been accepted"),
        }
        assert_eq!(chain.header_at_height(12), None);
        assert_eq!(chain.header_at_height(11), Some(block_11));
        assert_eq!(chain.header_at_height(10), Some(new_block_10));
        assert_eq!(chain.header_at_height(9), Some(base[1].0));
        assert_eq!(chain.header_at_height(8), Some(base[0].0));
        // height_of_hash returns the height for hashes on the canonical chain
        assert_eq!(chain.height_of_hash(new_block_10.block_hash()), Some(10));
        assert_eq!(chain.height_of_hash(block_11.block_hash()), Some(11));
        // ...and None for hashes that were reorganized away, even though the header
        // is still stored in the graph.
        assert_eq!(
            chain.height_of_hash_canonical_only(old_block_10.block_hash()),
            None
        );
        // Unknown hashes also return None.
        let unknown =
            BlockHash::from_str("0000000000000000000000000000000000000000000000000000000000000000")
                .unwrap();
        assert_eq!(chain.height_of_hash(unknown), None);
    }

    #[test]
    fn test_depth_two_reorg() {
        let GraphScenario { base, stale, new } = get_graph_scenario(1);
        let mut chain = BlockTree::from_genesis(Network::Regtest);
        for header in &base {
            let accept = chain.accept_header(header.0);
            assert!(matches!(
                accept,
                AcceptHeaderChanges::Accepted { connected_at: _ }
            ));
        }
        for header in &stale {
            let accept = chain.accept_header(header.0);
            assert!(matches!(
                accept,
                AcceptHeaderChanges::Accepted { connected_at: _ }
            ));
        }
        // We started from genesis and add 4 blocks.
        assert_eq!(chain.height(), 4);
        let mut new_header_iter = new.into_iter().map(|hex| hex.0);
        let new_block_3 = new_header_iter.next().unwrap();
        // Create a new fork
        let accept_new_3 = chain.accept_header(new_block_3);
        assert!(matches!(
            accept_new_3,
            AcceptHeaderChanges::ExtendedFork { connected_at: _ }
        ));
        assert_eq!(chain.height(), 4);
        assert_eq!(chain.header_at_height(3), Some(stale[0].0));
        // Advertise the same fork
        let accept_new_3 = chain.accept_header(new_block_3);
        assert!(matches!(accept_new_3, AcceptHeaderChanges::Duplicate));
        assert_eq!(chain.height(), 4);
        // Extend the fork, but do not switch to it
        let new_block_4 = new_header_iter.next().unwrap();
        let accept_new_4 = chain.accept_header(new_block_4);
        assert!(matches!(
            accept_new_4,
            AcceptHeaderChanges::ExtendedFork { connected_at: _ }
        ));
        assert_eq!(chain.height(), 4);
        assert_eq!(chain.header_at_height(4), Some(stale[1].0));
        assert_eq!(chain.header_at_height(3), Some(stale[0].0));
        assert_eq!(chain.header_at_height(2), Some(base[1].0));
        assert_eq!(chain.header_at_height(1), Some(base[0].0));
    }

    #[test]
    fn test_assumed_checked() {
        let GraphScenario {
            base,
            stale: _,
            new: _,
        } = get_graph_scenario(3);
        let mut chain = BlockTree::from_genesis(Network::Regtest);
        for header in base.into_iter().map(|hex| hex.0) {
            chain.accept_header(header);
        }
        chain.assume_checked_to(3);
        assert!(!chain.filters_synced());
        assert!(!chain.filter_headers_synced());
        chain.assume_checked_to(4);
        assert!(chain.filters_synced());
        assert!(chain.filter_headers_synced());
    }

    fn store_node(
        tree: &mut BlockTree,
        height: u32,
        header: Header,
        previous_work: Work,
        canonical: bool,
    ) -> Work {
        let work = previous_work + header.work();
        tree.headers
            .insert(header.block_hash(), BlockNode::new(height, header));
        if canonical {
            tree.canonical_hashes.insert(height, header.block_hash());
        }
        work
    }

    #[test]
    fn test_shorter_fork_reorg() {
        let network = Network::Bitcoin;
        let hard = CompactTarget::from_consensus(0x1c0ffff0);
        let easy = CompactTarget::from_consensus(0x1c3fffc0);
        let mut common = genesis_block(network).header;
        common.bits = hard;
        common.time = 1_600_000_000 + 1_000_000;
        let mut tree = BlockTree::new(Tip::from_checkpoint(2013, common.prev_blockhash), network);
        let common_work = store_node(&mut tree, 2014, common, Work::zero(), true);
        let mut old = common;
        old.prev_blockhash = common.block_hash();
        old.time = 1_600_000_000 + 4 * 1_209_600;
        let mut old_work = store_node(&mut tree, 2015, old, common_work, true);
        let mut old_branch = vec![old];
        for height in 2016..=2020 {
            let mut next = old;
            next.prev_blockhash = old.block_hash();
            next.time += 600;
            next.bits = easy;
            old_work = store_node(&mut tree, height, next, old_work, true);
            old_branch.push(next);
            old = next;
        }
        tree.active_tip = Tip {
            hash: old.block_hash(),
            height: 2020,
            next_work_required: Some(easy),
            acc_work: old_work,
        };

        let mut fork = common;
        fork.prev_blockhash = common.block_hash();
        fork.time = 1_600_000_000 + 1_209_600;
        let mut fork_work = store_node(&mut tree, 2015, fork, common_work, false);
        let mut next = fork;
        next.prev_blockhash = fork.block_hash();
        next.time += 600;
        fork = next;
        fork_work = store_node(&mut tree, 2016, fork, fork_work, false);
        assert!(fork_work < old_work);
        tree.candidate_forks.push(Tip {
            hash: fork.block_hash(),
            height: 2016,
            next_work_required: Some(hard),
            acc_work: fork_work,
        });

        let mut winning = fork;
        winning.prev_blockhash = fork.block_hash();
        winning.time += 600;
        assert!(fork_work + winning.work() > old_work);
        let disconnected = match tree.accept_header(winning) {
            AcceptHeaderChanges::Reorganization { disconnected, .. } => disconnected,
            other => panic!("expected a shorter, higher-work reorganization: {other:?}"),
        };
        assert_eq!(tree.height(), 2017);
        let old_tail_hash = old_branch.last().unwrap().block_hash();
        assert_eq!(
            tree.height_of_hash_canonical_only(old_tail_hash),
            None,
            "the displaced height-2020 block is still advertised as canonical"
        );
        for height in 2018..=2020 {
            assert_eq!(tree.block_hash_at_height(height), None);
            assert_eq!(tree.header_at_height(height), None);
        }
        assert_eq!(disconnected.len(), old_branch.len());
        for header in old_branch {
            assert!(disconnected.iter().any(|entry| entry.header == header));
        }
    }

    fn mine_child(parent: Header, delay: u32, bits: CompactTarget) -> Header {
        let mut child = parent;
        child.prev_blockhash = parent.block_hash();
        child.time += delay;
        child.bits = bits;
        child.nonce = 0;
        while child.validate_pow(child.target()).is_err() {
            child.nonce += 1;
        }
        child
    }

    #[test]
    fn test_rejected_fork_extension_keeps_fork() {
        let mut tree = BlockTree::from_genesis(Network::Regtest);
        let genesis = genesis_block(Network::Regtest).header;
        let bits = genesis.bits;
        let common = mine_child(genesis, 600, bits);
        let a2 = mine_child(common, 600, bits);
        let a3 = mine_child(a2, 600, bits);
        let b2 = mine_child(common, 601, bits);
        let b3 = mine_child(b2, 600, bits);
        for header in [common, a2, a3, b2, b3] {
            tree.accept_header(header);
        }
        assert_eq!(tree.tip_hash(), a3.block_hash());

        let invalid = mine_child(b3, 600, CompactTarget::from_consensus(0x2100ffff));
        assert!(matches!(
            tree.accept_header(invalid),
            AcceptHeaderChanges::Rejected(HeaderRejection::InvalidPow { .. })
        ));
        assert_eq!(tree.tip_hash(), a3.block_hash());

        let b4 = mine_child(b3, 601, bits);
        assert!(matches!(
            tree.accept_header(b4),
            AcceptHeaderChanges::Reorganization { .. }
        ));
        assert_eq!(tree.tip_hash(), b4.block_hash());
    }

    #[test]
    fn test_reorg_back_then_fork_from_stale_block() {
        let mut tree = BlockTree::from_genesis(Network::Regtest);
        let genesis = genesis_block(Network::Regtest).header;
        let bits = genesis.bits;
        let common = mine_child(genesis, 600, bits);
        let a2 = mine_child(common, 600, bits);
        let a3 = mine_child(a2, 600, bits);
        let b2 = mine_child(common, 601, bits);
        let b3 = mine_child(b2, 600, bits);
        let b4 = mine_child(b3, 600, bits);
        for header in [common, a2, a3, b2, b3] {
            tree.accept_header(header);
        }
        assert!(matches!(
            tree.accept_header(b4),
            AcceptHeaderChanges::Reorganization { .. }
        ));
        assert_eq!(tree.tip_hash(), b4.block_hash());

        let a4 = mine_child(a3, 600, bits);
        let a5 = mine_child(a4, 600, bits);
        assert!(matches!(
            tree.accept_header(a4),
            AcceptHeaderChanges::ExtendedFork { .. }
        ));
        assert!(matches!(
            tree.accept_header(a5),
            AcceptHeaderChanges::Reorganization { .. }
        ));
        assert_eq!(tree.tip_hash(), a5.block_hash());
        assert_eq!(tree.header_at_height(2), Some(a2));

        let c3 = mine_child(b2, 602, bits);
        let c4 = mine_child(c3, 600, bits);
        let c5 = mine_child(c4, 600, bits);
        let c6 = mine_child(c5, 600, bits);
        for header in [c3, c4, c5] {
            assert!(matches!(
                tree.accept_header(header),
                AcceptHeaderChanges::ExtendedFork { .. }
            ));
        }
        assert_eq!(tree.tip_hash(), a5.block_hash());
        assert!(matches!(
            tree.accept_header(c6),
            AcceptHeaderChanges::Reorganization { .. }
        ));
        assert_eq!(tree.tip_hash(), c6.block_hash());
        assert_eq!(tree.header_at_height(2), Some(b2));
        assert_eq!(tree.header_at_height(3), Some(c3));
    }

    #[test]
    fn test_longer_fork_with_less_work() {
        let network = Network::Bitcoin;
        let hard = CompactTarget::from_consensus(0x1c0ffff0);
        let easy = CompactTarget::from_consensus(0x1c3fffc0);
        let template = genesis_block(network).header;
        let child = |parent: Header, delay: u32, bits: CompactTarget| {
            let mut child = template;
            child.prev_blockhash = parent.block_hash();
            child.time = parent.time + delay;
            child.bits = bits;
            child
        };
        let mut common = template;
        common.bits = easy;
        let mut tree = BlockTree::new(Tip::from_checkpoint(99, common.prev_blockhash), network);
        let a101 = child(common, 600, hard);
        let a102 = child(a101, 600, hard);
        for header in [common, a101, a102] {
            assert!(matches!(
                tree.accept_header(header),
                AcceptHeaderChanges::Accepted { .. }
            ));
        }
        let active_work = a101.work() + a102.work();

        let mut fork = Vec::new();
        let mut parent = common;
        for _ in 0..9 {
            let next = child(parent, 601, easy);
            fork.push(next);
            parent = next;
        }
        let fork_work = |len: usize| {
            fork[..len]
                .iter()
                .fold(Work::zero(), |acc, header| acc + header.work())
        };
        assert!(fork_work(8) <= active_work);
        assert!(fork_work(9) > active_work);
        for header in &fork[..8] {
            assert!(matches!(
                tree.accept_header(*header),
                AcceptHeaderChanges::ExtendedFork { .. }
            ));
        }
        assert_eq!(tree.tip_hash(), a102.block_hash());
        assert!(matches!(
            tree.accept_header(fork[8]),
            AcceptHeaderChanges::Reorganization { .. }
        ));
        assert_eq!(tree.height(), 109);
    }

    #[test]
    fn test_fork_retarget_uses_fork_ancestors() {
        let network = Network::Bitcoin;
        let template = genesis_block(network).header;
        let bits = CompactTarget::from_consensus(0x1c0ffff0);
        let mut tree = BlockTree::new(Tip::from_checkpoint(2015, template.block_hash()), network);
        let mut epoch = Vec::new();
        for height in 2016..=4031 {
            let mut header = template;
            header.prev_blockhash = tree.tip_hash();
            header.bits = bits;
            header.time = 1_600_000_000 + (height - 2016) * 600;
            if height == 4031 {
                header.time += 600;
            }
            assert!(matches!(
                tree.accept_header(header),
                AcceptHeaderChanges::Accepted { .. }
            ));
            epoch.push(header);
        }
        let start = epoch[0];
        let canonical_end = epoch[2015];
        let fork_parent = epoch[2014];

        let canonical_bits =
            CompactTarget::from_header_difficulty_adjustment(start, canonical_end, network);
        let mut canonical_next = template;
        canonical_next.prev_blockhash = canonical_end.block_hash();
        canonical_next.bits = canonical_bits;
        canonical_next.time = canonical_end.time + 600;
        assert!(matches!(
            tree.accept_header(canonical_next),
            AcceptHeaderChanges::Accepted { .. }
        ));

        let mut fork_end = canonical_end;
        fork_end.prev_blockhash = fork_parent.block_hash();
        fork_end.time -= 600;
        assert!(matches!(
            tree.accept_header(fork_end),
            AcceptHeaderChanges::ExtendedFork { .. }
        ));
        let fork_bits = CompactTarget::from_header_difficulty_adjustment(start, fork_end, network);
        assert_ne!(fork_bits, canonical_bits);

        let mut invalid_fork_next = canonical_next;
        invalid_fork_next.prev_blockhash = fork_end.block_hash();
        assert!(matches!(
            tree.accept_header(invalid_fork_next),
            AcceptHeaderChanges::Rejected(HeaderRejection::InvalidPow { .. })
        ));
        assert!(!tree.contains(invalid_fork_next.block_hash()));

        let mut fork_next = invalid_fork_next;
        fork_next.bits = fork_bits;
        assert!(matches!(
            tree.accept_header(fork_next),
            AcceptHeaderChanges::Reorganization { .. }
        ));
        assert_eq!(tree.tip_hash(), fork_next.block_hash());
    }

    #[test]
    fn test_locators_start_at_tip() {
        let mut tree = BlockTree::from_genesis(Network::Regtest);
        let genesis = genesis_block(Network::Regtest).header;
        let mut parent = genesis;
        for _ in 0..1100 {
            let child = mine_child(parent, 600, genesis.bits);
            tree.accept_header(child);
            parent = child;
        }
        let locators = tree.locators();
        assert_eq!(locators.len(), LOCATOR_INDEX.len() + 1);
        assert_eq!(locators[0], tree.tip_hash());
        for (locator, depth) in locators[1..].iter().zip(LOCATOR_INDEX) {
            assert_eq!(Some(*locator), tree.block_hash_at_height(1100 - depth));
        }
        let mut short = BlockTree::from_genesis(Network::Regtest);
        let child = mine_child(genesis, 600, genesis.bits);
        short.accept_header(child);
        assert_eq!(short.locators().first(), Some(&child.block_hash()));
    }
}
