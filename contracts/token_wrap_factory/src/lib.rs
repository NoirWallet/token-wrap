use std::collections::BTreeSet;

use near_plugins::{AccessControlRole, AccessControllable, Upgradable, access_control, access_control_any};
use near_sdk::{
    AccountId, Gas, NearToken, PanicOnDefault, Promise,
    borsh::BorshDeserialize,
    env, is_promise_success,
    json_types::{Base58CryptoHash, U128},
    near,
    serde::{Deserialize, Serialize},
    serde_json::json,
};

const GAS_INITIALIZE: Gas = Gas::from_tgas(25);
const GAS_CALLBACK: Gas = Gas::from_tgas(25);

mod upgrade;

#[derive(AccessControlRole, Serialize, Deserialize, Clone, Copy)]
#[serde(crate = "near_sdk::serde")]
pub enum Role {
    Admin,
    CodeStager,
    CodeDeployer,
    WrapCreator,
}

#[near(contract_state)]
#[derive(PanicOnDefault, Upgradable)]
#[access_control(role_type(Role))]
#[upgradable(access_control_roles(
    code_stagers(Role::Admin, Role::CodeStager),
    code_deployers(Role::Admin, Role::CodeDeployer),
    duration_initializers(Role::Admin),
    duration_update_stagers(Role::Admin),
    duration_update_appliers(Role::Admin),
))]
pub struct Contract {
    latest_wrap_code_hash: Option<Base58CryptoHash>,
    publication_pending: bool,
}

#[near]
impl Contract {
    #[private]
    #[init]
    pub fn new(admin_id: AccountId) -> Self {
        let factory_id = env::current_account_id();
        assert_ne!(admin_id, factory_id, "Factory cannot administer itself");
        let mut contract = Self { latest_wrap_code_hash: None, publication_pending: false };
        contract.acl_init_super_admin(factory_id);
        contract.acl_grant_role(Role::Admin.into(), admin_id.clone());
        contract.acl_transfer_super_admin(admin_id);
        contract
    }

    pub fn get_latest_wrap_code_hash(&self) -> Option<Base58CryptoHash> {
        self.latest_wrap_code_hash
    }

    #[payable]
    #[access_control_any(roles(Role::Admin))]
    pub fn publish_wrap_code(&mut self) -> Promise {
        assert!(!self.publication_pending, "Code publication is pending");
        let wasm = env::input().expect("Pass raw token_wrap WASM bytes");
        assert!(wasm.starts_with(b"\0asm"), "Invalid WASM bytes");
        let cost =
            (wasm.len() as u128).checked_mul(env::storage_byte_cost().as_yoctonear()).and_then(|cost| cost.checked_mul(10)).expect("Publication cost overflow");
        let deposit = env::attached_deposit().as_yoctonear();
        assert!(deposit >= cost, "Insufficient publication deposit");
        let code_hash = Base58CryptoHash::from(env::sha256_array(&wasm));
        self.publication_pending = true;
        Promise::new(env::current_account_id()).deploy_global_contract(wasm).then(
            Self::ext(env::current_account_id()).with_static_gas(GAS_CALLBACK).on_wrap_code_published(
                code_hash,
                env::predecessor_account_id(),
                U128(deposit),
                U128(cost),
            ),
        )
    }

    #[private]
    pub fn on_wrap_code_published(&mut self, code_hash: Base58CryptoHash, payer_id: AccountId, deposit: U128, cost: U128) -> bool {
        self.publication_pending = false;
        let success = is_promise_success();
        if success {
            self.latest_wrap_code_hash = Some(code_hash);
        }
        refund_near(&payer_id, if success { deposit.0 - cost.0 } else { deposit.0 });
        success
    }

    #[payable]
    #[access_control_any(roles(Role::Admin, Role::WrapCreator))]
    pub fn create_wrap(
        &mut self,
        prefix: String,
        underlying_token_id: AccountId,
        wrapped_token_ids: BTreeSet<AccountId>,
        expected_code_hash: Base58CryptoHash,
        owner_id: Option<AccountId>,
        operators: BTreeSet<AccountId>,
    ) -> Promise {
        let code_hash = self.latest_wrap_code_hash.expect("Publish token_wrap code first");
        assert_eq!(code_hash, expected_code_hash, "Wrap code hash changed");
        let deposit = env::attached_deposit().as_yoctonear();
        assert!(!prefix.contains('.'), "Prefix must be a single account label");
        let wrap_id: AccountId = format!("{prefix}.{}", env::current_account_id()).parse().expect("Invalid wrap prefix or account ID too long");
        let payer_id = env::predecessor_account_id();
        let owner_id = owner_id.unwrap_or_else(|| payer_id.clone());
        assert_ne!(owner_id, wrap_id, "Contract cannot own itself");
        assert_ne!(underlying_token_id, wrap_id, "Token cannot be the contract");
        assert!(!wrapped_token_ids.is_empty(), "At least one wrapped token is required");
        for token_id in &wrapped_token_ids {
            assert_ne!(underlying_token_id, *token_id, "Tokens must be distinct");
            assert_ne!(wrap_id, *token_id, "Token cannot be the contract");
        }
        let args = json!({
            "owner_id": owner_id,
            "operators": operators,
            "underlying_token_id": underlying_token_id,
            "wrapped_token_ids": wrapped_token_ids,
        })
        .to_string()
        .into_bytes();
        Promise::new(wrap_id.clone())
            .create_account()
            .transfer(NearToken::from_yoctonear(deposit))
            .use_global_contract(code_hash)
            .function_call("new", args, NearToken::from_yoctonear(0), GAS_INITIALIZE)
            .then(Self::ext(env::current_account_id()).with_static_gas(GAS_CALLBACK).on_wrap_created(wrap_id, payer_id, U128(deposit)))
    }

    #[private]
    pub fn on_wrap_created(&self, wrap_id: AccountId, payer_id: AccountId, deposit: U128) -> Option<AccountId> {
        if !is_promise_success() {
            refund_near(&payer_id, deposit.0);
            return None;
        }
        Some(wrap_id)
    }
}

fn refund_near(receiver_id: &AccountId, amount: u128) {
    if amount > 0 {
        Promise::new(receiver_id.clone()).transfer(NearToken::from_yoctonear(amount)).detach();
    }
}

#[cfg(test)]
mod tests;
