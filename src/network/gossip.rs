use std::collections::HashSet;

use bitcoin::{OutPoint, ScriptBuf, Transaction};
use tokio::sync::mpsc::Sender;

#[derive(Debug, Clone, Copy)]
pub(crate) enum TransactionCheck {
    NoMatch,
    SentToClient,
    Failed,
}

#[derive(Debug)]
pub(crate) struct GossipMonitor {
    scripts: HashSet<ScriptBuf>,
    txins: HashSet<OutPoint>,
    forward_all: bool,
    sender: Sender<Transaction>,
}

impl GossipMonitor {
    pub(crate) fn new(
        scripts: HashSet<ScriptBuf>,
        txins: HashSet<OutPoint>,
        forward_all: bool,
        sender: Sender<Transaction>,
    ) -> Self {
        Self {
            scripts,
            txins,
            forward_all,
            sender,
        }
    }

    pub(crate) fn extend(
        &mut self,
        scripts: impl IntoIterator<Item = ScriptBuf>,
        txins: impl IntoIterator<Item = OutPoint>,
        forward_all: bool,
    ) {
        self.scripts.extend(scripts);
        self.txins.extend(txins);
        self.forward_all |= forward_all;
    }

    fn matches(&self, tx: &Transaction) -> bool {
        // All transactions check all outputs for constant time scanning
        let mut is_relevant = self.forward_all;
        for txin in &tx.input {
            is_relevant |= self.txins.contains(&txin.previous_output);
        }
        for txout in &tx.output {
            is_relevant |= self.scripts.contains(&txout.script_pubkey);
        }
        is_relevant
    }

    pub(crate) fn check_tx(&self, tx: Transaction) -> TransactionCheck {
        if self.matches(&tx) {
            let sent = self.sender.try_send(tx).is_ok();
            if sent {
                TransactionCheck::SentToClient
            } else {
                TransactionCheck::Failed
            }
        } else {
            TransactionCheck::NoMatch
        }
    }
}
