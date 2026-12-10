//! The transaction formats `svm::process_instructions` can send: legacy, or v1 (SIMD-0385).
//!
//! Signers and the signature combiner carry every transaction as a legacy `Transaction`. Its
//! header, account keys, blockhash and compiled instructions are exactly a v1 message's, which
//! adds only a transaction config (compute unit limit and the like). What differs is bytes: a v1
//! signature covers the serialized v1 message, and a v1 transaction travels in the v1 wire
//! layout, which allows 4,096 bytes instead of 1,232. This module owns those differences, so
//! the rest of the pipeline does not branch on the format.

use solana_keypair::Keypair;
use solana_message_v1::{compiled_instruction::CompiledInstruction, v1, MessageHeader};
use solana_signer::Signer;
use solana_transaction::Transaction;
use solana_transaction_rpc::versioned::VersionedTransaction;
use txtx_addon_kit::types::diagnostics::Diagnostic;
use txtx_addon_kit::types::stores::ValueStore;

use crate::constants::{COMPUTE_UNIT_LIMIT, LOADED_ACCOUNTS_DATA_SIZE_LIMIT, TRANSACTION_VERSION};

/// The largest v1 transaction, signatures included (SIMD-0385).
pub const V1_TRANSACTION_BYTES_MAX: usize = v1::MAX_TRANSACTION_SIZE;

// A v1 message's config replaces compute budget instructions, and the runtime reads an unset
// limit as zero, so a v1 transaction without limits cannot run anything. When an action sets
// none, these defaults give it what a legacy transaction gets without compute budget
// instructions (agave's `DEFAULT_INSTRUCTION_COMPUTE_UNIT_LIMIT`, `MAX_COMPUTE_UNIT_LIMIT` and
// `MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES`).
const DEFAULT_INSTRUCTION_COMPUTE_UNIT_LIMIT: u32 = 200_000;
const MAX_COMPUTE_UNIT_LIMIT: u32 = 1_400_000;
const MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES: u32 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransactionVersion {
    Legacy,
    /// In a v1 transaction, compute-budget instructions are no-ops: the limits live in the
    /// message's config instead. `None` takes the legacy default.
    V1 {
        compute_unit_limit: Option<u32>,
        loaded_accounts_data_size_limit: Option<u32>,
    },
}

impl TransactionVersion {
    /// Reads `transaction_version` ("legacy", the default, or "v1"), `compute_unit_limit` and
    /// `loaded_accounts_data_size_limit`.
    pub fn from_values(values: &ValueStore) -> Result<Self, Diagnostic> {
        let compute_unit_limit = read_u32(values, COMPUTE_UNIT_LIMIT)?;
        let loaded_accounts_data_size_limit = read_u32(values, LOADED_ACCOUNTS_DATA_SIZE_LIMIT)?;
        match values.get_string(TRANSACTION_VERSION) {
            None | Some("legacy") => {
                if compute_unit_limit.is_some() || loaded_accounts_data_size_limit.is_some() {
                    return Err(diagnosed_error!(
                        "compute_unit_limit and loaded_accounts_data_size_limit apply to v1 \
                         transactions only; a legacy transaction sets its limits with compute \
                         budget instructions"
                    ));
                }
                Ok(TransactionVersion::Legacy)
            }
            Some("v1") => {
                Ok(TransactionVersion::V1 { compute_unit_limit, loaded_accounts_data_size_limit })
            }
            Some(other) => Err(diagnosed_error!(
                "transaction_version must be \"legacy\" or \"v1\", found \"{other}\""
            )),
        }
    }

    /// The bytes each signer signs.
    pub fn message_bytes(&self, transaction: &Transaction) -> Vec<u8> {
        match self {
            TransactionVersion::Legacy => transaction.message_data(),
            TransactionVersion::V1 { .. } => self.v1_message(transaction).serialize(),
        }
    }

    /// Signs with each keypair, in the slot its public key holds among the required signers.
    pub fn partial_sign(
        &self,
        transaction: &mut Transaction,
        keypairs: &[&Keypair],
    ) -> Result<(), Diagnostic> {
        if let TransactionVersion::Legacy = self {
            let blockhash = transaction.message.recent_blockhash;
            return transaction
                .try_partial_sign(keypairs, blockhash)
                .map_err(|e| diagnosed_error!("failed to sign transaction: {e}"));
        }
        let message_bytes = self.message_bytes(transaction);
        let signers_count = usize::from(transaction.message.header.num_required_signatures);
        assert_eq!(transaction.signatures.len(), signers_count, "one signature slot per signer");
        for keypair in keypairs {
            let public_key = keypair.pubkey();
            let slot = transaction.message.account_keys[..signers_count]
                .iter()
                .position(|key| *key == public_key)
                .ok_or_else(|| {
                    diagnosed_error!("failed to sign transaction: {public_key} is not a signer")
                })?;
            transaction.signatures[slot] = keypair.sign_message(&message_bytes);
        }
        Ok(())
    }

    /// Checks every signature against the bytes this format signs.
    pub fn verify(&self, transaction: &Transaction) -> Result<(), Diagnostic> {
        if let TransactionVersion::Legacy = self {
            return transaction
                .verify_and_hash_message()
                .map(|_| ())
                .map_err(|e| diagnosed_error!("{e}"));
        }
        let message_bytes = self.message_bytes(transaction);
        let signers_count = usize::from(transaction.message.header.num_required_signatures);
        if transaction.signatures.len() != signers_count {
            return Err(diagnosed_error!(
                "expected {signers_count} signatures, found {}",
                transaction.signatures.len()
            ));
        }
        for (signature, key) in transaction.signatures.iter().zip(&transaction.message.account_keys)
        {
            if !signature.verify(key.as_ref(), &message_bytes) {
                return Err(diagnosed_error!("signature of {key} does not verify"));
            }
        }
        Ok(())
    }

    /// The v1 wire transaction; `None` for a legacy one, which is sent as it is.
    pub fn v1_wire_transaction(
        &self,
        transaction: &Transaction,
    ) -> Result<Option<VersionedTransaction>, Diagnostic> {
        if let TransactionVersion::Legacy = self {
            return Ok(None);
        }
        let message = self.v1_message(transaction);
        message.validate().map_err(|e| diagnosed_error!("invalid v1 message: {e:?}"))?;
        let wire = VersionedTransaction {
            signatures: transaction.signatures.clone(),
            message: solana_message_v1::VersionedMessage::V1(message),
        };
        // Signatures, then the prefixed message: SIMD-0385's layout, checked against its limit.
        let size = wire.signatures.len() * v1::SIGNATURE_SIZE + 1 + wire_message_size(&wire);
        if size > V1_TRANSACTION_BYTES_MAX {
            return Err(diagnosed_error!(
                "v1 transaction is {size} bytes, above the {V1_TRANSACTION_BYTES_MAX}-byte limit"
            ));
        }
        Ok(Some(wire))
    }

    /// The legacy message's contents as a v1 message: same header, keys, blockhash and
    /// instructions, with the limits in its config.
    fn v1_message(&self, transaction: &Transaction) -> v1::Message {
        let TransactionVersion::V1 { compute_unit_limit, loaded_accounts_data_size_limit } = *self
        else {
            unreachable!("only a v1 transaction has a v1 message")
        };
        let legacy = &transaction.message;
        let instructions_count = u32::try_from(legacy.instructions.len())
            .expect("a message holds at most 64 instructions");
        let config = v1::TransactionConfig {
            compute_unit_limit: Some(compute_unit_limit.unwrap_or_else(|| {
                DEFAULT_INSTRUCTION_COMPUTE_UNIT_LIMIT
                    .saturating_mul(instructions_count)
                    .min(MAX_COMPUTE_UNIT_LIMIT)
            })),
            loaded_accounts_data_size_limit: Some(
                loaded_accounts_data_size_limit.unwrap_or(MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES),
            ),
            ..v1::TransactionConfig::default()
        };
        v1::Message {
            header: MessageHeader {
                num_required_signatures: legacy.header.num_required_signatures,
                num_readonly_signed_accounts: legacy.header.num_readonly_signed_accounts,
                num_readonly_unsigned_accounts: legacy.header.num_readonly_unsigned_accounts,
            },
            config,
            lifetime_specifier: legacy.recent_blockhash,
            account_keys: legacy.account_keys.clone(),
            instructions: legacy
                .instructions
                .iter()
                .map(|instruction| CompiledInstruction {
                    program_id_index: instruction.program_id_index,
                    accounts: instruction.accounts.clone(),
                    data: instruction.data.clone(),
                })
                .collect(),
        }
    }
}

fn read_u32(values: &ValueStore, key: &str) -> Result<Option<u32>, Diagnostic> {
    let Some(value) = values.get_value(key) else {
        return Ok(None);
    };
    let number = value.as_integer().ok_or_else(|| diagnosed_error!("{key} must be an integer"))?;
    let number = u32::try_from(number)
        .map_err(|_| diagnosed_error!("{key} must fit in a u32, found {number}"))?;
    Ok(Some(number))
}

fn wire_message_size(wire: &VersionedTransaction) -> usize {
    match &wire.message {
        solana_message_v1::VersionedMessage::V1(message) => message.size(),
        _ => unreachable!("v1_wire_transaction builds only v1 messages"),
    }
}

#[cfg(test)]
mod tests {
    use solana_hash::Hash;
    use solana_keypair::Keypair;
    use solana_message::Message;
    use solana_pubkey::Pubkey;
    use solana_signer::Signer;
    use solana_system_interface::instruction::transfer;
    use solana_transaction::Transaction;

    use super::TransactionVersion;

    fn unsigned_transfer(payer: &Keypair) -> Transaction {
        let recipient = Pubkey::new_from_array([1; 32]);
        let mut message =
            Message::new(&[transfer(&payer.pubkey(), &recipient, 1)], Some(&payer.pubkey()));
        message.recent_blockhash = Hash::new_from_array([2; 32]);
        Transaction::new_unsigned(message)
    }

    #[test]
    fn v1_signature_covers_the_v1_message_and_not_the_legacy_one() {
        let payer = Keypair::new();
        let version = TransactionVersion::V1 {
            compute_unit_limit: Some(1_400_000),
            loaded_accounts_data_size_limit: None,
        };
        let mut transaction = unsigned_transfer(&payer);
        version.partial_sign(&mut transaction, &[&payer]).unwrap();

        version.verify(&transaction).unwrap();
        assert!(TransactionVersion::Legacy.verify(&transaction).is_err());
        let wire = version.v1_wire_transaction(&transaction).unwrap().unwrap();
        assert!(wire.verify_with_results().iter().all(|ok| *ok));
    }

    #[test]
    fn v1_refuses_a_keypair_that_is_not_a_signer() {
        let payer = Keypair::new();
        let stranger = Keypair::new();
        let version = TransactionVersion::V1 {
            compute_unit_limit: None,
            loaded_accounts_data_size_limit: None,
        };
        let mut transaction = unsigned_transfer(&payer);
        assert!(version.partial_sign(&mut transaction, &[&stranger]).is_err());
    }

    #[test]
    fn legacy_is_unchanged() {
        let payer = Keypair::new();
        let mut transaction = unsigned_transfer(&payer);
        TransactionVersion::Legacy.partial_sign(&mut transaction, &[&payer]).unwrap();
        TransactionVersion::Legacy.verify(&transaction).unwrap();
        assert!(TransactionVersion::Legacy.v1_wire_transaction(&transaction).unwrap().is_none());
    }
}
