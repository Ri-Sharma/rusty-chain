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
}
