use std::collections::BTreeSet;

use anyhow::{Context, Result};
use near_sdk::{AccountId as StorageAccountId, borsh, json_types::Base58CryptoHash, json_types::U128, serde_json::json};
use near_workspaces::{
    Account, AccountId, Contract,
    types::{Gas, NearToken},
};
use token_wrap::TokenAccounting;

const MAX_ACCOUNT_LEN: usize = 64;
const EXTRA_WRAPPED_TOKENS: usize = 512;
const CALLBACK_GAS: Gas = Gas::from_tgas(30);

fn wasm(name: &str) -> Result<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../res").join(format!("{name}.wasm"));
    std::fs::read(path).context("Run make build mock_ft before sandbox tests")
}

async fn balance(token: &Contract, account_id: &AccountId) -> Result<u128> {
    let amount: U128 = token.view("ft_balance_of").args_json(json!({ "account_id": account_id })).await?.json()?;
    Ok(amount.0)
}

async fn wrap_once(user: &Account, underlying: &Contract, wrap_id: &AccountId, wrapped_id: &AccountId) -> Result<u64> {
    let result = user
        .call(underlying.id(), "ft_transfer_call")
        .args_json(json!({
            "receiver_id": wrap_id,
            "amount": "100",
            "memo": null,
            "msg": json!({ "type": "wrap", "wrapped_token_id": wrapped_id, "min_amount_out": "9" }).to_string(),
        }))
        .deposit(NearToken::from_yoctonear(1))
        .max_gas()
        .transact()
        .await?;
    assert!(result.receipt_failures().is_empty(), "Swap receipts failed: {result:?}");
    let wrap_receipts: Vec<_> = result.receipt_outcomes().iter().filter(|receipt| receipt.executor_id == *wrap_id).collect();
    assert_eq!(wrap_receipts.len(), 2, "Expected ft_on_transfer and on_swap_complete receipts");
    let callback_gas = wrap_receipts[1].gas_burnt.as_gas();
    assert!(callback_gas < CALLBACK_GAS.as_gas(), "Settlement used {callback_gas} gas");
    let used: U128 = result.into_result()?.json()?;
    assert_eq!(used.0, 100, "Input token was refunded after output was sent");
    Ok(callback_gas)
}

#[tokio::test]
async fn long_token_ids_and_large_wrapped_set_leave_callback_gas_margin() -> Result<()> {
    let worker = near_workspaces::sandbox().await?;
    let root = worker.root_account()?;
    let factory_code = wasm("token_wrap_factory")?;
    let wrap_code = wasm("token_wrap")?;
    let ft_code = wasm("mock_ft")?;
    let max_label_len = MAX_ACCOUNT_LEN - root.id().as_str().len() - 1;
    let underlying_label = "u".repeat(max_label_len);
    let wrapped_label = "w".repeat(max_label_len);
    let user_label = "a".repeat(max_label_len);

    let underlying = root
        .create_subaccount(&underlying_label)
        .initial_balance(NearToken::from_near(10))
        .transact()
        .await?
        .into_result()?
        .deploy(&ft_code)
        .await?
        .into_result()?;
    let wrapped = root
        .create_subaccount(&wrapped_label)
        .initial_balance(NearToken::from_near(10))
        .transact()
        .await?
        .into_result()?
        .deploy(&ft_code)
        .await?
        .into_result()?;
    let user = root.create_subaccount(&user_label).initial_balance(NearToken::from_near(10)).transact().await?.into_result()?;
    for account_id in [underlying.id(), wrapped.id(), user.id()] {
        assert_eq!(account_id.as_str().len(), MAX_ACCOUNT_LEN);
    }
    for (token, decimals) in [(&underlying, 7), (&wrapped, 6)] {
        token.call("new").args_json(json!({ "owner_id": root.id(), "total_supply": "1000", "decimals": decimals })).transact().await?.into_result()?;
    }

    let factory = worker.dev_deploy(&factory_code).await?;
    factory.call("new").args_json(json!({ "admin_id": root.id() })).transact().await?.into_result()?;
    let publication_cost = wrap_code.len() as u128 * 100_000_000_000_000_000_000;
    root.call(factory.id(), "publish_wrap_code")
        .args(wrap_code)
        .deposit(NearToken::from_yoctonear(publication_cost))
        .max_gas()
        .transact()
        .await?
        .into_result()?;
    let code_hash: Base58CryptoHash = factory.view("get_latest_wrap_code_hash").await?.json::<Option<Base58CryptoHash>>()?.context("Code was not published")?;
    let wrap_id: AccountId = root
        .call(factory.id(), "create_wrap")
        .args_json(json!({
            "prefix": "swap",
            "underlying_token_id": underlying.id(),
            "wrapped_token_ids": [wrapped.id()],
            "expected_code_hash": code_hash,
            "operators": [],
        }))
        .deposit(NearToken::from_near(20))
        .max_gas()
        .transact()
        .await?
        .into_result()?
        .json::<Option<AccountId>>()?
        .context("Wrap was not created")?;

    for token in [&underlying, &wrapped] {
        for account_id in [&wrap_id, user.id()] {
            token.call("register").args_json(json!({ "account_id": account_id })).transact().await?.into_result()?;
        }
    }
    for enabled in [false, true] {
        let changed: bool = root
            .call(&wrap_id, "set_wrapped_token")
            .args_json(json!({ "token_id": wrapped.id(), "enabled": enabled }))
            .deposit(NearToken::from_yoctonear(1))
            .max_gas()
            .transact()
            .await?
            .into_result()?
            .json()?;
        assert!(changed);
    }
    let funded: U128 = root
        .call(wrapped.id(), "ft_transfer_call")
        .args_json(json!({ "receiver_id": wrap_id, "amount": "100", "memo": null, "msg": r#"{"type":"deposit"}"# }))
        .deposit(NearToken::from_yoctonear(1))
        .max_gas()
        .transact()
        .await?
        .into_result()?
        .json()?;
    assert_eq!(funded.0, 100);
    for (token, decimals) in [(&underlying, 7), (&wrapped, 6)] {
        let synced: u8 = root
            .call(&wrap_id, "sync_token_decimals")
            .args_json(json!({ "token_id": token.id() }))
            .deposit(NearToken::from_yoctonear(1))
            .max_gas()
            .transact()
            .await?
            .into_result()?
            .json()?;
        assert_eq!(synced, decimals);
    }
    root.call(&wrap_id, "set_fee_schedule")
        .args_json(json!({ "tiers": [{ "up_to": null, "bps": 1 }] }))
        .deposit(NearToken::from_yoctonear(1))
        .transact()
        .await?
        .into_result()?;
    root.call(underlying.id(), "ft_transfer")
        .args_json(json!({ "receiver_id": user.id(), "amount": "200", "memo": null }))
        .deposit(NearToken::from_yoctonear(1))
        .transact()
        .await?
        .into_result()?;

    let small_set_gas = wrap_once(&user, &underlying, &wrap_id, wrapped.id()).await?;

    let mut wrapped_ids = BTreeSet::from([wrapped.id().as_str().parse::<StorageAccountId>()?]);
    let mut extra_accounts = Vec::with_capacity(EXTRA_WRAPPED_TOKENS);
    for index in 0..EXTRA_WRAPPED_TOKENS {
        let token_id: StorageAccountId = format!("w{index:04}{}", "x".repeat(MAX_ACCOUNT_LEN - 5)).parse()?;
        assert_eq!(token_id.as_str().len(), MAX_ACCOUNT_LEN);
        let mut key = b"wrapped_accounting:".to_vec();
        key.extend_from_slice(token_id.as_bytes());
        extra_accounts.push((key, borsh::to_vec(&TokenAccounting::default())?));
        wrapped_ids.insert(token_id);
    }
    worker
        .patch(&wrap_id)
        .state(b"wrapped_token_ids", &borsh::to_vec(&wrapped_ids)?)
        .states(extra_accounts.iter().map(|(key, value)| (key.as_slice(), value.as_slice())))
        .transact()
        .await?;

    let large_set_gas = wrap_once(&user, &underlying, &wrap_id, wrapped.id()).await?;
    assert!(large_set_gas < Gas::from_tgas(20).as_gas(), "Large-set callback used {large_set_gas} gas");
    assert!(large_set_gas <= small_set_gas + Gas::from_tgas(2).as_gas(), "Callback grew from {small_set_gas} to {large_set_gas} gas");
    assert_eq!(balance(&underlying, user.id()).await?, 0);
    assert_eq!(balance(&wrapped, user.id()).await?, 18);
    assert_eq!(balance(&underlying, &wrap_id).await?, 200);
    assert_eq!(balance(&wrapped, &wrap_id).await?, 82);
    eprintln!("on_swap_complete gas: one wrapped token {small_set_gas}, {} wrapped tokens {large_set_gas}", wrapped_ids.len());

    let result = user
        .call(wrapped.id(), "ft_transfer_call")
        .args_json(json!({ "receiver_id": wrap_id, "amount": "1", "memo": null, "msg": r#"{"type":"unwrap","min_amount_out":"9"}"# }))
        .deposit(NearToken::from_yoctonear(1))
        .max_gas()
        .transact()
        .await?;
    assert!(result.receipt_failures().is_empty(), "Unwrap receipts failed: {result:?}");
    assert_eq!(result.into_result()?.json::<U128>()?.0, 1);
    assert_eq!(balance(&underlying, user.id()).await?, 9);
    assert_eq!(balance(&wrapped, user.id()).await?, 17);
    assert_eq!(balance(&wrapped, &wrap_id).await?, 83);
    let withdrawn: bool = root
        .call(&wrap_id, "withdraw_fees")
        .args_json(json!({ "receiver_id": root.id(), "amount": "21" }))
        .deposit(NearToken::from_yoctonear(1))
        .max_gas()
        .transact()
        .await?
        .into_result()?
        .json()?;
    assert!(withdrawn);
    assert_eq!(balance(&underlying, root.id()).await?, 821);
    assert_eq!(balance(&underlying, &wrap_id).await?, 170);
    Ok(())
}
