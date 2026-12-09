use crate::*;
use near_sdk::{PromiseError, json_types::Base58CryptoHash, serde_json};

const GAS_GET_CODE_HASH: Gas = Gas::from_tgas(10);
const GAS_HASH_CALLBACK: Gas = Gas::from_tgas(110);
const GAS_VALIDATE_UPGRADE: Gas = Gas::from_tgas(30);
const GAS_UPGRADE_CALLBACK: Gas = Gas::from_tgas(15);
// A 32-byte Base58 hash takes at most 44 characters plus the JSON quotes.
const MAX_CODE_HASH_RESPONSE_BYTES: usize = 64;

#[near]
impl Contract {
    #[payable]
    pub fn upgrade_to_latest(&mut self, expected_code_hash: Base58CryptoHash) -> Promise {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may upgrade");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(!self.has_pending_transfers(), "Finish pending transfers before upgrading");
        self.set_upgrading(true);
        let factory_id = env::current_account_id().get_parent_account_id().expect("Wrap account must be a factory subaccount").to_owned();
        ext_factory::ext(factory_id)
            .with_static_gas(GAS_GET_CODE_HASH)
            .get_latest_wrap_code_hash()
            .then(Self::ext(env::current_account_id()).with_static_gas(GAS_HASH_CALLBACK).on_wrap_code_hash_fetched(expected_code_hash))
    }

    #[private]
    pub fn on_wrap_code_hash_fetched(&mut self, expected_code_hash: Base58CryptoHash) -> PromiseOrValue<bool> {
        let code_hash = env::promise_result_checked(0, MAX_CODE_HASH_RESPONSE_BYTES)
            .ok()
            .and_then(|response| serde_json::from_slice::<Option<Base58CryptoHash>>(&response).ok().flatten());
        if code_hash != Some(expected_code_hash) {
            self.set_upgrading(false);
            return PromiseOrValue::Value(false);
        }
        PromiseOrValue::Promise(
            Promise::new(env::current_account_id())
                .use_global_contract(expected_code_hash)
                .function_call("validate_upgrade", b"{}".to_vec(), NearToken::from_yoctonear(0), GAS_VALIDATE_UPGRADE)
                .then(Self::ext(env::current_account_id()).with_static_gas(GAS_UPGRADE_CALLBACK).on_upgrade_complete()),
        )
    }

    #[private]
    pub fn validate_upgrade(&self) {
        assert!(self.is_upgrading(), "Wrap upgrade was not requested");
        // Check that the new code can read the persisted account IDs.
        self.owner_id();
        self.underlying_token_id();
        assert!(!self.has_pending_transfers(), "Pending transfers during upgrade");
    }

    // The previous WASM schedules this callback before switching code.
    // Preserve its export and signature across versions so it can clear the upgrade lock.
    #[private]
    pub fn on_upgrade_complete(&mut self, #[callback_result] result: Result<(), PromiseError>) -> bool {
        self.set_upgrading(false);
        result.is_ok()
    }

    pub fn get_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }
}
