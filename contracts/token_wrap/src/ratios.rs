use primitive_types::U512;

use super::*;

const SWAP_RATIO_PREFIX: &[u8] = b"swap_ratio:";

#[near(serializers = [borsh, json])]
pub struct SwapRatio {
    #[serde_as(as = "DisplayFromStr")]
    pub underlying_units: u128,
    #[serde_as(as = "DisplayFromStr")]
    pub wrapped_units: u128,
}

impl Default for SwapRatio {
    fn default() -> Self {
        Self { underlying_units: 1, wrapped_units: 1 }
    }
}

impl SwapRatio {
    pub(super) fn convert(&self, amount: u128, input_decimals: u8, output_decimals: u8, input_is_underlying: bool) -> u128 {
        let (input_units, output_units) =
            if input_is_underlying { (self.underlying_units, self.wrapped_units) } else { (self.wrapped_units, self.underlying_units) };
        // The intermediate can hold two u128 factors and a decimal factor of up to 10^38.
        let mut numerator = U512::from(amount) * U512::from(output_units);
        let mut denominator = U512::from(input_units);
        let decimal_difference = u32::from(input_decimals.abs_diff(output_decimals));
        let factor = U512::from(10u128.checked_pow(decimal_difference).expect("Token decimal difference exceeds 38"));
        if output_decimals >= input_decimals {
            numerator *= factor;
        } else {
            denominator *= factor;
        }
        let converted: u128 = (numerator / denominator).try_into().expect("Converted amount exceeds u128");
        assert!(converted > 0, "Converted amount must be positive");
        converted
    }
}

#[near]
impl Contract {
    #[payable]
    pub fn set_swap_ratio(&mut self, wrapped_token_id: AccountId, underlying_units: U128, wrapped_units: U128) {
        assert_one_yocto();
        assert_eq!(env::predecessor_account_id(), self.owner_id(), "Only owner may configure swap ratios");
        assert!(!self.is_upgrading(), "Wrap upgrade is pending");
        assert!(self.wrapped_token_ids().contains(&wrapped_token_id), "Wrapped token is not configured");
        assert!(underlying_units.0 > 0 && wrapped_units.0 > 0, "Swap ratio units must be positive");
        storage_write(&swap_ratio_key(&wrapped_token_id), &SwapRatio { underlying_units: underlying_units.0, wrapped_units: wrapped_units.0 });
    }
}

impl Contract {
    pub(super) fn swap_ratio(&self, wrapped_token_id: &AccountId) -> SwapRatio {
        storage_read_optional(&swap_ratio_key(wrapped_token_id)).unwrap_or_default()
    }
}

pub(super) fn swap_ratio_key(wrapped_token_id: &AccountId) -> Vec<u8> {
    [SWAP_RATIO_PREFIX, wrapped_token_id.as_bytes()].concat()
}
