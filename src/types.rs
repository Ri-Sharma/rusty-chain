use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Copy, Hash)]
pub struct OutPoint {
    pub txid: [u8; 32],
    pub vout: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TxOutput {
    pub amount: u64,
    pub recipient_pubkey: [u8; 32],
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TxInput {
    pub prev_out: OutPoint,
    pub signature: Vec<u8>,
    pub pubkey: [u8; 32],
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub inputs: Vec<TxInput>,
    pub outputs: Vec<TxOutput>,
    pub timestamp_ms: u64,
}

impl Transaction {
    pub const BLOCK_SUBSIDY: u64 = 50_000;

    pub fn coinbase(recipient_pubkey: [u8; 32], reward: u64, timestamp_ms: u64) -> Self {
        let output = TxOutput {
            amount: reward,
            recipient_pubkey,
        };

        Transaction {
            inputs: vec![],
            outputs: vec![output],
            timestamp_ms,
        }
    }

    pub fn is_coinbase(&self) -> bool {
        self.inputs.is_empty()
    }

    pub fn txid(&self) -> [u8; 32] {
        let serialized = bincode::serialize(self).unwrap();
        Sha256::digest(serialized).into()
    }

    pub fn signing_hash(&self) -> [u8; 32] {
        let prev_outs: Vec<OutPoint> = self.inputs.iter().map(|i| i.prev_out).collect();

        let serialized =
            bincode::serialize(&(prev_outs, &self.outputs, self.timestamp_ms)).unwrap();
        Sha256::digest(serialized).into()
    }

    pub fn verify_input(&self, input: &TxInput, prev_output: &TxOutput) -> bool {
        if input.pubkey.ne(&prev_output.recipient_pubkey) {
            return false;
        }

        let Ok(vk) = VerifyingKey::from_bytes(&input.pubkey) else {
            return false;
        };
        let Ok(sign) = Signature::from_slice(&input.signature) else {
            return false;
        };

        vk.verify(&self.signing_hash(), &sign).is_ok()
    }
}

#[derive(Clone)]
pub struct Wallet {
    signing_key: SigningKey,
}

impl Wallet {
    pub fn from_seed(seed: u8) -> Self {
        Wallet {
            signing_key: SigningKey::from_bytes(&[seed; 32]),
        }
    }

    pub fn pubkey(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn sign(&self, digest: &[u8; 32]) -> Vec<u8> {
        self.signing_key.sign(digest).to_bytes().to_vec()
    }
}

fn generate_key(seed: &[u8]) -> [u8; 32] {
    let hash = Sha256::digest(seed);
    hash.into()
}

pub fn compute_merkle_root(txids: &[[u8; 32]]) -> [u8; 32] {
    if txids.is_empty() {
        return [0; 32];
    }
    if txids.len() == 1 {
        return txids[0];
    }

    let mut level = txids.to_vec();

    while level.len() > 1 {
        let mut next = Vec::with_capacity(level.len().div_ceil(2));

        for chunk in level.chunks(2) {
            if chunk.len() == 1 {
                next.push(hash_pair(chunk[0], chunk[0]));
            } else {
                next.push(hash_pair(chunk[0], chunk[1]));
            }
        }
        level = next;
    }

    level[0]
}

fn hash_pair(left: [u8; 32], right: [u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(left);
    hasher.update(right);
    hasher.finalize().into()
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct BlockHeader {
    pub height: u64,
    pub prev_hash: [u8; 32],
    pub merkle_root: [u8; 32],
    pub timestamp_ms: u64,
    pub difficulty_bits: u32,
    pub nonce: u64,
}

impl BlockHeader {
    pub fn hash(&self) -> [u8; 32] {
        let serialized = bincode::serialize(&self).unwrap();
        Sha256::digest(serialized).into()
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub header: BlockHeader,
    pub transactions: Vec<Transaction>,
}

impl Block {
    pub fn merkle_root(&self) -> [u8; 32] {
        let txns: Vec<[u8; 32]> = self.transactions.iter().map(|t| t.txid()).collect();
        compute_merkle_root(&txns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_methods() {
        let a_key = generate_key(b"alice");
        let b_key = generate_key(b"bob");

        // Verify that coinbase transaction is getting generated successfully.
        let mut cb_txn = Transaction::coinbase(a_key, Transaction::BLOCK_SUBSIDY, 1_000);
        assert!(cb_txn.is_coinbase());

        // Verify txid is same if no change occurred in between.
        let txn_id = cb_txn.txid();
        assert_eq!(txn_id, cb_txn.txid());

        // Verify txid is different when some change occurred in between.
        cb_txn.timestamp_ms = 1_001;
        assert_ne!(txn_id, cb_txn.txid());

        // Dummy transaction
        let mut rg_txn = Transaction {
            inputs: vec![TxInput {
                prev_out: OutPoint {
                    txid: cb_txn.txid(),
                    vout: 0,
                },
                signature: vec![],
                pubkey: a_key,
            }],
            outputs: vec![
                TxOutput {
                    amount: 1_000,
                    recipient_pubkey: b_key,
                },
                TxOutput {
                    amount: 49_000,
                    recipient_pubkey: a_key,
                },
            ],
            timestamp_ms: 1_002,
        };

        assert!(!rg_txn.is_coinbase());

        let rg_txn_id = rg_txn.txid();
        assert_eq!(rg_txn_id, rg_txn.txid());

        rg_txn.outputs[0].amount = 999;
        assert_ne!(rg_txn_id, rg_txn.txid());
    }

    #[test]
    fn test_transaction() {
        let alice = Wallet::from_seed(100);
        let bob = Wallet::from_seed(101);

        let a_key = alice.pubkey();
        let b_key = bob.pubkey();

        let cb_txn = Transaction::coinbase(a_key, Transaction::BLOCK_SUBSIDY, 1_000);

        // Alice spending her own UTXO verifies.
        let mut txn = Transaction {
            inputs: vec![TxInput {
                prev_out: OutPoint {
                    txid: cb_txn.txid(),
                    vout: 0,
                },
                signature: vec![],
                pubkey: a_key,
            }],
            outputs: vec![
                TxOutput {
                    amount: 1_000,
                    recipient_pubkey: b_key,
                },
                TxOutput {
                    amount: 49_000,
                    recipient_pubkey: a_key,
                },
            ],
            timestamp_ms: 1_002,
        };

        let digest = txn.signing_hash();
        txn.inputs[0].signature = alice.sign(&digest);

        assert!(txn.verify_input(&txn.inputs[0], &cb_txn.outputs[0]));

        // Negative cases.
        //--
        let mut txn_2 = txn.clone();
        txn_2.inputs[0].signature = bob.sign(&digest);

        assert!(!txn_2.verify_input(&txn_2.inputs[0], &cb_txn.outputs[0]));

        //--
        let mut txn_3 = txn.clone();
        txn_3.inputs[0].pubkey = b_key;
        txn_3.inputs[0].signature = bob.sign(&digest);

        assert!(!txn_3.verify_input(&txn_3.inputs[0], &cb_txn.outputs[0]));

        //--
        let mut txn_4 = txn.clone();
        txn_4.outputs[0].amount += 1;

        assert!(!txn_4.verify_input(&txn_4.inputs[0], &cb_txn.outputs[0]));

        //--
        txn.inputs[0].signature = vec![1, 2, 3];
        assert!(!txn.verify_input(&txn.inputs[0], &cb_txn.outputs[0])); // verify no panic!
    }

    #[test]
    fn test_compute_merkle_root() {
        let mut txns = [[0u8; 32]; 5];

        for i in 0..5 {
            txns[i] = Wallet::from_seed(i as u8).pubkey();
        }

        // 1
        let mut hash = compute_merkle_root(&txns[0..1]);
        assert_eq!(hash, txns[0]);

        // 2
        hash = compute_merkle_root(&txns[0..2]);
        assert_eq!(hash, hash_pair(txns[0], txns[1]));

        // 3
        hash = compute_merkle_root(&txns[0..3]);
        assert_eq!(
            hash,
            hash_pair(hash_pair(txns[0], txns[1]), hash_pair(txns[2], txns[2]))
        );

        // 5
        hash = compute_merkle_root(&txns);
        assert_eq!(
            hash,
            hash_pair(
                hash_pair(hash_pair(txns[0], txns[1]), hash_pair(txns[2], txns[3])),
                hash_pair(hash_pair(txns[4], txns[4]), hash_pair(txns[4], txns[4]))
            )
        );
    }

    #[test]
    fn test_block_header_deterministic() {
        let mut bh = BlockHeader {
            height: 1,
            prev_hash: Wallet::from_seed(2).pubkey(),
            merkle_root: Wallet::from_seed(3).pubkey(),
            timestamp_ms: 4,
            difficulty_bits: 6,
            nonce: 7,
        };

        let hash = bh.hash();
        assert_eq!(hash, bh.hash());

        bh.nonce += 1;
        assert_ne!(hash, bh.hash());
    }

    #[test]
    fn test_block_mutation_breaks_merkle() {
        let alice = Wallet::from_seed(1);
        let bob = Wallet::from_seed(2);

        let cb_txn1 = Transaction::coinbase(alice.pubkey(), Transaction::BLOCK_SUBSIDY, 1_000);
        let cb_txn2 = Transaction::coinbase(bob.pubkey(), Transaction::BLOCK_SUBSIDY, 1_001);

        let merkle_root = compute_merkle_root(&[cb_txn1.txid(), cb_txn2.txid()]);
        let mut block = Block {
            header: BlockHeader {
                merkle_root,
                height: 1,
                prev_hash: [0u8; 32],
                timestamp_ms: 3,
                difficulty_bits: 4,
                nonce: 5,
            },
            transactions: vec![cb_txn1, cb_txn2],
        };

        assert_eq!(block.header.merkle_root, block.merkle_root());

        block.transactions[0].outputs[0].amount += 1;
        assert_ne!(block.header.merkle_root, block.merkle_root());
    }
}
