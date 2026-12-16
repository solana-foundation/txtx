use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use solana_client::rpc_client::RpcClient;
use solana_commitment_config::CommitmentConfig;

static RPC_CLIENTS: LazyLock<Mutex<HashMap<(String, CommitmentConfig), Arc<RpcClient>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Returns the blocking RPC client for `rpc_api_url` at the default commitment level.
///
/// Every call with the same URL returns the same client for the lifetime of the process.
pub fn shared_rpc_client(rpc_api_url: impl ToString) -> Arc<RpcClient> {
    shared_rpc_client_with_commitment(rpc_api_url, CommitmentConfig::default())
}

/// Returns the blocking RPC client for `rpc_api_url` at the given commitment level.
///
/// Every call with the same URL and commitment level returns the same client for the lifetime
/// of the process.
pub fn shared_rpc_client_with_commitment(
    rpc_api_url: impl ToString,
    commitment_config: CommitmentConfig,
) -> Arc<RpcClient> {
    let rpc_api_url = rpc_api_url.to_string();
    // A poisoned lock still holds a usable map: entries are only ever inserted whole.
    let mut clients = RPC_CLIENTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    clients
        .entry((rpc_api_url.clone(), commitment_config))
        // Building a client loads the TLS trust store, which costs tens of milliseconds on
        // some platforms; a deployment that built one per transaction spent most of its time there.
        .or_insert_with(|| Arc::new(RpcClient::new_with_commitment(rpc_api_url, commitment_config)))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_a_client_per_url_and_commitment() {
        let url = "http://127.0.0.1:18899";
        let finalized = shared_rpc_client(url);

        assert!(Arc::ptr_eq(&finalized, &shared_rpc_client(url.to_string())));
        assert!(Arc::ptr_eq(
            &finalized,
            &shared_rpc_client_with_commitment(url, CommitmentConfig::finalized())
        ));

        let confirmed = shared_rpc_client_with_commitment(url, CommitmentConfig::confirmed());
        assert!(!Arc::ptr_eq(&finalized, &confirmed));
        assert_eq!(confirmed.commitment(), CommitmentConfig::confirmed());
        assert!(!Arc::ptr_eq(&finalized, &shared_rpc_client("http://127.0.0.1:18900")));
    }
}
