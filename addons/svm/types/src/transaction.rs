//! Encodings of the transactions stored in SVM addon values.
//!
//! Transaction values hold the transaction's wire format: the bytes the network
//! accepts and that wallets sign. It is the same for legacy, v0, and v1 transactions.
//!
//! Earlier txtx versions stored transactions as JSON, which is still accepted when
//! decoding. In JSON, transactions with a v0 or v1 message are encoded as a
//! [VersionedTransaction], and transactions with a legacy message as a legacy
//! [Transaction].

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use solana_transaction::{versioned::VersionedTransaction, Transaction};

/// Encodes `transaction` in its wire format.
pub fn to_wire_bytes(transaction: &VersionedTransaction) -> Result<Vec<u8>, String> {
    wincode::serialize(transaction).map_err(|e| e.to_string())
}

/// Decodes a transaction from its wire format or from the JSON encoding of
/// [to_json_vec]. JSON may be preceded by whitespace.
pub fn from_bytes(bytes: &[u8]) -> Result<VersionedTransaction, String> {
    let looks_like_json = bytes.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'{');
    if looks_like_json {
        match from_json_slice(bytes) {
            Ok(transaction) => return Ok(transaction),
            // No wire-format transaction starts with `{`: legacy and v0 transactions
            // start with their signature count, which a 1232 byte transaction keeps
            // far below 0x7b, and v1 transactions start with the version byte 0x81.
            Err(e) if bytes.first() == Some(&b'{') => return Err(e),
            // Tabs and newlines are also valid signature counts, so input that starts
            // with whitespace and is not JSON may still be a wire-format transaction.
            Err(_) => {}
        }
    }
    wincode::deserialize(bytes).map_err(|e| e.to_string())
}

/// Encodes `transaction` as JSON.
pub fn to_json_vec(transaction: &VersionedTransaction) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&AnyTransactionRef::from(transaction)).map_err(|e| e.to_string())
}

/// Decodes a transaction from JSON written by [to_json_vec] or from a legacy
/// [Transaction] encoding.
pub fn from_json_slice(bytes: &[u8]) -> Result<VersionedTransaction, String> {
    serde_json::from_slice::<AnyTransaction>(bytes)
        .map(VersionedTransaction::from)
        .map_err(|e| e.to_string())
}

/// Serde `serialize_with` helper for optional transaction fields, using the
/// encoding of [to_json_vec].
pub fn serialize_optional<S>(
    transaction: &Option<VersionedTransaction>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    transaction.as_ref().map(AnyTransactionRef::from).serialize(serializer)
}

/// Serde `deserialize_with` helper for optional transaction fields, accepting the
/// encodings of [from_json_slice].
pub fn deserialize_optional<'de, D>(
    deserializer: D,
) -> Result<Option<VersionedTransaction>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<AnyTransaction>::deserialize(deserializer)?.map(VersionedTransaction::from))
}

#[derive(Serialize)]
#[serde(untagged)]
enum AnyTransactionRef<'a> {
    Versioned(&'a VersionedTransaction),
    Legacy(Transaction),
}

impl<'a> From<&'a VersionedTransaction> for AnyTransactionRef<'a> {
    fn from(transaction: &'a VersionedTransaction) -> Self {
        // serde_json cannot read back a legacy message in the versioned encoding.
        match transaction.clone().into_legacy_transaction() {
            Some(legacy) => AnyTransactionRef::Legacy(legacy),
            None => AnyTransactionRef::Versioned(transaction),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AnyTransaction {
    Versioned(VersionedTransaction),
    Legacy(Transaction),
}

impl From<AnyTransaction> for VersionedTransaction {
    fn from(transaction: AnyTransaction) -> Self {
        match transaction {
            AnyTransaction::Versioned(transaction) => transaction,
            AnyTransaction::Legacy(transaction) => transaction.into(),
        }
    }
}
