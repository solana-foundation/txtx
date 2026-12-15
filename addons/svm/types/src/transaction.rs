//! JSON encoding of the transactions stored in SVM addon values.
//!
//! Transactions with a v0 or v1 message are encoded as a [VersionedTransaction].
//! Transactions with a legacy message are encoded as a legacy [Transaction], the
//! format earlier txtx versions and the supervisor UI read and write.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use solana_transaction::{versioned::VersionedTransaction, Transaction};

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
