use super::*;
use near_contract_standards::fungible_token::{FungibleToken, metadata::FT_METADATA_SPEC};
use near_sdk::{
    PromiseResult,
    json_types::Base58CryptoHash,
    mock::MockAction,
    serde_json,
    test_utils::{VMContextBuilder, get_created_receipts},
    testing_env,
};

fn id(value: &str) -> AccountId {
    value.parse().unwrap()
}

fn context(predecessor: &str, deposit: u128, results: Vec<PromiseResult>) {
    let mut builder = VMContextBuilder::new();
    builder
        .current_account_id(id("wrap.factory.testnet"))
        .predecessor_account_id(id(predecessor))
        .signer_account_id(id(predecessor))
        .attached_deposit(NearToken::from_yoctonear(deposit))
        .account_balance(NearToken::from_near(10))
        .prepaid_gas(Gas::from_tgas(300));
    testing_env!(builder.build(), near_sdk::test_vm_config(), near_sdk::RuntimeFeesConfig::test(), Default::default(), results);
}

fn unsynced_contract() -> Contract {
    context("factory.testnet", 0, vec![]);
    Contract::new(id("owner.testnet"), id("underlying.testnet"), BTreeSet::from([id("wrapped.testnet")]), BTreeSet::new())
}

fn contract() -> Contract {
    let contract = unsynced_contract();
    storage_write(TOKEN_DECIMALS_KEY, &BTreeMap::from([(id("underlying.testnet"), 6u8), (id("wrapped.testnet"), 6u8)]));
    contract
}

fn contract_with_two_wrapped_tokens() -> Contract {
    context("factory.testnet", 0, vec![]);
    let contract =
        Contract::new(id("owner.testnet"), id("underlying.testnet"), BTreeSet::from([id("wrapped.testnet"), id("wrapped2.testnet")]), BTreeSet::new());
    storage_write(TOKEN_DECIMALS_KEY, &BTreeMap::from([(id("underlying.testnet"), 6u8), (id("wrapped.testnet"), 6u8), (id("wrapped2.testnet"), 6u8)]));
    contract
}

#[test]
fn factory_can_initialize_for_a_distinct_owner() {
    context("factory.testnet", 0, vec![]);
    let operators: BTreeSet<AccountId> =
        near_sdk::serde_json::from_value(near_sdk::serde_json::json!(["operator.testnet", "operator.testnet", "assistant.testnet"])).unwrap();
    let contract = Contract::new(id("owner.testnet"), id("underlying.testnet"), BTreeSet::from([id("wrapped.testnet"), id("wrapped2.testnet")]), operators);
    let state = near_sdk::serde_json::to_value(contract.get_state()).unwrap();
    assert_eq!(state["owner_id"], "owner.testnet");
    assert_eq!(state["operators"], near_sdk::serde_json::json!(["assistant.testnet", "operator.testnet"]));
    assert_eq!(state["underlying_token_id"], "underlying.testnet");
    assert_eq!(state["underlying"]["available"], "0");
    assert_eq!(state["wrapped"]["wrapped.testnet"]["available"], "0");
    assert_eq!(state["wrapped"]["wrapped2.testnet"]["available"], "0");
    assert_eq!(state["swap_ratios"]["wrapped.testnet"], serde_json::json!({"underlying_units": "1", "wrapped_units": "1"}));
    assert_eq!(state["paused"], false);
}

#[test]
fn accounting_uses_decimal_strings_in_json_and_keeps_borsh_storage() {
    let accounting = TokenAccounting { available: u128::MAX, pending_in: 2, pending_out: 3 };
    let json = near_sdk::serde_json::to_value(&accounting).unwrap();
    assert_eq!(json["available"], u128::MAX.to_string());
    assert_eq!(json["pending_in"], "2");
    assert_eq!(json["pending_out"], "3");
    let decoded: TokenAccounting = near_sdk::serde_json::from_value(json).unwrap();
    assert_eq!(decoded.available, u128::MAX);
    assert_eq!(near_sdk::borsh::to_vec(&accounting).unwrap(), near_sdk::borsh::to_vec(&decoded).unwrap());
}

#[test]
fn fixed_keys_hold_state_and_root_state_is_empty() {
    let contract = contract();
    env::state_write(&contract);
    assert_eq!(env::storage_read(b"STATE"), Some(vec![]));
    assert!(env::storage_has_key(OWNER_KEY));
    assert!(env::storage_has_key(UNDERLYING_ACCOUNTING_KEY));
    assert!(env::storage_has_key(&wrapped_accounting_key(&id("wrapped.testnet"))));
    assert!(env::storage_has_key(PAUSED_KEY));
    assert!(env::storage_has_key(OPERATORS_KEY));
    assert_eq!(contract.owner_id(), id("owner.testnet"));
}

#[test]
fn only_factory_can_initialize_wrap() {
    context("owner.testnet", 0, vec![]);
    assert!(
        std::panic::catch_unwind(|| Contract::new(id("owner.testnet"), id("underlying.testnet"), BTreeSet::from([id("wrapped.testnet")]), BTreeSet::new()))
            .is_err()
    );
    assert!(!env::storage_has_key(OWNER_KEY));
}

#[test]
fn owner_can_transfer_ownership() {
    let mut contract = contract();
    deposit(&mut contract, "underlying.testnet", 5);
    context("user.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.transfer_ownership(id("new-owner.testnet")))).is_err());
    context("owner.testnet", 0, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.transfer_ownership(id("new-owner.testnet")))).is_err());
    context("owner.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.transfer_ownership(id("wrap.factory.testnet")))).is_err());
    assert_eq!(contract.owner_id(), id("owner.testnet"));

    contract.set_withdraw_receiver(id("owner.testnet"), true);
    contract.transfer_ownership(id("new-owner.testnet"));
    assert_eq!(contract.get_state().owner_id, id("new-owner.testnet"));
    assert_eq!(contract.get_state().withdraw_receivers, vec![id("owner.testnet")]);
    context("owner.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_paused(true))).is_err());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            contract.withdraw(id("underlying.testnet"), id("owner.testnet"), U128(5)).detach();
        }))
        .is_err()
    );
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.upgrade_to_latest(code_hash()).detach())).is_err());
    context("new-owner.testnet", 1, vec![]);
    contract.set_paused(true);
    assert!(contract.get_state().paused);
    contract.set_withdraw_receiver(id("new-owner.testnet"), true);
    contract.withdraw(id("underlying.testnet"), id("new-owner.testnet"), U128(5)).detach();
    assert_ft_transfer("underlying.testnet", "new-owner.testnet", 5);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert!(contract.on_withdraw_complete(id("underlying.testnet"), U128(5)));
    context("new-owner.testnet", 1, vec![]);
    contract.upgrade_to_latest(code_hash()).detach();
    assert!(contract.is_upgrading());
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.transfer_ownership(id("owner.testnet")))).is_err());
}

#[test]
fn pause_rejects_new_transfers_while_existing_swaps_settle() {
    let mut contract = contract();
    deposit(&mut contract, "wrapped.testnet", 100);
    swap(&mut contract, "underlying.testnet", 30);

    context("user.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_paused(true))).is_err());
    context("owner.testnet", 0, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_paused(true))).is_err());
    context("owner.testnet", 1, vec![]);
    contract.set_paused(true);
    assert!(contract.get_state().paused);

    for token in ["underlying.testnet", "wrapped.testnet"] {
        let swap_message = if token == "underlying.testnet" {
            FtMessage::Wrap { wrapped_token_id: id("wrapped.testnet"), min_amount_out: U128(1) }
        } else {
            FtMessage::Unwrap { min_amount_out: U128(1) }
        };
        for ft_message in [FtMessage::Deposit, swap_message] {
            assert_transfer_fails(&mut contract, token, 10, message(ft_message), "Wrap is paused");
        }
    }
    assert_eq!(contract.accounting(&id("underlying.testnet")).pending_in, 30);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(id("underlying.testnet"), id("wrapped.testnet"), U128(30), U128(30), U128(0)), U128(0));
    assert!(!contract.has_pending_transfers());

    context("owner.testnet", 1, vec![]);
    contract.upgrade_to_latest(code_hash()).detach();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_paused(false))).is_err());
    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    assert!(matches!(contract.on_wrap_code_hash_fetched(code_hash()), PromiseOrValue::Value(false)));
    assert!(contract.get_state().paused);
    context("owner.testnet", 1, vec![]);
    contract.set_paused(false);
    context("wrapped.testnet", 0, vec![]);
    assert!(matches!(contract.ft_on_transfer(id("user.testnet"), U128(10), message(FtMessage::Deposit)), PromiseOrValue::Value(U128(0))));
}

fn message(message: FtMessage) -> String {
    near_sdk::serde_json::to_string(&message).unwrap()
}

fn assert_transfer_fails(contract: &mut Contract, token: &str, amount: u128, msg: String, expected: &str) {
    context(token, 0, vec![]);
    assert_panics_with(expected, || {
        let _ = contract.ft_on_transfer(id("user.testnet"), U128(amount), msg);
    });
    assert!(get_created_receipts().is_empty());
}

fn assert_panics_with(expected: &str, call: impl FnOnce()) {
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)).expect_err("Expected call to fail");
    let reason = error.downcast_ref::<String>().map(String::as_str).or_else(|| error.downcast_ref::<&str>().copied()).expect("Missing error message");
    assert!(reason.contains(expected), "Expected '{expected}' in '{reason}'");
}

fn deposit(contract: &mut Contract, token: &str, amount: u128) {
    context(token, 0, vec![]);
    assert!(matches!(contract.ft_on_transfer(id("owner.testnet"), U128(amount), message(FtMessage::Deposit)), PromiseOrValue::Value(U128(0))));
}

fn swap(contract: &mut Contract, token: &str, amount: u128) {
    let output = if token == "underlying.testnet" { "wrapped.testnet" } else { "underlying.testnet" };
    swap_to(contract, token, output, amount);
}

fn swap_to(contract: &mut Contract, token: &str, output: &str, amount: u128) {
    swap_amounts(contract, token, output, amount, amount);
}

fn swap_amounts(contract: &mut Contract, token: &str, output: &str, amount: u128, output_amount: u128) {
    context(token, 0, vec![]);
    let min_amount_out = U128(output_amount);
    let ft_message =
        if token == "underlying.testnet" { FtMessage::Wrap { wrapped_token_id: id(output), min_amount_out } } else { FtMessage::Unwrap { min_amount_out } };
    let PromiseOrValue::Promise(promise) = contract.ft_on_transfer(id("user.testnet"), U128(amount), message(ft_message)) else {
        panic!("Expected a transfer promise")
    };
    promise.detach();
    assert_ft_transfer(output, "user.testnet", output_amount);
}

fn assert_ft_transfer(token: &str, receiver: &str, amount: u128) {
    assert!(get_created_receipts().iter().any(|receipt| {
        receipt.receiver_id == id(token)
            && receipt.actions.iter().any(|action| {
                let MockAction::FunctionCallWeight { method_name, args, attached_deposit, .. } = action else {
                    return false;
                };
                method_name == b"ft_transfer"
                    && attached_deposit.as_yoctonear() == 1
                    && near_sdk::serde_json::from_slice::<near_sdk::serde_json::Value>(args)
                        .is_ok_and(|args| args["receiver_id"] == receiver && args["amount"] == amount.to_string())
            })
    }));
}

#[test]
fn fee_schedule_applies_the_matching_rate_to_the_full_amount() {
    use near_sdk::serde_json::{from_value, json, to_value};

    for (json, old_tier) in
        [(json!({"up_to": u128::MAX.to_string(), "bps": 1}), (Some(U128(u128::MAX)), 1u16)), (json!({"up_to": null, "bps": 5}), (None, 5u16))]
    {
        let old_bytes = near_sdk::borsh::to_vec(&old_tier).unwrap();
        assert_eq!(to_value(FeeTier::try_from_slice(&old_bytes).unwrap()).unwrap(), json);
        assert_eq!(near_sdk::borsh::to_vec(&from_value::<FeeTier>(json).unwrap()).unwrap(), old_bytes);
    }
    assert!(from_value::<FeeTier>(json!({"bps": 5})).unwrap().up_to.is_none());

    let mut contract = contract();
    let underlying = id("underlying.testnet");
    let wrapped = id("wrapped.testnet");
    let largest_quote_output = u128::MAX.div_ceil(10_000);
    deposit(&mut contract, wrapped.as_str(), largest_quote_output);
    let quote = |contract: &Contract, amount| contract.quote_swap(underlying.clone(), wrapped.clone(), U128(amount));
    assert_eq!(quote(&contract, 25_000_000_000).fee_amount, 0);
    let schedule = || {
        vec![
            FeeTier { up_to: Some(100_000_000), bps: 1 },
            FeeTier { up_to: Some(10_000_000_000), bps: 2 },
            FeeTier { up_to: Some(100_000_000_000), bps: 3 },
            FeeTier { up_to: None, bps: 5 },
        ]
    };
    context("user.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_fee_schedule(schedule()))).is_err());

    context("owner.testnet", 1, vec![]);
    contract.set_fee_schedule(schedule());
    for tiers in [
        vec![FeeTier { up_to: Some(100), bps: 1 }],
        vec![FeeTier { up_to: None, bps: 10_000 }],
        vec![FeeTier { up_to: Some(10), bps: 1 }, FeeTier { up_to: Some(10), bps: 2 }, FeeTier { up_to: None, bps: 3 }],
    ] {
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_fee_schedule(tiers))).is_err());
    }
    for (amount, fee) in [
        (100_000_000, 10_000),
        (100_000_001, 20_000),
        (10_000_000_000, 2_000_000),
        (10_000_000_001, 3_000_000),
        (25_000_000_000, 7_500_000),
        (100_000_000_000, 30_000_000),
        (100_000_000_001, 50_000_000),
    ] {
        let result = quote(&contract, amount);
        assert_eq!(result.fee_token_id, underlying);
        assert_eq!(result.fee_amount, fee);
        assert_eq!(result.amount_out, amount - fee);
    }
    contract.set_fee_schedule(vec![FeeTier { up_to: None, bps: 9_999 }]);
    let fee_amount = u128::MAX - largest_quote_output;
    let result = quote(&contract, u128::MAX);
    assert_eq!(result.fee_amount, fee_amount);
    assert_eq!(
        to_value(result).unwrap(),
        json!({"amount_out": largest_quote_output.to_string(), "fee_amount": fee_amount.to_string(), "fee_token_id": underlying}),
    );
    assert_transfer_fails(&mut contract, wrapped.as_str(), 1, message(FtMessage::Unwrap { min_amount_out: U128(1) }), "Amount must exceed the fee");
    context("owner.testnet", 1, vec![]);
    contract.set_fee_schedule(vec![FeeTier { up_to: Some(1), bps: 0 }, FeeTier { up_to: None, bps: 1 }]);
    let free = quote(&contract, 1);
    assert_eq!((free.amount_out, free.fee_amount), (1, 0));
    let minimum = quote(&contract, 2);
    assert_eq!((minimum.amount_out, minimum.fee_amount), (1, 1));
    contract.set_fee_schedule(vec![]);
    assert_eq!(quote(&contract, 25_000_000_000).fee_amount, 0);
}

#[test]
fn fees_settle_in_underlying_with_rounded_output_and_full_refund_on_failure() {
    let mut contract = contract();
    let underlying = id("underlying.testnet");
    let wrapped = id("wrapped.testnet");
    storage_write(TOKEN_DECIMALS_KEY, &BTreeMap::from([(underlying.clone(), 7u8), (wrapped.clone(), 6u8)]));
    context("owner.testnet", 1, vec![]);
    contract.set_fee_schedule(vec![FeeTier { up_to: None, bps: 5 }]);
    deposit(&mut contract, wrapped.as_str(), 3_122);

    let minimum_wrap = contract.quote_swap(underlying.clone(), wrapped.clone(), U128(11));
    assert_eq!((minimum_wrap.amount_out, minimum_wrap.fee_amount), (1, 1));
    let msg = message(FtMessage::Wrap { wrapped_token_id: wrapped.clone(), min_amount_out: U128(1) });
    assert_transfer_fails(&mut contract, underlying.as_str(), 10, msg, "Converted amount must be positive");

    let wrap_quote = contract.quote_swap(underlying.clone(), wrapped.clone(), U128(31_236));
    assert_eq!((wrap_quote.amount_out, wrap_quote.fee_amount), (3_122, 15));
    let msg = message(FtMessage::Wrap { wrapped_token_id: wrapped.clone(), min_amount_out: U128(3_123) });
    assert_transfer_fails(&mut contract, underlying.as_str(), 31_236, msg, "Output amount is below min_amount_out");
    swap_amounts(&mut contract, underlying.as_str(), wrapped.as_str(), 31_236, 3_122);
    assert_panics_with("Insufficient output token liquidity", || {
        contract.quote_swap(underlying.clone(), wrapped.clone(), U128(31_236));
    });
    assert_eq!(contract.get_state().fee_accounting.available, 0);
    context("owner.testnet", 1, vec![]);
    contract.set_fee_schedule(vec![]);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    let unused = contract.on_swap_complete(underlying.clone(), wrapped.clone(), U128(31_236), U128(3_122), U128(15));
    assert_eq!(unused.0, 0);
    let state = contract.get_state();
    assert_eq!((state.underlying.available, state.fee_accounting.available), (31_221, 15));

    context("owner.testnet", 1, vec![]);
    contract.set_fee_schedule(vec![FeeTier { up_to: None, bps: 5 }]);
    let minimum_unwrap = contract.quote_swap(wrapped.clone(), underlying.clone(), U128(1));
    assert_eq!((minimum_unwrap.amount_out, minimum_unwrap.fee_amount), (9, 1));
    assert_panics_with("Insufficient output token liquidity", || {
        contract.quote_swap(wrapped.clone(), underlying.clone(), U128(3_123));
    });
    assert_transfer_fails(
        &mut contract,
        wrapped.as_str(),
        3_123,
        message(FtMessage::Unwrap { min_amount_out: U128(31_215) }),
        "Insufficient output token liquidity",
    );
    deposit(&mut contract, underlying.as_str(), 9);
    let unwrap_quote = contract.quote_swap(wrapped.clone(), underlying.clone(), U128(3_123));
    assert_eq!((unwrap_quote.amount_out, unwrap_quote.fee_amount), (31_215, 15));
    swap_amounts(&mut contract, wrapped.as_str(), underlying.as_str(), 3_123, 31_215);
    assert_eq!(contract.get_state().underlying.pending_out, 31_230);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    let unused = contract.on_swap_complete(wrapped.clone(), underlying, U128(3_123), U128(31_230), U128(15));
    assert_eq!(unused.0, 3_123);
    let state = contract.get_state();
    assert_eq!((state.underlying.available, state.fee_accounting.available, state.wrapped[&wrapped].available), (31_230, 15, 0));
    assert!(!contract.has_pending_transfers());
}

#[test]
fn fees_are_separate_from_liquidity_and_withdrawal_failure_restores_them() {
    let mut contract = contract();
    context("owner.testnet", 1, vec![]);
    contract.set_operator(id("operator.testnet"), true);
    contract.set_withdraw_receiver(id("owner.testnet"), true);
    contract.credit_fee(10);

    context("operator.testnet", 1, vec![]);
    let receiver = id("receiver.testnet");
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.withdraw_fees(receiver.clone(), U128(10)))).is_err());
    assert_panics_with("Insufficient available liquidity", || {
        contract.withdraw(id("underlying.testnet"), id("owner.testnet"), U128(1)).detach();
    });
    context("owner.testnet", 1, vec![]);
    contract.withdraw_fees(receiver, U128(10)).detach();
    assert_ft_transfer("underlying.testnet", "receiver.testnet", 10);
    let state = near_sdk::serde_json::to_value(contract.get_state()).unwrap();
    assert_eq!(state["fee_accounting"], near_sdk::serde_json::json!({"available": "0", "pending_in": "0", "pending_out": "10"}));
    assert!(contract.has_pending_transfers());

    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    assert!(!contract.on_fee_withdraw_complete(U128(10)));
    let fees = contract.get_state().fee_accounting;
    assert_eq!((fees.available, fees.pending_out), (10, 0));
    assert!(!contract.has_pending_transfers());
}

#[test]
fn exchanges_both_directions_and_accounts_for_liquidity() {
    let mut contract = contract();
    deposit(&mut contract, "underlying.testnet", 40);
    deposit(&mut contract, "wrapped.testnet", 100);

    swap(&mut contract, "underlying.testnet", 30);
    assert_eq!(contract.accounting(&id("underlying.testnet")).pending_in, 30);
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 40);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 70);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).pending_out, 30);

    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(b"true".to_vec())]);
    assert_eq!(contract.on_swap_complete(id("underlying.testnet"), id("wrapped.testnet"), U128(30), U128(30), U128(0)), U128(0));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 70);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 70);

    swap(&mut contract, "wrapped.testnet", 20);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(id("wrapped.testnet"), id("underlying.testnet"), U128(20), U128(20), U128(0)), U128(0));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 50);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 90);
    assert_eq!(contract.accounting(&id("underlying.testnet")).pending_out, 0);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).pending_in, 0);
}

#[test]
fn multiple_wrapped_tokens_share_underlying_but_keep_separate_balances() {
    let mut contract = contract_with_two_wrapped_tokens();
    deposit(&mut contract, "underlying.testnet", 60);
    deposit(&mut contract, "wrapped.testnet", 100);
    deposit(&mut contract, "wrapped2.testnet", 50);

    swap_to(&mut contract, "underlying.testnet", "wrapped.testnet", 30);
    swap_to(&mut contract, "underlying.testnet", "wrapped2.testnet", 20);
    assert_eq!(contract.accounting(&id("underlying.testnet")).pending_in, 50);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 70);
    assert_eq!(contract.accounting(&id("wrapped2.testnet")).available, 30);

    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(id("underlying.testnet"), id("wrapped.testnet"), U128(30), U128(30), U128(0)), U128(0));
    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    assert_eq!(contract.on_swap_complete(id("underlying.testnet"), id("wrapped2.testnet"), U128(20), U128(20), U128(0)), U128(20));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 90);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 70);
    assert_eq!(contract.accounting(&id("wrapped2.testnet")).available, 50);

    swap_to(&mut contract, "wrapped2.testnet", "underlying.testnet", 15);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(id("wrapped2.testnet"), id("underlying.testnet"), U128(15), U128(15), U128(0)), U128(0));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 75);
    assert_eq!(contract.accounting(&id("wrapped2.testnet")).available, 65);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 70);
}

#[test]
fn configured_pairs_quote_and_settle_at_independent_ratios() {
    let mut contract = contract_with_two_wrapped_tokens();
    let underlying = id("underlying.testnet");
    let wrapped = id("wrapped.testnet");
    let other = id("wrapped2.testnet");
    context("owner.testnet", 1, vec![]);
    contract.set_swap_ratio(wrapped.clone(), U128(100), U128(75));
    contract.set_swap_ratio(other.clone(), U128(2), U128(3));
    contract.set_fee_schedule(vec![FeeTier { up_to: None, bps: 1 }]);
    deposit(&mut contract, underlying.as_str(), 500);
    deposit(&mut contract, wrapped.as_str(), 200);
    deposit(&mut contract, other.as_str(), 200);

    let wrap = contract.quote_swap(underlying.clone(), wrapped.clone(), U128(104));
    assert_eq!((wrap.amount_out, wrap.fee_amount, wrap.fee_token_id), (77, 1, underlying.clone()));
    assert_eq!(contract.quote_swap(underlying.clone(), other.clone(), U128(104)).amount_out, 154);
    swap_amounts(&mut contract, underlying.as_str(), wrapped.as_str(), 104, wrap.amount_out);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(underlying.clone(), wrapped.clone(), U128(104), U128(77), U128(1)), U128(0));

    let unwrap = contract.quote_swap(wrapped.clone(), underlying.clone(), U128(76));
    assert_eq!((unwrap.amount_out, unwrap.fee_amount, unwrap.fee_token_id), (100, 1, underlying.clone()));
    swap_amounts(&mut contract, wrapped.as_str(), underlying.as_str(), 76, unwrap.amount_out);
    assert_eq!(contract.get_state().underlying.pending_out, 101);

    context("owner.testnet", 1, vec![]);
    contract.set_swap_ratio(wrapped.clone(), U128(2), U128(1));
    assert_eq!(contract.quote_swap(underlying.clone(), wrapped.clone(), U128(104)).amount_out, 51);
    assert_transfer_fails(
        &mut contract,
        underlying.as_str(),
        104,
        message(FtMessage::Wrap { wrapped_token_id: wrapped.clone(), min_amount_out: U128(wrap.amount_out) }),
        "Output amount is below min_amount_out",
    );
    assert_eq!(contract.quote_swap(underlying.clone(), other.clone(), U128(104)).amount_out, 154);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(wrapped.clone(), underlying, U128(76), U128(101), U128(1)), U128(0));
    let state = contract.get_state();
    assert_eq!((state.underlying.available, state.wrapped[&wrapped].available, state.fee_accounting.available), (502, 199, 2));
    assert!(!contract.has_pending_transfers());
}

#[test]
fn default_and_configured_ratios_apply_decimals_and_round_down_once() {
    let mut contract = contract();
    let underlying = id("underlying.testnet");
    let wrapped = id("wrapped.testnet");
    storage_write(TOKEN_DECIMALS_KEY, &BTreeMap::from([(underlying.clone(), 7u8), (wrapped.clone(), 6u8)]));
    context("owner.testnet", 1, vec![]);
    contract.set_fee_schedule(vec![FeeTier { up_to: None, bps: 1 }]);
    deposit(&mut contract, wrapped.as_str(), 100);
    deposit(&mut contract, underlying.as_str(), 100);

    let default_quote = contract.quote_swap(underlying.clone(), wrapped.clone(), U128(22));
    assert_eq!((default_quote.amount_out, default_quote.fee_amount), (2, 1));
    context("owner.testnet", 1, vec![]);
    contract.set_swap_ratio(wrapped.clone(), U128(1), U128(1));
    let explicit_quote = contract.quote_swap(underlying.clone(), wrapped.clone(), U128(22));
    assert_eq!((explicit_quote.amount_out, explicit_quote.fee_amount), (default_quote.amount_out, default_quote.fee_amount));

    contract.set_swap_ratio(wrapped.clone(), U128(u128::MAX), U128(u128::MAX - 1));
    let wrap = contract.quote_swap(underlying.clone(), wrapped.clone(), U128(21));
    assert_eq!((wrap.amount_out, wrap.fee_amount), (1, 1));
    let unwrap = contract.quote_swap(wrapped.clone(), underlying.clone(), U128(2));
    assert_eq!((unwrap.amount_out, unwrap.fee_amount), (19, 1));
    assert_panics_with("Converted amount must be positive", || {
        contract.quote_swap(underlying.clone(), wrapped.clone(), U128(11));
    });
    assert_panics_with("Converted amount exceeds u128", || {
        contract.quote_swap(wrapped, underlying, U128(u128::MAX));
    });
}

#[test]
fn swaps_require_a_configured_underlying_wrapped_pair() {
    let mut contract = contract_with_two_wrapped_tokens();
    deposit(&mut contract, "wrapped2.testnet", 10);
    assert_transfer_fails(
        &mut contract,
        "underlying.testnet",
        10,
        message(FtMessage::Wrap { wrapped_token_id: id("wrapped.testnet"), min_amount_out: U128(1) }),
        "Insufficient output token liquidity",
    );
    for wrapped_token_id in ["unknown.testnet", "underlying.testnet"] {
        assert_transfer_fails(
            &mut contract,
            "underlying.testnet",
            10,
            message(FtMessage::Wrap { wrapped_token_id: id(wrapped_token_id), min_amount_out: U128(1) }),
            "Wrapped token is not configured",
        );
    }
    assert_transfer_fails(
        &mut contract,
        "underlying.testnet",
        10,
        message(FtMessage::Unwrap { min_amount_out: U128(1) }),
        "Unwrap requires a wrapped token as input",
    );
    assert_transfer_fails(&mut contract, "underlying.testnet", 10, r#"{"type":"wrap","min_amount_out":"1"}"#.to_string(), "Invalid transfer message");
    assert_transfer_fails(
        &mut contract,
        "wrapped2.testnet",
        10,
        message(FtMessage::Wrap { wrapped_token_id: id("wrapped.testnet"), min_amount_out: U128(1) }),
        "Wrap requires the underlying token as input",
    );
    assert_eq!(contract.accounting(&id("wrapped2.testnet")).available, 10);
    assert!(!contract.has_pending_transfers());
}

#[test]
fn wrapped_to_underlying_accepts_unwrap_message() {
    let mut contract = contract_with_two_wrapped_tokens();
    deposit(&mut contract, "underlying.testnet", 10);
    for (msg, expected) in [
        (r#"{"type":"unwrap","min_amount_out":null}"#, "Invalid transfer message"),
        (r#"{"type":"unwrap","min_amount_out":"0"}"#, "min_amount_out must be positive"),
    ] {
        assert_transfer_fails(&mut contract, "wrapped2.testnet", 10, msg.into(), expected);
    }
    context("wrapped2.testnet", 0, vec![]);
    let PromiseOrValue::Promise(promise) = contract.ft_on_transfer(id("user.testnet"), U128(10), r#"{"type":"unwrap","min_amount_out":"10"}"#.to_string())
    else {
        panic!("Expected a transfer promise")
    };
    promise.detach();
    assert_ft_transfer("underlying.testnet", "user.testnet", 10);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(id("wrapped2.testnet"), id("underlying.testnet"), U128(10), U128(10), U128(0)), U128(0));
}

#[test]
fn owner_adds_wrapped_tokens_and_removes_only_empty_settled_tokens() {
    let mut contract = contract();
    let token = id("wrapped2.testnet");
    context("operator.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_wrapped_token(id("wrapped2.testnet"), true))).is_err());
    assert_panics_with("Only owner may configure swap ratios", || contract.set_swap_ratio(id("wrapped.testnet"), U128(2), U128(3)));
    context("owner.testnet", 0, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_wrapped_token(id("wrapped2.testnet"), true))).is_err());
    context("owner.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_wrapped_token(id("underlying.testnet"), true))).is_err());
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_wrapped_token(id("wrap.factory.testnet"), true))).is_err());
    assert_panics_with("Wrapped token is not configured", || contract.set_swap_ratio(token.clone(), U128(2), U128(3)));
    assert!(contract.set_wrapped_token(token.clone(), true));
    assert!(!contract.set_wrapped_token(token.clone(), true));
    assert_panics_with("Swap ratio units must be positive", || contract.set_swap_ratio(token.clone(), U128(2), U128(0)));
    contract.set_swap_ratio(token.clone(), U128(2), U128(3));
    let state = contract.get_state();
    assert!(state.wrapped.contains_key(&token));
    assert!(!state.token_decimals.contains_key(&token));
    let ratio = &state.swap_ratios[&token];
    assert_eq!((ratio.underlying_units, ratio.wrapped_units), (2, 3));
    context("wrap.factory.testnet", 0, vec![]);
    assert_eq!(contract.on_token_decimals_synced(token.clone(), Ok(token_metadata(8))), 8);
    deposit(&mut contract, "wrapped2.testnet", 25);
    context("owner.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_wrapped_token(id("wrapped2.testnet"), false))).is_err());
    contract.set_withdraw_receiver(id("owner.testnet"), true);
    contract.withdraw(id("wrapped2.testnet"), id("owner.testnet"), U128(25)).detach();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_wrapped_token(id("wrapped2.testnet"), false))).is_err());
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert!(contract.on_withdraw_complete(id("wrapped2.testnet"), U128(25)));
    context("owner.testnet", 1, vec![]);
    assert!(contract.set_wrapped_token(token.clone(), false));
    assert!(!contract.set_wrapped_token(token.clone(), false));
    let state = contract.get_state();
    assert!(!state.wrapped.contains_key(&token));
    assert!(!state.token_decimals.contains_key(&token));
    assert!(!state.swap_ratios.contains_key(&token));
    assert_transfer_fails(&mut contract, "wrapped2.testnet", 10, message(FtMessage::Deposit), "Input token is not configured");
    context("owner.testnet", 1, vec![]);
    assert!(contract.set_wrapped_token(token.clone(), true));
    let state = contract.get_state();
    let ratio = &state.swap_ratios[&token];
    assert_eq!((ratio.underlying_units, ratio.wrapped_units), (1, 1));
}

#[test]
fn failed_output_transfer_returns_full_input_for_ft_resolve_transfer() {
    let mut contract = contract();
    deposit(&mut contract, "wrapped.testnet", 100);
    swap(&mut contract, "underlying.testnet", 75);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    assert_eq!(contract.on_swap_complete(id("underlying.testnet"), id("wrapped.testnet"), U128(75), U128(75), U128(0)), U128(75));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 0);
    assert_eq!(contract.accounting(&id("underlying.testnet")).pending_in, 0);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 100);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).pending_out, 0);
}

#[test]
fn standard_ft_resolver_refunds_failed_exchange() {
    let mut contract = contract();
    storage_write(TOKEN_DECIMALS_KEY, &BTreeMap::from([(id("underlying.testnet"), 6u8), (id("wrapped.testnet"), 7u8)]));
    deposit(&mut contract, "wrapped.testnet", 500);
    let user = id("user.testnet");
    let wrap = id("wrap.factory.testnet");
    context("underlying.testnet", 0, vec![]);
    let mut ft_a = FungibleToken::new(b"test-ft".to_vec());
    ft_a.internal_register_account(&user);
    ft_a.internal_register_account(&wrap);
    ft_a.internal_deposit(&user, 50);
    ft_a.internal_transfer(&user, &wrap, 30, None);

    swap_amounts(&mut contract, "underlying.testnet", "wrapped.testnet", 30, 300);
    assert_eq!(contract.get_state().wrapped[&id("wrapped.testnet")].available, 200);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    let unused = contract.on_swap_complete(id("underlying.testnet"), id("wrapped.testnet"), U128(30), U128(300), U128(0));
    let state = contract.get_state();
    assert_eq!(state.underlying.available, 0);
    assert_eq!(state.underlying.pending_in, 0);
    assert_eq!(state.wrapped[&id("wrapped.testnet")].pending_out, 0);
    context("underlying.testnet", 0, vec![PromiseResult::Successful(near_sdk::serde_json::to_vec(&unused).unwrap())]);
    assert_eq!(ft_a.internal_ft_resolve_transfer(&user, wrap.clone(), U128(30)), (0, 0));
    assert_eq!(ft_a.internal_unwrap_balance_of(&user), 50);
    assert_eq!(ft_a.internal_unwrap_balance_of(&wrap), 0);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 500);
}

#[test]
fn standard_ft_resolver_refunds_rejected_transfer() {
    let mut contract = contract();
    let user = id("user.testnet");
    let wrap = id("wrap.factory.testnet");
    context("underlying.testnet", 0, vec![]);
    let mut ft = FungibleToken::new(b"test-ft".to_vec());
    ft.internal_register_account(&user);
    ft.internal_register_account(&wrap);
    ft.internal_deposit(&user, 50);
    ft.internal_transfer(&user, &wrap, 30, None);

    assert_transfer_fails(
        &mut contract,
        "underlying.testnet",
        30,
        r#"{"type":"wrap","wrapped_token_id":"wrapped.testnet"}"#.into(),
        "missing field `min_amount_out`",
    );
    context("underlying.testnet", 0, vec![PromiseResult::Failed]);
    assert_eq!(ft.internal_ft_resolve_transfer(&user, wrap.clone(), U128(30)), (0, 0));
    assert_eq!(ft.internal_unwrap_balance_of(&user), 50);
    assert_eq!(ft.internal_unwrap_balance_of(&wrap), 0);
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 0);
}

#[test]
fn swaps_require_synced_precisions_and_a_positive_representable_output() {
    let mut contract = unsynced_contract();
    let underlying = id("underlying.testnet");
    let wrapped = id("wrapped.testnet");
    let wrap = || message(FtMessage::Wrap { wrapped_token_id: wrapped.clone(), min_amount_out: U128(1) });
    deposit(&mut contract, "wrapped.testnet", 100);
    storage_write(TOKEN_DECIMALS_KEY, &BTreeMap::from([(underlying.clone(), 7u8)]));
    assert_transfer_fails(&mut contract, "underlying.testnet", 10, wrap(), "Token decimals are not synced: wrapped.testnet");

    storage_write(TOKEN_DECIMALS_KEY, &BTreeMap::from([(underlying.clone(), 7u8), (wrapped.clone(), 6u8)]));
    assert_transfer_fails(&mut contract, "underlying.testnet", 9, wrap(), "Converted amount must be positive");
    assert_transfer_fails(
        &mut contract,
        "wrapped.testnet",
        u128::MAX / 10 + 1,
        message(FtMessage::Unwrap { min_amount_out: U128(1) }),
        "Converted amount exceeds u128",
    );
    let state = contract.get_state();
    assert_eq!(state.wrapped[&wrapped].available, 100);
    assert_eq!(state.underlying.available, 0);
    assert!(!contract.has_pending_transfers());
}

fn token_metadata(decimals: u8) -> FungibleTokenMetadata {
    FungibleTokenMetadata {
        spec: FT_METADATA_SPEC.to_owned(),
        name: "Wrapped Token".to_owned(),
        symbol: "WRAPPED".to_owned(),
        icon: None,
        reference: None,
        reference_hash: None,
        decimals,
    }
}

#[test]
fn decimal_sync_respects_owner_and_token_registration() {
    let mut contract = unsynced_contract();
    let wrapped = id("wrapped.testnet");
    context("operator.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.sync_token_decimals(wrapped.clone()))).is_err());
    context("owner.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.sync_token_decimals(id("other.testnet")))).is_err());
    context("wrap.factory.testnet", 0, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.on_token_decimals_synced(wrapped.clone(), Err(PromiseError::Failed)))).is_err());
    assert!(contract.get_state().token_decimals.is_empty());
    assert_eq!(contract.on_token_decimals_synced(wrapped.clone(), Ok(token_metadata(6))), 6);
    assert_eq!(contract.on_token_decimals_synced(wrapped.clone(), Ok(token_metadata(18))), 6);

    context("owner.testnet", 1, vec![]);
    assert!(matches!(contract.sync_token_decimals(wrapped.clone()), PromiseOrValue::Value(6)));
    assert!(contract.set_wrapped_token(wrapped.clone(), false));
    context("wrap.factory.testnet", 0, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.on_token_decimals_synced(wrapped, Ok(token_metadata(18))))).is_err());
    assert!(contract.get_state().token_decimals.is_empty());
}

#[test]
fn rejects_unfunded_swaps_unknown_messages_and_tokens() {
    let mut contract = contract();
    assert_transfer_fails(
        &mut contract,
        "underlying.testnet",
        10,
        message(FtMessage::Wrap { wrapped_token_id: id("wrapped.testnet"), min_amount_out: U128(1) }),
        "Insufficient output token liquidity",
    );
    assert_transfer_fails(&mut contract, "underlying.testnet", 10, r#"{"type":"unknown"}"#.into(), "Invalid transfer message");
    assert_transfer_fails(&mut contract, "underlying.testnet", 10, "swap".into(), "Invalid transfer message");
    assert_transfer_fails(&mut contract, "other.testnet", 10, message(FtMessage::Deposit), "Input token is not configured");
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 0);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 0);
}

#[test]
fn third_party_can_deposit_either_token_and_owner_can_withdraw_it() {
    let mut contract = contract();
    for token in ["underlying.testnet", "wrapped.testnet"] {
        context(token, 0, vec![]);
        assert!(matches!(contract.ft_on_transfer(id("user.testnet"), U128(25), message(FtMessage::Deposit)), PromiseOrValue::Value(U128(0))));
    }
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 25);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 25);

    context("owner.testnet", 1, vec![]);
    contract.set_withdraw_receiver(id("owner.testnet"), true);
    contract.withdraw(id("underlying.testnet"), id("owner.testnet"), U128(25)).detach();
    assert_ft_transfer("underlying.testnet", "owner.testnet", 25);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert!(contract.on_withdraw_complete(id("underlying.testnet"), U128(25)));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 0);
}

#[test]
fn empty_message_is_rejected() {
    let mut contract = contract();
    deposit(&mut contract, "wrapped.testnet", 10);
    assert_transfer_fails(&mut contract, "underlying.testnet", 10, String::new(), "Invalid transfer message");
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 10);
}

#[test]
fn pending_input_is_not_withdrawable_and_failed_withdrawal_restores_liquidity() {
    let mut contract = contract();
    deposit(&mut contract, "wrapped.testnet", 100);
    swap(&mut contract, "underlying.testnet", 70);
    context("owner.testnet", 1, vec![]);
    contract.set_withdraw_receiver(id("owner.testnet"), true);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            contract.withdraw(id("underlying.testnet"), id("owner.testnet"), U128(1)).detach();
        }))
        .is_err()
    );
    assert_eq!(contract.accounting(&id("underlying.testnet")).pending_in, 70);

    contract.withdraw(id("wrapped.testnet"), id("owner.testnet"), U128(20)).detach();
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 10);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).pending_out, 90);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    assert!(!contract.on_withdraw_complete(id("wrapped.testnet"), U128(20)));
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 30);
    assert_eq!(contract.accounting(&id("wrapped.testnet")).pending_out, 70);

    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    assert_eq!(contract.on_swap_complete(id("underlying.testnet"), id("wrapped.testnet"), U128(70), U128(70), U128(0)), U128(70));
    assert_eq!(contract.accounting(&id("wrapped.testnet")).available, 100);
}

#[test]
fn allowed_receiver_cannot_initiate_withdrawal_without_a_role() {
    let mut contract = contract();
    deposit(&mut contract, "underlying.testnet", 15);
    context("owner.testnet", 1, vec![]);
    contract.set_withdraw_receiver(id("user.testnet"), true);
    context("user.testnet", 1, vec![]);
    assert_panics_with("Only owner or operator may withdraw", || {
        contract.withdraw(id("underlying.testnet"), id("user.testnet"), U128(1)).detach();
    });

    context("owner.testnet", 1, vec![]);
    contract.withdraw(id("underlying.testnet"), id("user.testnet"), U128(15)).detach();
    assert_ft_transfer("underlying.testnet", "user.testnet", 15);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert!(contract.on_withdraw_complete(id("underlying.testnet"), U128(15)));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 0);
    assert_eq!(contract.accounting(&id("underlying.testnet")).pending_out, 0);
}

#[test]
fn only_owner_manages_withdraw_receivers_and_both_roles_must_use_them() {
    let mut contract = contract();
    deposit(&mut contract, "underlying.testnet", 15);
    context("owner.testnet", 1, vec![]);
    contract.set_operator(id("operator.testnet"), true);
    assert!(contract.get_state().withdraw_receivers.is_empty());
    assert_panics_with("Withdrawal receiver is not allowed", || {
        contract.withdraw(id("underlying.testnet"), id("owner.testnet"), U128(5)).detach();
    });
    assert!(get_created_receipts().is_empty());

    let receiver = id("recipient.testnet");
    assert!(contract.set_withdraw_receiver(id("owner.testnet"), true));
    assert!(contract.set_withdraw_receiver(receiver.clone(), true));
    assert!(contract.set_withdraw_receiver(receiver.clone(), false));
    assert_eq!(contract.get_state().withdraw_receivers, vec![id("owner.testnet")]);

    context("operator.testnet", 1, vec![]);
    assert_panics_with("Only owner may manage withdrawal receivers", || {
        contract.set_withdraw_receiver(receiver.clone(), true);
    });
    assert_panics_with("Withdrawal receiver is not allowed", || {
        contract.withdraw(id("underlying.testnet"), receiver, U128(5)).detach();
    });
    assert!(get_created_receipts().is_empty());
    let balance = contract.get_state().underlying;
    assert_eq!((balance.available, balance.pending_out), (15, 0));
}

#[test]
fn owner_manages_operators_and_operator_can_withdraw() {
    let mut contract = contract();
    deposit(&mut contract, "underlying.testnet", 40);
    context("owner.testnet", 1, vec![]);
    contract.set_withdraw_receiver(id("recipient.testnet"), true);

    context("operator.testnet", 1, vec![]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            contract.withdraw(id("underlying.testnet"), id("recipient.testnet"), U128(15)).detach();
        }))
        .is_err()
    );
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_operator(id("operator.testnet"), true))).is_err());
    context("owner.testnet", 0, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_operator(id("operator.testnet"), true))).is_err());

    context("owner.testnet", 1, vec![]);
    assert!(contract.set_operator(id("operator.testnet"), true));
    assert!(!contract.set_operator(id("operator.testnet"), true));
    assert_eq!(contract.get_state().operators, vec![id("operator.testnet")]);
    context("operator.testnet", 1, vec![]);
    contract.withdraw(id("underlying.testnet"), id("recipient.testnet"), U128(15)).detach();
    assert_ft_transfer("underlying.testnet", "recipient.testnet", 15);
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert!(contract.on_withdraw_complete(id("underlying.testnet"), U128(15)));

    context("owner.testnet", 1, vec![]);
    assert!(contract.set_operator(id("operator.testnet"), false));
    assert!(!contract.set_operator(id("operator.testnet"), false));
    context("operator.testnet", 1, vec![]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            contract.withdraw(id("underlying.testnet"), id("recipient.testnet"), U128(1)).detach();
        }))
        .is_err()
    );
    context("owner.testnet", 1, vec![]);
    assert!(contract.set_operator(id("operator.testnet"), true));
    contract.transfer_ownership(id("new-owner.testnet"));
    assert_eq!(contract.get_state().operators, vec![id("operator.testnet")]);
    context("owner.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.set_operator(id("operator.testnet"), true))).is_err());
    context("new-owner.testnet", 1, vec![]);
    assert!(contract.set_operator(id("operator.testnet"), false));
    assert!(contract.set_operator(id("operator.testnet"), true));
    assert_eq!(contract.accounting(&id("underlying.testnet")).available, 25);
}

fn code_hash() -> Base58CryptoHash {
    [7; 32].into()
}

#[test]
fn upgrade_rejects_non_owner_and_unsettled_transfers() {
    let mut contract = contract();
    context("user.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.upgrade_to_latest(code_hash()).detach())).is_err());
    deposit(&mut contract, "wrapped.testnet", 100);
    swap(&mut contract, "underlying.testnet", 20);
    context("owner.testnet", 1, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.upgrade_to_latest(code_hash()).detach())).is_err());
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(vec![])]);
    assert_eq!(contract.on_swap_complete(id("underlying.testnet"), id("wrapped.testnet"), U128(20), U128(20), U128(0)), U128(0));

    context("owner.testnet", 1, vec![]);
    contract.set_withdraw_receiver(id("owner.testnet"), true);
    contract.withdraw(id("wrapped.testnet"), id("owner.testnet"), U128(10)).detach();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contract.upgrade_to_latest(code_hash()).detach())).is_err());
    context("wrap.factory.testnet", 0, vec![PromiseResult::Failed]);
    assert!(!contract.on_withdraw_complete(id("wrapped.testnet"), U128(10)));

    context("owner.testnet", 1, vec![]);
    contract.upgrade_to_latest(code_hash()).detach();
    assert!(contract.is_upgrading());
}

#[test]
fn upgrade_checks_factory_hash_and_blocks_transfers_until_completion() {
    let mut contract = unsynced_contract();
    deposit(&mut contract, "wrapped.testnet", 100);
    context("owner.testnet", 1, vec![]);
    contract.upgrade_to_latest(code_hash()).detach();
    assert!(contract.get_state().upgrading);
    assert!(get_created_receipts().iter().any(|receipt| {
        receipt.receiver_id == id("factory.testnet")
            && receipt
                .actions
                .iter()
                .any(|action| matches!(action, MockAction::FunctionCallWeight { method_name, .. } if method_name == b"get_latest_wrap_code_hash"))
    }));

    assert_transfer_fails(&mut contract, "underlying.testnet", 10, message(FtMessage::Deposit), "Wrap upgrade is pending");
    context("owner.testnet", 1, vec![]);
    assert_panics_with("Wrap upgrade is pending", || {
        contract.set_withdraw_receiver(id("owner.testnet"), true);
    });
    assert_panics_with("Wrap upgrade is pending", || {
        contract.withdraw(id("wrapped.testnet"), id("owner.testnet"), U128(1)).detach();
    });

    let different_hash = serde_json::to_vec(&Base58CryptoHash::from([8; 32])).unwrap();
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(different_hash)]);
    assert!(matches!(contract.on_wrap_code_hash_fetched(code_hash()), PromiseOrValue::Value(false)));
    assert!(!contract.is_upgrading());

    context("owner.testnet", 1, vec![]);
    contract.upgrade_to_latest(code_hash()).detach();
    let hash_response = serde_json::to_vec(&code_hash()).unwrap();
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(hash_response)]);
    let PromiseOrValue::Promise(promise) = contract.on_wrap_code_hash_fetched(code_hash()) else { panic!("Expected global code upgrade promise") };
    promise.detach();
    assert!(get_created_receipts().iter().any(|receipt| {
        receipt.receiver_id == id("wrap.factory.testnet")
            && receipt.actions.iter().any(|action| matches!(action, MockAction::UseGlobalContract { .. }))
            && receipt.actions.iter().any(|action| matches!(action, MockAction::FunctionCallWeight { method_name, .. } if method_name == b"validate_upgrade"))
    }));
    contract.validate_upgrade();
    assert!(contract.on_upgrade_complete(Ok(())));
    let state = contract.get_state();
    assert!(!state.upgrading);
    assert!(state.token_decimals.is_empty());
    assert_eq!(state.wrapped[&id("wrapped.testnet")].available, 100);
}

#[test]
fn failed_upgrade_lookup_or_deployment_unlocks() {
    let mut contract = contract();
    let hash_response = serde_json::to_vec(&code_hash()).unwrap();
    let mut oversized_response = hash_response.clone();
    oversized_response.resize(128, b' ');
    for response in [
        PromiseResult::Failed,
        PromiseResult::Successful(b"null".to_vec()),
        PromiseResult::Successful(b"{}".to_vec()),
        PromiseResult::Successful(oversized_response),
    ] {
        context("owner.testnet", 1, vec![]);
        contract.upgrade_to_latest(code_hash()).detach();
        context("wrap.factory.testnet", 0, vec![response]);
        assert!(matches!(contract.on_wrap_code_hash_fetched(code_hash()), PromiseOrValue::Value(false)));
        assert!(!contract.is_upgrading());
        assert!(get_created_receipts().is_empty());
    }

    context("owner.testnet", 1, vec![]);
    contract.upgrade_to_latest(code_hash()).detach();
    context("wrap.factory.testnet", 0, vec![PromiseResult::Successful(hash_response)]);
    let PromiseOrValue::Promise(promise) = contract.on_wrap_code_hash_fetched(code_hash()) else { panic!("Expected global code upgrade promise") };
    promise.detach();
    assert!(!contract.on_upgrade_complete(Err(PromiseError::Failed)));
    assert!(!contract.is_upgrading());
}
