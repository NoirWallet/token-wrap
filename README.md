# Token Wrap

Two NEAR contracts: `token_wrap_factory` publishes shared global code and creates
keyless `token_wrap` subaccounts. Each wrap exchanges one underlying NEP-141
token against multiple wrapped NEP-141 tokens at owner-configured rates,
with independent owner, token addresses, and liquidity accounting.

## Build and initialize

```sh
make build
```

This requires `cargo-near` and builds optimized WASM with `cargo near`.
The build produces `res/token_wrap_factory.wasm` and `res/token_wrap.wasm`.
For reproducible release artifacts, commit the complete source tree, ensure
Docker is available, and run `make release`. This uses the pinned `cargo-near`
container and writes `res/token_wrap_release.wasm` and
`res/token_wrap_factory_release.wasm`.

Deploy the factory as an ordinary contract and initialize it from the factory
account in the same transaction:

```json
{"admin_id":"admin.near"}
```

The factory uses `near-plugins` access control. `admin_id` starts as its super
admin and has the `Admin` role. Accounts with that role call `publish_wrap_code`
with raw `token_wrap.wasm` bytes as the call input, not JSON. Attach at least
`WASM byte length * storage byte cost * 10` yoctoNEAR. `get_latest_wrap_code_hash` returns the published code hash. The published hash changes
only after the global deployment succeeds; a failed publication refunds the
deposit.

The factory itself is upgraded through the plugin's `up_stage_code` and
`up_deploy_code`. `Admin` can stage and deploy; the super admin can delegate
those permissions through `CodeStager` and `CodeDeployer` roles. The current
`migrate_state` supports same-layout upgrades. Publishing a new global hash
does not switch existing wraps automatically; each owner can upgrade their wrap.

Only accounts with the `Admin` or `WrapCreator` role can call `create_wrap`.
The super admin can grant `WrapCreator` through the plugin's ACL methods. Pass
a single account-label prefix, the underlying FT account ID, one or more
`wrapped_token_ids`, the expected published hash, an `operators` array, and
optionally an `owner_id` for the new wrap's owner:

```json
{"prefix":"stable","underlying_token_id":"token.near","wrapped_token_ids":["wrapped-a.near","wrapped-b.near"],"expected_code_hash":"<hash from get_latest_wrap_code_hash>","operators":["operator.near"]}
```

Attach enough NEAR to fund the new account and its storage; the factory does
not enforce a minimum. The full attached deposit funds `stable.<factory>`.
The factory creates the account, attaches the global code by hash, and calls
`new` in one batch.
If `owner_id` is omitted, the caller becomes that wrap's owner. The factory
does not store created account IDs. Reusing a prefix fails at account creation.
On failure, the factory refunds the full creation deposit to the caller.

Each wrap account needs enough NEAR for the 1 yoctoNEAR attached to its outgoing
`ft_transfer` calls. Register it with every configured FT contract before funding it, and
register swap recipients with the output FT contract.

Before swapping, the owner calls `sync_token_decimals` for each token with
`{"token_id":"token.near"}` and exactly 1 yoctoNEAR. The wrap reads
`ft_metadata().decimals` and returns the stored precision. Repeated calls
return the existing precision. `get_state` shows the synced values in
`token_decimals`.

## Use

Any account can supply shared liquidity by calling any configured token's
`ft_transfer_call` with the contract account as `receiver_id`, a raw-unit
`amount`, and `msg: "{\"type\":\"deposit\"}"`. Deposits are not tracked by sender; the owner
or an operator can withdraw them. Plain `ft_transfer` does not call
`ft_on_transfer`, so direct transfers to a wrap are not recorded as available
liquidity and cannot be withdrawn through this contract. Deposits and swaps
attach 1 yoctoNEAR to the FT contract's `ft_transfer_call`.

To exchange underlying for a wrapped token, the user calls the underlying
token's `ft_transfer_call` with `receiver_id` set to the wrap account and
`msg: "{\"type\":\"wrap\",\"wrapped_token_id\":\"wrapped-a.near\",\"min_amount_out\":\"100\"}"`.
To exchange any wrapped token back to underlying, call that wrapped token's
`ft_transfer_call` with `msg: "{\"type\":\"unwrap\",\"min_amount_out\":\"100\"}"`. Direct wrapped-to-wrapped
swaps are not supported. The contract sends the net output to `sender_id`.
Swaps require both precisions to be synced. Unsupported tokens, invalid
messages or targets, and insufficient output liquidity also fail
`ft_on_transfer` with a reason in that receipt. The input
token's standard `ft_resolve_transfer` then refunds the transfer. If the
outgoing `ft_transfer` fails, the swap callback restores its accounting and
returns the full input amount for the same refund path. The final
`ft_transfer_call` result may still be successful with zero tokens used; inspect
the inner receipt to see the rejection reason. The incoming amount
is never available for withdrawal until the outgoing transfer succeeds.

The owner calls `set_swap_ratio` with exactly 1 yoctoNEAR to set the ratio for
a wrapped token. Pass positive integers as strings in whole-token units.

```json
{"wrapped_token_id":"wrapped-a.near","underlying_units":"100","wrapped_units":"75"}
```

This sets 100 underlying tokens per 75 wrapped tokens before fees. Unwrap uses
the reciprocal rate. Conversion adjusts for both token precisions and rounds
down to the output token's smallest unit. Swaps that round to zero are rejected.
`get_state().swap_ratios` shows the effective ratio for each pair, which
defaults to 1:1.

The owner can call `set_fee_schedule` with exactly 1 yoctoNEAR to set up to
16 tiers. The first tier whose inclusive `up_to` bound covers the gross
underlying amount sets the rate for the entire swap. List the bounds in
increasing order as raw underlying amounts and end with `null` for the
unbounded tier. Rates are integers from 0 to 9,999 basis points. For an
underlying token with 6 decimals, this sets the 100, 10,000, and 100,000 thresholds.

```json
{"tiers":[{"up_to":"100000000","bps":1},{"up_to":"10000000000","bps":2},{"up_to":"100000000000","bps":3},{"up_to":null,"bps":5}]}
```

The default schedule is empty. Pass `{"tiers":[]}` to disable fees. Fees
are collected in the underlying token. Wrap deducts the fee before converting.
Unwrap converts to the gross underlying amount before deducting the fee. A
positive fee rate charges at least one underlying raw unit. A swap whose fee
would consume the full amount is rejected and refunded. Unwrap requires enough
underlying liquidity to cover the gross output.

Call `quote_swap` with `input_token_id`, `output_token_id`, and raw-unit
`amount` to obtain `amount_out`, `fee_amount`, and `fee_token_id`.
The quote fails if the current available output liquidity is insufficient.
The swap checks liquidity again at execution.
Wrap and unwrap messages require a positive `min_amount_out`. Pass the
minimum net output as a decimal string in the output token's smallest unit.
A swap below that minimum is rejected and refunded.

The owner can withdraw to any receiver. Operators can withdraw only to
accounts in `get_state().withdraw_receivers`. This list starts empty on
new wraps and wraps upgraded from versions without a receiver list.

To approve a receiver for operators, the owner calls `set_withdraw_receiver` with
`{"receiver_id":"owner.near","enabled":true}` and exactly 1 yoctoNEAR.
Set `enabled` to `false` to remove a receiver.

The owner or an operator calls `withdraw` with exactly 1 yoctoNEAR.

```json
{"token_id":"token.near","receiver_id":"owner.near","amount":"100"}
```

Only settled, available liquidity can be withdrawn. A failed FT transfer
restores that liquidity. The owner can withdraw settled underlying fees
from `get_state().fee_accounting.available` by calling `withdraw_fees` with
`receiver_id`, a raw-unit `amount`, and exactly 1 yoctoNEAR.
The owner can add or remove operators by calling `set_operator` with
`{"operator_id":"operator.near","enabled":true}` or
`{"operator_id":"operator.near","enabled":false}` and exactly 1 yoctoNEAR.
The owner manages wrapped tokens with `set_wrapped_token` and exactly 1
yoctoNEAR, for example `{"token_id":"wrapped-c.near","enabled":true}`.
After adding a wrapped token, call `sync_token_decimals` before enabling swaps
for that pair. A wrapped token can be removed only after its tracked balance
is withdrawn and all pending transfers have settled. Removal clears its
stored decimals and swap ratio.
The owner can call `transfer_ownership` with a
`new_owner_id` and exactly 1 yoctoNEAR to assign a new owner. The owner can
also call `set_paused` with `{"paused":true}` or `{"paused":false}` and exactly
1 yoctoNEAR. While paused, new deposits and swaps fail with a reason; the input
token's resolver refunds them. Existing transfers still settle, and authorized
withdrawals remain available.
Ownership transfer preserves the operators and withdrawal receivers.
The new owner can remove either.
`get_state` returns the owner, operators, underlying token, a map of wrapped
token IDs to available/in-flight amounts, underlying accounting, pause status,
and upgrade status. All amounts are JSON decimal strings. Each
wrap keeps an empty SDK root state and stores its data under fixed storage keys
and one accounting key per wrapped token.

## Upgrade a wrap

After an admin publishes new global code, the wrap owner calls
`upgrade_to_latest` with exactly 1 yoctoNEAR and the expected hash from the
factory's `get_latest_wrap_code_hash` view:

```json
{"expected_code_hash":"<published hash>"}
```

Pause the wrap and wait for pending swaps to settle before upgrading. The wrap
must have no pending swaps or withdrawals. It checks the factory's
current hash, then switches its own code reference and validates the stored
state in one batch. A failed hash check or code switch unlocks the old code
for another attempt. While an upgrade is pending, incoming FT transfers fail
and are refunded by the input token's resolver; withdrawals are rejected. The pause state remains set
after upgrading until the owner resumes transfers. When upgrading from a version
without decimal conversion, sync both tokens in each pair before resuming swaps.
The upgrade preserves existing balances. When upgrading or rolling back, use
code that supports decimal conversion and any swap ratios in use. Future wrap
code must retain `validate_upgrade` and `on_upgrade_complete`. Changes to stored
state still require an explicit migration.

## Verify

```sh
make unittest
make lint
make sandbox
```

`make sandbox` builds the production WASM and a test-only NEP-141 token, then
runs near-workspaces against a local NEAR sandbox. The callback gas test uses
maximum-length token and user account IDs with 513 wrapped tokens. If the
sandbox binary is already installed, set `NEAR_SANDBOX_BIN_PATH` to its path.
