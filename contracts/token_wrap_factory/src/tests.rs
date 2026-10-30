use super::*;
use near_sdk::{
    PromiseResult,
    mock::MockAction,
    test_utils::{VMContextBuilder, get_created_receipts},
    testing_env,
};

fn id(value: &str) -> AccountId {
    value.parse().unwrap()
}

fn wrapped_ids(values: &[&str]) -> BTreeSet<AccountId> {
    values.iter().map(|value| id(value)).collect()
}

fn context(predecessor: &str, deposit: u128, input: &[u8], results: Vec<PromiseResult>) {
    let mut builder = VMContextBuilder::new();
    builder
        .current_account_id(id("factory.testnet"))
        .predecessor_account_id(id(predecessor))
        .signer_account_id(id(predecessor))
        .attached_deposit(NearToken::from_yoctonear(deposit))
        .account_balance(NearToken::from_near(100))
        .prepaid_gas(Gas::from_tgas(300));
    let mut vm_context = builder.build();
    vm_context.input = input.to_vec().into();
    testing_env!(vm_context, near_sdk::test_vm_config(), near_sdk::RuntimeFeesConfig::test(), Default::default(), results);
}

fn factory() -> Contract {
    context("factory.testnet", 0, &[], vec![]);
    let factory = Contract::new(id("admin.testnet"));
    assert!(factory.acl_is_super_admin(id("admin.testnet")));
    assert!(factory.acl_has_role(Role::Admin.into(), id("admin.testnet")));
    factory
}

fn code_hash() -> Base58CryptoHash {
    [7; 32].into()
}

fn published_factory() -> Contract {
    let mut factory = factory();
    factory.latest_wrap_code_hash = Some(code_hash());
    factory
}

fn transfers() -> Vec<(AccountId, u128)> {
    get_created_receipts()
        .into_iter()
        .flat_map(|receipt| {
            receipt.actions.into_iter().filter_map(move |action| match action {
                MockAction::Transfer { deposit, .. } => Some((receipt.receiver_id.clone(), deposit.as_yoctonear())),
                _ => None,
            })
        })
        .collect()
}

#[test]
fn only_admin_can_publish_and_publication_updates_hash_after_success() {
    let mut factory = factory();
    let wasm = b"\0asmtest-bytes";
    let cost = wasm.len() as u128 * env::storage_byte_cost().as_yoctonear() * 10;
    context("other.testnet", cost, wasm, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| factory.publish_wrap_code().detach())).is_err());
    assert!(get_created_receipts().is_empty());

    context("admin.testnet", cost + 100, wasm, vec![]);
    factory.publish_wrap_code().detach();
    assert!(factory.publication_pending);
    assert!(get_created_receipts().iter().any(|receipt| receipt.receiver_id == id("factory.testnet")
        && receipt.actions.iter().any(|action| matches!(action, MockAction::DeployGlobalContract { code, .. } if code == wasm))));

    let hash = Base58CryptoHash::from(env::sha256_array(wasm));
    context("factory.testnet", 0, &[], vec![PromiseResult::Successful(vec![])]);
    assert!(factory.on_wrap_code_published(hash, id("admin.testnet"), U128(cost + 100), U128(cost)));
    assert_eq!(factory.get_latest_wrap_code_hash(), Some(hash));
    assert_eq!(transfers(), vec![(id("admin.testnet"), 100)]);
}

#[test]
fn plugin_roles_control_factory_code_staging_and_deployment() {
    let mut factory = factory();
    let code = b"\0asmfactory-upgrade";
    context("other.testnet", 0, code, vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| factory.up_stage_code())).is_err());

    context("admin.testnet", 0, &[], vec![]);
    assert_eq!(factory.acl_grant_role(Role::CodeStager.into(), id("stager.testnet")), Some(true));
    assert_eq!(factory.acl_grant_role(Role::CodeDeployer.into(), id("deployer.testnet")), Some(true));
    context("stager.testnet", 0, code, vec![]);
    factory.up_stage_code();
    let hash = factory.up_staged_code_hash().expect("Code was not staged");

    context("stager.testnet", 0, &[], vec![]);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| factory.up_deploy_code(hash.clone(), None).detach())).is_err());
    context("deployer.testnet", 0, &[], vec![]);
    factory.up_deploy_code(hash, None).detach();
    assert!(get_created_receipts().iter().any(|receipt| {
        receipt.receiver_id == id("factory.testnet")
            && receipt.actions.iter().any(|action| matches!(action, MockAction::DeployContract { code: deployed, .. } if deployed == code))
    }));
}

#[test]
fn migration_preserves_factory_configuration_and_roles() {
    let mut factory = published_factory();
    context("admin.testnet", 0, &[], vec![]);
    assert_eq!(factory.acl_grant_role(Role::CodeStager.into(), id("stager.testnet")), Some(true));
    env::state_write(&factory);
    context("factory.testnet", 0, &[], vec![]);
    let migrated = Contract::migrate_state();
    assert_eq!(migrated.get_latest_wrap_code_hash(), Some(code_hash()));
    assert!(migrated.acl_has_role(Role::Admin.into(), id("admin.testnet")));
    assert!(migrated.acl_has_role(Role::CodeStager.into(), id("stager.testnet")));
    assert!(!migrated.acl_has_role(Role::WrapCreator.into(), id("stager.testnet")));
}

#[test]
fn failed_publication_keeps_previous_hash_and_refunds_deposit() {
    let mut factory = published_factory();
    let wasm = b"\0asmanother-version";
    let cost = wasm.len() as u128 * env::storage_byte_cost().as_yoctonear() * 10;
    context("admin.testnet", cost + 50, wasm, vec![]);
    factory.publish_wrap_code().detach();
    context("factory.testnet", 0, &[], vec![PromiseResult::Failed]);
    assert!(!factory.on_wrap_code_published(Base58CryptoHash::from(env::sha256_array(wasm)), id("admin.testnet"), U128(cost + 50), U128(cost)));
    assert!(!factory.publication_pending);
    assert_eq!(factory.latest_wrap_code_hash, Some(code_hash()));
    assert_eq!(transfers(), vec![(id("admin.testnet"), cost + 50)]);
}

#[test]
fn privileged_creation_uses_requested_prefix_and_global_code() {
    let mut factory = published_factory();
    let deposit = NearToken::from_near(1).as_yoctonear();
    context("admin.testnet", deposit, &[], vec![]);
    factory
        .create_wrap(
            "stable".to_string(),
            id("underlying.testnet"),
            wrapped_ids(&["wrapped.testnet", "wrapped2.testnet"]),
            code_hash(),
            None,
            BTreeSet::from([id("operator.testnet")]),
        )
        .detach();
    let wrap_id = id("stable.factory.testnet");
    let receipts = get_created_receipts();
    let receipt = receipts.iter().find(|receipt| receipt.receiver_id == wrap_id).expect("Missing wrap creation receipt");
    assert!(receipt.actions.iter().any(|action| matches!(action, MockAction::CreateAccount { .. })));
    assert!(receipt.actions.iter().any(|action| matches!(action, MockAction::UseGlobalContract { .. })));
    assert!(receipt.actions.iter().any(|action| matches!(action, MockAction::Transfer { deposit: sent, .. } if sent.as_yoctonear() == deposit)));
    assert!(receipt.actions.iter().any(|action| {
        let MockAction::FunctionCallWeight { method_name, args, .. } = action else { return false };
        method_name == b"new"
            && near_sdk::serde_json::from_slice::<near_sdk::serde_json::Value>(args).is_ok_and(|args| {
                args["owner_id"] == "admin.testnet"
                    && args["operators"] == near_sdk::serde_json::json!(["operator.testnet"])
                    && args["underlying_token_id"] == "underlying.testnet"
                    && args["wrapped_token_ids"] == near_sdk::serde_json::json!(["wrapped.testnet", "wrapped2.testnet"])
            })
    }));

    context("factory.testnet", 0, &[], vec![PromiseResult::Successful(vec![])]);
    assert_eq!(factory.on_wrap_created(wrap_id.clone(), id("admin.testnet"), U128(deposit)), Some(wrap_id));
    assert!(get_created_receipts().is_empty());
}

#[test]
fn specified_owner_becomes_wrap_owner() {
    let mut factory = published_factory();
    context("admin.testnet", 0, &[], vec![]);
    factory
        .create_wrap(
            "delegated".to_string(),
            id("underlying.testnet"),
            wrapped_ids(&["wrapped.testnet"]),
            code_hash(),
            Some(id("owner.testnet")),
            BTreeSet::new(),
        )
        .detach();
    assert!(get_created_receipts().iter().any(|receipt| {
        receipt.receiver_id == id("delegated.factory.testnet")
            && receipt.actions.iter().any(|action| {
                let MockAction::FunctionCallWeight { method_name, args, .. } = action else { return false };
                method_name == b"new"
                    && near_sdk::serde_json::from_slice::<near_sdk::serde_json::Value>(args).is_ok_and(|args| args["owner_id"] == "owner.testnet")
            })
    }));
}

#[test]
fn delegated_creator_can_create_but_unprivileged_account_cannot() {
    let mut factory = published_factory();
    let deposit = NearToken::from_millinear(50).as_yoctonear();
    context("other.testnet", deposit, &[], vec![]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            factory.create_wrap("other".to_string(), id("underlying.testnet"), wrapped_ids(&["wrapped.testnet"]), code_hash(), None, BTreeSet::new()).detach();
        }))
        .is_err()
    );
    assert!(get_created_receipts().is_empty());

    context("admin.testnet", 0, &[], vec![]);
    assert_eq!(factory.acl_grant_role(Role::WrapCreator.into(), id("creator.testnet")), Some(true));
    context("creator.testnet", deposit, &[], vec![]);
    factory.create_wrap("delegated".to_string(), id("underlying.testnet"), wrapped_ids(&["wrapped.testnet"]), code_hash(), None, BTreeSet::new()).detach();
    assert!(get_created_receipts().iter().any(|receipt| receipt.receiver_id == id("delegated.factory.testnet")));
}

#[test]
fn failed_creation_refunds_full_deposit() {
    let mut factory = published_factory();
    let deposit = NearToken::from_near(1).as_yoctonear();
    context("admin.testnet", deposit, &[], vec![]);
    factory
        .create_wrap(
            "duplicate".to_string(),
            id("underlying.testnet"),
            wrapped_ids(&["wrapped.testnet"]),
            code_hash(),
            Some(id("owner.testnet")),
            BTreeSet::new(),
        )
        .detach();
    context("factory.testnet", 0, &[], vec![PromiseResult::Failed]);
    assert_eq!(factory.on_wrap_created(id("duplicate.factory.testnet"), id("admin.testnet"), U128(deposit)), None);
    assert_eq!(transfers(), vec![(id("admin.testnet"), deposit)]);
}

#[test]
fn invalid_creation_arguments_create_no_account() {
    let mut factory = factory();
    let deposit = NearToken::from_near(1).as_yoctonear();
    context("admin.testnet", deposit, &[], vec![]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            factory.create_wrap("valid".to_string(), id("underlying.testnet"), wrapped_ids(&["wrapped.testnet"]), code_hash(), None, BTreeSet::new()).detach();
        }))
        .is_err()
    );

    factory.latest_wrap_code_hash = Some(code_hash());
    for prefix in ["", "two.labels", "UPPERCASE"] {
        context("admin.testnet", deposit, &[], vec![]);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                factory
                    .create_wrap(prefix.to_string(), id("underlying.testnet"), wrapped_ids(&["wrapped.testnet"]), code_hash(), None, BTreeSet::new())
                    .detach();
            }))
            .is_err()
        );
        assert!(get_created_receipts().is_empty());
    }

    context("admin.testnet", deposit, &[], vec![]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            factory
                .create_wrap("valid".to_string(), id("underlying.testnet"), wrapped_ids(&["wrapped.testnet"]), [8; 32].into(), None, BTreeSet::new())
                .detach();
        }))
        .is_err()
    );
    assert!(get_created_receipts().is_empty());

    for (underlying, wrapped) in
        [("underlying.testnet", "underlying.testnet"), ("valid.factory.testnet", "wrapped.testnet"), ("underlying.testnet", "valid.factory.testnet")]
    {
        context("admin.testnet", deposit, &[], vec![]);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                factory.create_wrap("valid".to_string(), id(underlying), wrapped_ids(&[wrapped]), code_hash(), None, BTreeSet::new()).detach();
            }))
            .is_err()
        );
        assert!(get_created_receipts().is_empty());
    }

    context("admin.testnet", deposit, &[], vec![]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            factory.create_wrap("valid".to_string(), id("underlying.testnet"), BTreeSet::new(), code_hash(), None, BTreeSet::new()).detach();
        }))
        .is_err()
    );
    assert!(get_created_receipts().is_empty());

    context("admin.testnet", 0, &[], vec![]);
    assert_eq!(factory.acl_grant_role(Role::WrapCreator.into(), id("valid.factory.testnet")), Some(true));
    context("valid.factory.testnet", deposit, &[], vec![]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            factory.create_wrap("valid".to_string(), id("underlying.testnet"), wrapped_ids(&["wrapped.testnet"]), code_hash(), None, BTreeSet::new()).detach();
        }))
        .is_err()
    );
    assert!(get_created_receipts().is_empty());
}

#[test]
fn creation_has_no_factory_funding_minimum() {
    let mut factory = published_factory();
    context("admin.testnet", 0, &[], vec![]);
    factory.create_wrap("valid".to_string(), id("underlying.testnet"), wrapped_ids(&["wrapped.testnet"]), code_hash(), None, BTreeSet::new()).detach();
    assert!(get_created_receipts().iter().any(|receipt| receipt.receiver_id == id("valid.factory.testnet")));
}
