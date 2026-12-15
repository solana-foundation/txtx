//! Construction of the transactions txtx builds for SVM networks.
//!
//! Every transaction txtx creates uses the v1 format (SIMD-0385).

use solana_hash::Hash;
use solana_instruction::Instruction;
use solana_message::{v1, VersionedMessage};
use solana_pubkey::Pubkey;
use solana_signature::Signature;
use solana_transaction::versioned::VersionedTransaction;
use txtx_addon_kit::types::diagnostics::Diagnostic;

/// Compute units the runtime grants each instruction of a legacy or v0 transaction
/// that does not request a limit.
const DEFAULT_COMPUTE_UNITS_PER_INSTRUCTION: u32 = 200_000;
/// The largest compute unit limit a transaction can request.
const MAX_COMPUTE_UNIT_LIMIT: u32 = 1_400_000;
/// The largest loaded-accounts-data limit a transaction can request (64 MiB).
const MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES: u32 = 64 * 1024 * 1024;

/// Returns the resource limits for a v1 message carrying `instruction_count` instructions.
///
/// v1 transactions get no implicit limits: an unset compute unit or loaded-accounts-data
/// limit budgets zero. These limits match what the runtime grants a legacy transaction
/// that requests none: 200,000 compute units per instruction, capped at 1,400,000, and
/// 64 MiB of loaded account data. No priority fee is set.
pub fn default_v1_config(instruction_count: usize) -> v1::TransactionConfig {
    let instruction_count = u32::try_from(instruction_count).unwrap_or(u32::MAX);
    let compute_unit_limit = DEFAULT_COMPUTE_UNITS_PER_INSTRUCTION
        .saturating_mul(instruction_count)
        .min(MAX_COMPUTE_UNIT_LIMIT);
    v1::TransactionConfig::empty()
        .with_compute_unit_limit(compute_unit_limit)
        .with_loaded_accounts_data_size_limit(MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES)
}

/// Compiles `instructions` into a v1 message with the limits from [default_v1_config].
///
/// `payer` pays the transaction fee. When it is `None`, the first writable signer
/// referenced by `instructions` pays, which is how legacy messages pick a payer.
/// Returns an error if no payer can be determined or the instructions cannot be
/// compiled into a v1 message (for example, more than 64 distinct accounts).
pub fn compile_v1_message(
    instructions: &[Instruction],
    payer: Option<&Pubkey>,
    blockhash: Hash,
) -> Result<VersionedMessage, Diagnostic> {
    let payer = match payer {
        Some(payer) => *payer,
        None => first_writable_signer(instructions).ok_or_else(|| {
            diagnosed_error!(
                "failed to build transaction: no writable signer found to pay the transaction fee"
            )
        })?,
    };
    let message = v1::Message::try_compile_with_config(
        &payer,
        instructions,
        blockhash,
        default_v1_config(instructions.len()),
    )
    .map_err(|e| diagnosed_error!("failed to compile v1 transaction message: {e}"))?;
    Ok(VersionedMessage::V1(message))
}

/// Builds an unsigned v1 transaction from `instructions`.
///
/// See [compile_v1_message] for how `payer` is chosen and when this fails.
pub fn new_unsigned_v1_transaction(
    instructions: &[Instruction],
    payer: Option<&Pubkey>,
    blockhash: Hash,
) -> Result<VersionedTransaction, Diagnostic> {
    Ok(VersionedTransaction::new_unsigned(compile_v1_message(instructions, payer, blockhash)?))
}

/// Returns the serialized size in bytes of a transaction carrying `message` and one
/// signature per required signer.
pub fn serialized_transaction_size(message: &VersionedMessage) -> usize {
    let signatures_size = usize::from(message.header().num_required_signatures)
        .saturating_mul(std::mem::size_of::<Signature>());
    match message {
        // v1 stores signatures as a fixed array sized by the header.
        VersionedMessage::V1(message) => {
            message.size().saturating_add(1).saturating_add(signatures_size)
        }
        // Legacy and v0 prefix signatures with a short-vec length.
        _ => message
            .serialize()
            .len()
            .saturating_add(short_vec_len_size(usize::from(
                message.header().num_required_signatures,
            )))
            .saturating_add(signatures_size),
    }
}

/// Returns the largest serialized size, in bytes, the network accepts for a
/// transaction with `message`'s version.
pub fn max_transaction_size(message: &VersionedMessage) -> usize {
    match message {
        VersionedMessage::V1(_) => v1::MAX_TRANSACTION_SIZE,
        _ => solana_packet::PACKET_DATA_SIZE,
    }
}

fn first_writable_signer(instructions: &[Instruction]) -> Option<Pubkey> {
    instructions
        .iter()
        .flat_map(|ix| ix.accounts.iter())
        .find(|meta| meta.is_signer && meta.is_writable)
        .map(|meta| meta.pubkey)
}

fn short_vec_len_size(len: usize) -> usize {
    match len {
        0..=0x7f => 1,
        0x80..=0x3fff => 2,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use solana_instruction::AccountMeta;
    use solana_keypair::Keypair;
    use solana_signer::Signer;
    use solana_system_interface::instruction::transfer;
    use solana_transaction::Transaction;
    use txtx_addon_kit::hex;
    use txtx_addon_network_svm_types::transaction::{
        from_bytes, from_json_slice, to_json_vec, to_wire_bytes,
    };

    use super::*;

    #[test]
    fn v1_transaction_budgets_legacy_default_limits() {
        let payer = Keypair::new();
        let recipient = Pubkey::new_unique();
        let transaction = new_unsigned_v1_transaction(
            &[transfer(&payer.pubkey(), &recipient, 1), transfer(&payer.pubkey(), &recipient, 2)],
            None,
            Hash::new_unique(),
        )
        .unwrap();

        let VersionedMessage::V1(message) = &transaction.message else {
            panic!("expected a v1 message");
        };
        assert_eq!(message.config.compute_unit_limit, Some(400_000));
        assert_eq!(
            message.config.loaded_accounts_data_size_limit,
            Some(MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES)
        );
        assert_eq!(message.account_keys[0], payer.pubkey());
    }

    #[test]
    fn fee_payer_defaults_to_first_writable_signer() {
        let readonly_signer = Pubkey::new_unique();
        let writable_signer = Pubkey::new_unique();
        let program_id = Pubkey::new_unique();
        let instruction = Instruction::new_with_bytes(
            program_id,
            &[],
            vec![
                AccountMeta::new_readonly(readonly_signer, true),
                AccountMeta::new(writable_signer, true),
            ],
        );

        let message = compile_v1_message(&[instruction], None, Hash::new_unique()).unwrap();

        assert_eq!(message.static_account_keys()[0], writable_signer);
    }

    #[test]
    fn decodes_legacy_and_v1_transaction_json() {
        let payer = Keypair::new();
        let recipient = Pubkey::new_unique();
        let blockhash = Hash::new_unique();
        let instruction = transfer(&payer.pubkey(), &recipient, 1);

        let legacy = Transaction::new_signed_with_payer(
            &[instruction.clone()],
            Some(&payer.pubkey()),
            &[&payer],
            blockhash,
        );
        let decoded = from_json_slice(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(decoded, VersionedTransaction::from(legacy.clone()));
        assert_eq!(to_json_vec(&decoded).unwrap(), serde_json::to_vec(&legacy).unwrap());

        let mut v1 = new_unsigned_v1_transaction(&[instruction], None, blockhash).unwrap();
        v1.try_partial_sign(&[&payer], blockhash).unwrap();
        let decoded = from_json_slice(&to_json_vec(&v1).unwrap()).unwrap();
        assert_eq!(decoded, v1);
        decoded.verify_and_hash_message().unwrap();
    }

    #[test]
    fn transaction_values_round_trip_through_the_wire_format() {
        let payer = Keypair::new();
        let blockhash = Hash::new_unique();
        let instruction = transfer(&payer.pubkey(), &Pubkey::new_unique(), 1);

        let legacy: VersionedTransaction = Transaction::new_signed_with_payer(
            &[instruction.clone()],
            Some(&payer.pubkey()),
            &[&payer],
            blockhash,
        )
        .into();
        let mut v1 = new_unsigned_v1_transaction(&[instruction], None, blockhash).unwrap();
        v1.try_partial_sign(&[&payer], blockhash).unwrap();

        for transaction in [legacy, v1] {
            let wire_bytes = to_wire_bytes(&transaction).unwrap();
            assert_eq!(wire_bytes, wincode::serialize(&transaction).unwrap());
            assert_eq!(from_bytes(&wire_bytes).unwrap(), transaction);
            // Values written by earlier txtx versions hold JSON.
            let json = to_json_vec(&transaction).unwrap();
            assert_eq!(from_bytes(&json).unwrap(), transaction);
            // Hand-written JSON inputs may start with whitespace.
            assert_eq!(from_bytes(&[b" \n\t", json.as_slice()].concat()).unwrap(), transaction);
        }

        // Input that is neither encoding reports the wire-format error.
        assert_eq!(
            from_bytes(b"not a transaction").unwrap_err(),
            wincode::deserialize::<VersionedTransaction>(b"not a transaction")
                .unwrap_err()
                .to_string()
        );
    }

    /// The supervisor UI decodes this same transaction in its codec tests
    /// (`src/components/runbook/addons/svm/codec.test.ts` in txtx-supervisor-ui), so a
    /// change to these bytes is a change to the format the UI has to read.
    #[test]
    fn v1_wire_format_matches_supervisor_ui_fixture() {
        const UNSIGNED_V1_TRANSFER: &str = "810100010c00000003030303030303030303030303030303030303030303030303030303030303030103ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c02020202020202020202020202020202020202020202020202020202020202020000000000000000000000000000000000000000000000000000000000000000400d03000000000402020c00000102000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

        let payer = Keypair::new_from_array([7; 32]);
        let transaction = new_unsigned_v1_transaction(
            &[transfer(&payer.pubkey(), &Pubkey::new_from_array([2; 32]), 1)],
            None,
            Hash::new_from_array([3; 32]),
        )
        .unwrap();

        assert_eq!(hex::encode(to_wire_bytes(&transaction).unwrap()), UNSIGNED_V1_TRANSFER);
    }

    #[test]
    fn serialized_size_matches_wire_encoding() {
        let payer = Keypair::new();
        let blockhash = Hash::new_unique();
        let instruction = transfer(&payer.pubkey(), &Pubkey::new_unique(), 1);

        let v1 = VersionedTransaction::try_new(
            compile_v1_message(&[instruction.clone()], None, blockhash).unwrap(),
            &[&payer],
        )
        .unwrap();
        assert_eq!(
            serialized_transaction_size(&v1.message),
            wincode::serialize(&v1).unwrap().len()
        );

        let legacy: VersionedTransaction = Transaction::new_signed_with_payer(
            &[instruction],
            Some(&payer.pubkey()),
            &[&payer],
            blockhash,
        )
        .into();
        assert_eq!(
            serialized_transaction_size(&legacy.message),
            wincode::serialize(&legacy).unwrap().len()
        );
    }
}
