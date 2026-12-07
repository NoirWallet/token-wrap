#[allow(unused_imports, reason = "ABI schema generation uses serde for the optional field default")]
use near_sdk::serde;

use super::*;

const FEE_SCHEDULE_KEY: &[u8] = b"fee_schedule";
const FEE_ACCOUNTING_KEY: &[u8] = b"fee_accounting";
const BPS_DENOMINATOR: u128 = 10_000;
const MAX_FEE_TIERS: usize = 16;

#[near(serializers = [borsh, json])]
pub struct FeeTier {
    #[serde_as(as = "Option<DisplayFromStr>")]
    pub up_to: Option<u128>,
    pub bps: u16,
}

#[near]
impl Contract {
    #[payable]
    pub fn set_fee_schedule(&mut self, tiers: Vec<FeeTier>) {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may configure fees");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(tiers.len() <= MAX_FEE_TIERS, "Too many fee tiers");
        let Some((last, bounded)) = tiers.split_last() else {
            env::storage_remove(FEE_SCHEDULE_KEY);
            return;
        };
        assert!(last.up_to.is_none(), "The final fee tier must have no upper bound");
        assert!(tiers.iter().all(|tier| u128::from(tier.bps) < BPS_DENOMINATOR), "Fee must be below 10000 bps");
        let mut previous = 0;
        for tier in bounded {
            let upper = tier.up_to.expect("Only the final fee tier may have no upper bound");
            assert!(upper > previous, "Fee tier upper bounds must be strictly increasing");
            previous = upper;
        }
        // Allocate the fixed-size balance before any swap callback can credit fees.
        if !env::storage_has_key(FEE_ACCOUNTING_KEY) {
            storage_write(FEE_ACCOUNTING_KEY, &TokenAccounting::default());
        }
        storage_write(FEE_SCHEDULE_KEY, &tiers);
    }

    #[payable]
    pub fn withdraw_fees(&mut self, receiver_id: AccountId, amount: U128) -> Promise {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may withdraw fees");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(amount.0 > 0, "Amount must be positive");
        let mut fees = self.fee_accounting();
        assert!(fees.available >= amount.0, "Insufficient available fees");
        fees.reserve_out(amount.0);
        storage_write(FEE_ACCOUNTING_KEY, &fees);
        ext_ft_core::ext(self.underlying_token_id())
            .with_attached_deposit(NearToken::from_yoctonear(1))
            .with_static_gas(GAS_FT_TRANSFER)
            .ft_transfer(receiver_id, amount, None)
            .then(Self::ext(env::current_account_id()).with_static_gas(GAS_CALLBACK).on_fee_withdraw_complete(amount))
    }

    #[private]
    pub fn on_fee_withdraw_complete(&mut self, amount: U128) -> bool {
        let success = is_promise_success();
        let mut fees = self.fee_accounting();
        fees.finish_out(amount.0, success);
        storage_write(FEE_ACCOUNTING_KEY, &fees);
        success
    }
}

impl Contract {
    pub(super) fn fee_schedule(&self) -> Vec<FeeTier> {
        storage_read_optional(FEE_SCHEDULE_KEY).unwrap_or_default()
    }

    pub(super) fn fee_accounting(&self) -> TokenAccounting {
        storage_read_optional(FEE_ACCOUNTING_KEY).unwrap_or_default()
    }

    pub(super) fn credit_fee(&self, amount: u128) {
        let mut fees = self.fee_accounting();
        fees.available += amount;
        storage_write(FEE_ACCOUNTING_KEY, &fees);
    }

    pub(super) fn swap_amounts(&self, input_token_id: &AccountId, output_token_id: &AccountId, amount: u128, input_is_underlying: bool) -> SwapAmounts {
        let decimals = self.token_decimals();
        let input_decimals = *decimals.get(input_token_id).unwrap_or_else(|| panic!("Token decimals are not synced: {input_token_id}"));
        let output_decimals = *decimals.get(output_token_id).unwrap_or_else(|| panic!("Token decimals are not synced: {output_token_id}"));
        let gross_underlying = if input_is_underlying { amount } else { convert_amount(amount, input_decimals, output_decimals) };
        let mut fee_amount = calculate_fee(gross_underlying, &self.fee_schedule());
        if input_is_underlying && input_decimals > output_decimals && fee_amount > 0 {
            let factor = decimal_factor(input_decimals - output_decimals);
            fee_amount = (fee_amount - fee_amount % factor).max(factor);
        }
        assert!(gross_underlying > fee_amount, "Amount must exceed the fee");
        let net_underlying = gross_underlying - fee_amount;
        if input_is_underlying {
            let amount_out = convert_amount(net_underlying, input_decimals, output_decimals);
            SwapAmounts { amount_out, fee_amount, reserved_out: amount_out }
        } else {
            SwapAmounts { amount_out: net_underlying, fee_amount, reserved_out: gross_underlying }
        }
    }
}

fn calculate_fee(amount: u128, tiers: &[FeeTier]) -> u128 {
    let Some(tier) = tiers.iter().find(|tier| tier.up_to.is_none_or(|upper| amount <= upper)) else {
        return 0;
    };
    let bps = u128::from(tier.bps);
    if bps == 0 {
        return 0;
    }
    // Split the multiplication to keep maximum-size amounts within u128.
    let fee = (amount / BPS_DENOMINATOR) * bps + (amount % BPS_DENOMINATOR) * bps / BPS_DENOMINATOR;
    fee.max(1)
}
