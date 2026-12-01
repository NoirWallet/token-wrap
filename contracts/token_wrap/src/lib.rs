use std::collections::{BTreeMap, BTreeSet};

use near_contract_standards::fungible_token::{
    core::ext_ft_core,
    metadata::{FungibleTokenMetadata, ext_ft_metadata},
};
use near_sdk::{
    AccountId, Gas, NearToken, PanicOnDefault, Promise, PromiseError, PromiseOrValue, assert_one_yocto,
    borsh::{BorshDeserialize, BorshSerialize},
    env, ext_contract, is_promise_success,
    json_types::U128,
    near,
    serde_with::DisplayFromStr,
};

const GAS_FT_TRANSFER: Gas = Gas::from_tgas(30);
const GAS_CALLBACK: Gas = Gas::from_tgas(30);
const GAS_FT_METADATA: Gas = Gas::from_tgas(20);
const OWNER_KEY: &[u8] = b"owner_id";
const UNDERLYING_TOKEN_KEY: &[u8] = b"underlying_token_id";
const WRAPPED_TOKENS_KEY: &[u8] = b"wrapped_token_ids";
const TOKEN_DECIMALS_KEY: &[u8] = b"token_decimals";
const UNDERLYING_ACCOUNTING_KEY: &[u8] = b"underlying_accounting";
const WRAPPED_ACCOUNTING_PREFIX: &[u8] = b"wrapped_accounting:";
const UPGRADING_KEY: &[u8] = b"upgrading";
const PAUSED_KEY: &[u8] = b"paused";
const OPERATORS_KEY: &[u8] = b"operators";

mod upgrade;

#[ext_contract(ext_factory)]
#[allow(dead_code)]
trait Factory {
    fn get_latest_wrap_code_hash(&self) -> Option<near_sdk::json_types::Base58CryptoHash>;
}

#[near(serializers = [json])]
#[serde(tag = "type", rename_all = "snake_case")]
enum FtMessage {
    Deposit,
    Wrap { wrapped_token_id: AccountId },
    Unwrap,
}

#[near(serializers = [borsh, json])]
#[derive(Default)]
pub struct TokenAccounting {
    #[serde_as(as = "DisplayFromStr")]
    pub available: u128,
    #[serde_as(as = "DisplayFromStr")]
    pub pending_in: u128,
    #[serde_as(as = "DisplayFromStr")]
    pub pending_out: u128,
}

impl TokenAccounting {
    fn can_accept(&self, amount: u128) -> bool {
        self.available.checked_add(self.pending_in).and_then(|total| total.checked_add(self.pending_out)).and_then(|total| total.checked_add(amount)).is_some()
    }

    fn reserve_out(&mut self, amount: u128) {
        self.available -= amount;
        self.pending_out += amount;
    }

    fn is_settled(&self) -> bool {
        self.pending_in == 0 && self.pending_out == 0
    }

    fn is_empty(&self) -> bool {
        self.available == 0 && self.is_settled()
    }
}

#[near(serializers = [json])]
pub struct StateView {
    pub owner_id: AccountId,
    pub operators: Vec<AccountId>,
    pub underlying_token_id: AccountId,
    pub underlying: TokenAccounting,
    pub wrapped: BTreeMap<AccountId, TokenAccounting>,
    pub token_decimals: BTreeMap<AccountId, u8>,
    pub upgrading: bool,
    pub paused: bool,
}

#[near(contract_state)]
#[derive(PanicOnDefault)]
pub struct Contract {}

#[near]
impl Contract {
    #[init]
    pub fn new(owner_id: AccountId, underlying_token_id: AccountId, wrapped_token_ids: BTreeSet<AccountId>, operators: BTreeSet<AccountId>) -> Self {
        let contract_id = env::current_account_id();
        let factory_id = contract_id.get_parent_account_id().expect("Wrap account must be a factory subaccount");
        assert_eq!(env::predecessor_account_id(), factory_id, "Only factory may initialize a wrap");
        storage_write(OWNER_KEY, &owner_id);
        storage_write(OPERATORS_KEY, &operators);
        storage_write(UNDERLYING_TOKEN_KEY, &underlying_token_id);
        for token_id in &wrapped_token_ids {
            storage_write(&wrapped_accounting_key(token_id), &TokenAccounting::default());
        }
        storage_write(WRAPPED_TOKENS_KEY, &wrapped_token_ids);
        storage_write(UNDERLYING_ACCOUNTING_KEY, &TokenAccounting::default());
        storage_write(UPGRADING_KEY, &false);
        storage_write(PAUSED_KEY, &false);
        Self {}
    }

    pub fn get_state(&self) -> StateView {
        StateView {
            owner_id: self.owner_id(),
            operators: self.operators().into_iter().collect(),
            underlying_token_id: self.underlying_token_id(),
            underlying: self.accounting(&self.underlying_token_id()),
            wrapped: self
                .wrapped_token_ids()
                .into_iter()
                .map(|token_id| {
                    let accounting = self.accounting(&token_id);
                    (token_id, accounting)
                })
                .collect(),
            token_decimals: self.token_decimals(),
            upgrading: self.is_upgrading(),
            paused: self.is_paused(),
        }
    }

    #[payable]
    pub fn transfer_ownership(&mut self, new_owner_id: AccountId) {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may transfer ownership");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert_ne!(new_owner_id, env::current_account_id(), "Contract cannot own itself");
        storage_write(OWNER_KEY, &new_owner_id);
    }

    #[payable]
    pub fn set_paused(&mut self, paused: bool) {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may change pause status");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        storage_write(PAUSED_KEY, &paused);
    }

    #[payable]
    pub fn set_operator(&mut self, operator_id: AccountId, enabled: bool) -> bool {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may manage operators");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        let mut operators = self.operators();
        let changed = if enabled { operators.insert(operator_id) } else { operators.remove(&operator_id) };
        if changed {
            storage_write(OPERATORS_KEY, &operators);
        }
        changed
    }

    #[payable]
    pub fn set_wrapped_token(&mut self, token_id: AccountId, enabled: bool) -> bool {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may manage wrapped tokens");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert_ne!(token_id, self.underlying_token_id(), "Wrapped token cannot be the underlying token");
        assert_ne!(token_id, env::current_account_id(), "Token cannot be the contract");
        let mut wrapped_token_ids = self.wrapped_token_ids();
        if enabled {
            if !wrapped_token_ids.insert(token_id.clone()) {
                return false;
            }
            storage_write(&wrapped_accounting_key(&token_id), &TokenAccounting::default());
        } else {
            if !wrapped_token_ids.remove(&token_id) {
                return false;
            }
            assert!(self.accounting(&token_id).is_empty(), "Withdraw and settle wrapped token before removal");
            env::storage_remove(&wrapped_accounting_key(&token_id));
            let mut decimals = self.token_decimals();
            if decimals.remove(&token_id).is_some() {
                storage_write(TOKEN_DECIMALS_KEY, &decimals);
            }
        }
        storage_write(WRAPPED_TOKENS_KEY, &wrapped_token_ids);
        true
    }

    #[payable]
    pub fn sync_token_decimals(&mut self, token_id: AccountId) -> PromiseOrValue<u8> {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may sync token decimals");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(self.is_token_configured(&token_id), "Token is not configured: {token_id}");
        if let Some(decimals) = self.token_decimals().get(&token_id) {
            return PromiseOrValue::Value(*decimals);
        }
        PromiseOrValue::Promise(
            ext_ft_metadata::ext(token_id.clone())
                .with_static_gas(GAS_FT_METADATA)
                .ft_metadata()
                .then(Self::ext(env::current_account_id()).with_static_gas(GAS_CALLBACK).on_token_decimals_synced(token_id)),
        )
    }

    #[private]
    pub fn on_token_decimals_synced(&mut self, token_id: AccountId, #[callback_result] metadata: Result<FungibleTokenMetadata, PromiseError>) -> u8 {
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(self.is_token_configured(&token_id), "Token is not configured: {token_id}");
        let mut decimals = self.token_decimals();
        if let Some(decimals) = decimals.get(&token_id) {
            return *decimals;
        }
        let metadata = metadata.unwrap_or_else(|_| panic!("Failed to read FT metadata for {token_id}"));
        decimals.insert(token_id, metadata.decimals);
        storage_write(TOKEN_DECIMALS_KEY, &decimals);
        metadata.decimals
    }

    // Call through the configured token's ft_transfer_call. A deposit funds
    // shared liquidity; a swap exchanges at 1:1.
    pub fn ft_on_transfer(&mut self, sender_id: AccountId, amount: U128, msg: String) -> PromiseOrValue<U128> {
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(!self.is_paused(), "Wrap is paused");
        let input_token_id = env::predecessor_account_id();
        let underlying_token_id = self.underlying_token_id();
        let input_is_underlying = input_token_id == underlying_token_id;
        assert!(input_is_underlying || self.wrapped_token_ids().contains(&input_token_id), "Input token is not configured");
        let mut input = self.accounting(&input_token_id);
        assert!(amount.0 > 0, "Amount must be positive");
        assert!(input.can_accept(amount.0), "Input token accounting overflow");
        let message = near_sdk::serde_json::from_str::<FtMessage>(&msg).unwrap_or_else(|error| panic!("Invalid transfer message: {error}"));
        let output_token_id = match message {
            FtMessage::Deposit => {
                input.available += amount.0;
                self.write_accounting(&input_token_id, &input);
                return PromiseOrValue::Value(U128(0));
            }
            FtMessage::Wrap { wrapped_token_id } if input_is_underlying => {
                assert!(self.wrapped_token_ids().contains(&wrapped_token_id), "Wrapped token is not configured");
                wrapped_token_id
            }
            FtMessage::Unwrap if !input_is_underlying => underlying_token_id,
            FtMessage::Wrap { .. } => panic!("Wrap requires the underlying token as input"),
            FtMessage::Unwrap => panic!("Unwrap requires a wrapped token as input"),
        };
        let decimals = self.token_decimals();
        let input_decimals = *decimals.get(&input_token_id).unwrap_or_else(|| panic!("Token decimals are not synced: {input_token_id}"));
        let output_decimals = *decimals.get(&output_token_id).unwrap_or_else(|| panic!("Token decimals are not synced: {output_token_id}"));
        let output_amount = U128(convert_amount(amount.0, input_decimals, output_decimals));
        let mut output = self.accounting(&output_token_id);
        assert!(output.available >= output_amount.0, "Insufficient output token liquidity");

        input.pending_in += amount.0;
        output.reserve_out(output_amount.0);
        self.write_accounting(&input_token_id, &input);
        self.write_accounting(&output_token_id, &output);
        PromiseOrValue::Promise(
            ext_ft_core::ext(output_token_id.clone())
                .with_attached_deposit(NearToken::from_yoctonear(1))
                .with_static_gas(GAS_FT_TRANSFER)
                .ft_transfer(sender_id, output_amount, None)
                .then(Self::ext(env::current_account_id()).with_static_gas(GAS_CALLBACK).on_swap_complete(
                    input_token_id,
                    output_token_id,
                    amount,
                    output_amount,
                )),
        )
    }

    #[private]
    pub fn on_swap_complete(&mut self, input_token_id: AccountId, output_token_id: AccountId, input_amount: U128, output_amount: U128) -> U128 {
        let input_key = self.accounting_key(&input_token_id);
        let output_key = self.accounting_key(&output_token_id);
        let mut input: TokenAccounting = storage_read(&input_key);
        let mut output: TokenAccounting = storage_read(&output_key);
        input.pending_in -= input_amount.0;
        output.pending_out -= output_amount.0;
        let unused = if is_promise_success() {
            input.available += input_amount.0;
            U128(0)
        } else {
            output.available += output_amount.0;
            input_amount
        };
        storage_write(&input_key, &input);
        storage_write(&output_key, &output);
        unused
    }

    #[payable]
    pub fn withdraw(&mut self, token_id: AccountId, receiver_id: AccountId, amount: U128) -> Promise {
        assert_one_yocto();
        let caller_id = env::predecessor_account_id();
        assert!(caller_id == self.owner_id() || self.operators().contains(&caller_id), "Only owner or operator may withdraw");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(amount.0 > 0, "Amount must be positive");
        let mut accounting = self.accounting(&token_id);
        assert!(accounting.available >= amount.0, "Insufficient available liquidity");
        accounting.reserve_out(amount.0);
        self.write_accounting(&token_id, &accounting);
        ext_ft_core::ext(token_id.clone())
            .with_attached_deposit(NearToken::from_yoctonear(1))
            .with_static_gas(GAS_FT_TRANSFER)
            .ft_transfer(receiver_id, amount, None)
            .then(Self::ext(env::current_account_id()).with_static_gas(GAS_CALLBACK).on_withdraw_complete(token_id, amount))
    }

    #[private]
    pub fn on_withdraw_complete(&mut self, token_id: AccountId, amount: U128) -> bool {
        let key = self.accounting_key(&token_id);
        let mut accounting: TokenAccounting = storage_read(&key);
        accounting.pending_out -= amount.0;
        let success = is_promise_success();
        if !success {
            accounting.available += amount.0;
        }
        storage_write(&key, &accounting);
        success
    }
}

impl Contract {
    // Private callbacks use keys reserved by the initiating call. Removal waits for settlement.
    fn accounting_key(&self, token_id: &AccountId) -> Vec<u8> {
        if token_id == &self.underlying_token_id() { UNDERLYING_ACCOUNTING_KEY.to_vec() } else { wrapped_accounting_key(token_id) }
    }

    fn owner_id(&self) -> AccountId {
        storage_read(OWNER_KEY)
    }

    fn operators(&self) -> BTreeSet<AccountId> {
        storage_read(OPERATORS_KEY)
    }

    fn underlying_token_id(&self) -> AccountId {
        storage_read(UNDERLYING_TOKEN_KEY)
    }

    fn wrapped_token_ids(&self) -> BTreeSet<AccountId> {
        storage_read(WRAPPED_TOKENS_KEY)
    }

    fn is_token_configured(&self, token_id: &AccountId) -> bool {
        token_id == &self.underlying_token_id() || self.wrapped_token_ids().contains(token_id)
    }

    fn token_decimals(&self) -> BTreeMap<AccountId, u8> {
        storage_read_optional(TOKEN_DECIMALS_KEY).unwrap_or_default()
    }

    fn accounting(&self, token_id: &AccountId) -> TokenAccounting {
        if token_id == &self.underlying_token_id() {
            storage_read(UNDERLYING_ACCOUNTING_KEY)
        } else if self.wrapped_token_ids().contains(token_id) {
            storage_read(&wrapped_accounting_key(token_id))
        } else {
            env::panic_str("Token is not configured")
        }
    }

    fn write_accounting(&self, token_id: &AccountId, accounting: &TokenAccounting) {
        if token_id == &self.underlying_token_id() {
            storage_write(UNDERLYING_ACCOUNTING_KEY, accounting);
        } else if self.wrapped_token_ids().contains(token_id) {
            storage_write(&wrapped_accounting_key(token_id), accounting);
        } else {
            env::panic_str("Token is not configured")
        }
    }

    fn is_upgrading(&self) -> bool {
        storage_read(UPGRADING_KEY)
    }

    fn is_paused(&self) -> bool {
        storage_read(PAUSED_KEY)
    }

    fn set_upgrading(&self, upgrading: bool) {
        storage_write(UPGRADING_KEY, &upgrading);
    }

    fn has_pending_transfers(&self) -> bool {
        !self.accounting(&self.underlying_token_id()).is_settled() || self.wrapped_token_ids().iter().any(|token_id| !self.accounting(token_id).is_settled())
    }
}

fn convert_amount(amount: u128, input_decimals: u8, output_decimals: u8) -> u128 {
    let factor = 10u128.checked_pow(u32::from(input_decimals.abs_diff(output_decimals))).expect("Token decimal difference exceeds 38");
    if output_decimals >= input_decimals {
        amount.checked_mul(factor).expect("Converted amount exceeds u128")
    } else {
        assert_eq!(amount % factor, 0, "Input amount must be a multiple of {factor} for this exchange");
        amount / factor
    }
}

fn wrapped_accounting_key(token_id: &AccountId) -> Vec<u8> {
    [WRAPPED_ACCOUNTING_PREFIX, token_id.as_bytes()].concat()
}

fn storage_read<T: BorshDeserialize>(key: &[u8]) -> T {
    storage_read_optional(key).unwrap_or_else(|| env::panic_str("Wrap state is missing"))
}

fn storage_read_optional<T: BorshDeserialize>(key: &[u8]) -> Option<T> {
    env::storage_read(key).map(|bytes| T::try_from_slice(&bytes).unwrap_or_else(|_| env::panic_str("Wrap state is invalid")))
}

fn storage_write<T: BorshSerialize>(key: &[u8], value: &T) {
    let bytes = near_sdk::borsh::to_vec(value).unwrap_or_else(|_| env::panic_str("Wrap state serialization failed"));
    env::storage_write(key, &bytes);
}

#[cfg(test)]
mod tests;
