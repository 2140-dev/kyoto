use std::fmt::Debug;

use bitcoin::BlockHash;

use crate::impl_sourceless_error;

/// Errors that prevent the node from running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeError {
    /// The node has exhausted all possible options for peers.
    NoReachablePeers,
}

impl core::fmt::Display for NodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NodeError::NoReachablePeers => {
                write!(f, "the node has exhausted all possible options for peers")
            }
        }
    }
}

impl_sourceless_error!(NodeError);

/// Errors occurring when the client is talking to the node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClientError {
    /// The channel to the node was likely closed and dropped from memory.
    Send,
    /// A channel was dropped before sending its value back.
    Recv,
}

impl core::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Send => {
                write!(f, "the receiver of this message was dropped from memory")
            }
            ClientError::Recv => {
                write!(f, "the sender of data was dropped from memory")
            }
        }
    }
}

impl_sourceless_error!(ClientError);

/// Errors occurring when the client is fetching blocks from the node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FetchBlockError {
    /// The channel to the node was likely closed and dropped from memory.
    /// This implies the node is not running.
    Send,
    /// The channel to the client was likely closed by the node and dropped from memory.
    Recv,
    /// The hash is not a member of the chain of most work.
    UnknownHash,
    /// The witness data of the block does not match the commitment in the coinbase.
    InvalidWitnessCommitment,
    /// The block was reorganized out of the chain of most work while the request was pending.
    Reorged(BlockHash),
}

impl core::fmt::Display for FetchBlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchBlockError::Send => {
                write!(f, "the receiver of this message was dropped from memory")
            }
            FetchBlockError::Recv => write!(
                f,
                "the channel to the client was likely closed by the node and dropped from memory"
            ),
            FetchBlockError::UnknownHash => {
                write!(f, "the hash is not a member of the chain of most work")
            }
            FetchBlockError::InvalidWitnessCommitment => {
                write!(
                    f,
                    "the block witness data does not match the coinbase commitment"
                )
            }
            FetchBlockError::Reorged(hash) => {
                write!(
                    f,
                    "block {hash} was reorganized out of the chain of most work while pending"
                )
            }
        }
    }
}

impl_sourceless_error!(FetchBlockError);

/// Errors when constructing transaction packages.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PackageError {
    /// Packages may not include more than two transactions and must include at least one
    /// transaction.
    InvalidPackageLength(usize),
    /// Child transactions must spend an output from the parent.
    UnrelatedTransactions,
}

impl core::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackageError::InvalidPackageLength(s) => {
                write!(
                    f,
                    "package must include at most two transactions, got {}",
                    s
                )
            }
            PackageError::UnrelatedTransactions => {
                write!(f, "packages must have dependent inputs and outputs")
            }
        }
    }
}

impl_sourceless_error!(PackageError);

/// Errors building a [`Snapshot`](crate::Snapshot) from a list of headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotError {
    /// No headers were provided.
    Empty,
    /// The header at this height does not extend the header before it.
    NotContiguous {
        /// Height of the first header that does not connect.
        height: u32,
    },
}

impl core::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapshotError::Empty => write!(f, "a snapshot needs at least one header"),
            SnapshotError::NotContiguous { height } => write!(
                f,
                "the header at height {height} does not extend the previous header"
            ),
        }
    }
}

impl_sourceless_error!(SnapshotError);
