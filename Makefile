.PHONY: build token_wrap token_wrap_factory mock_ft release token_wrap_release token_wrap_factory_release lint unittest sandbox test clean

build: token_wrap token_wrap_factory

token_wrap:
	$(call build_wasm,token_wrap)

token_wrap_factory:
	$(call build_wasm,token_wrap_factory)

mock_ft:
	$(call build_test_wasm,mock_ft)

release: token_wrap_release token_wrap_factory_release

token_wrap_release:
	$(call build_release_wasm,token_wrap)

token_wrap_factory_release:
	$(call build_release_wasm,token_wrap_factory)

define build_wasm
	@mkdir -p res
	@cargo near build non-reproducible-wasm --manifest-path ./contracts/$(1)/Cargo.toml --locked --no-abi
	@cp target/near/$(1)/$(1).wasm res/$(1).wasm
endef

define build_test_wasm
	@mkdir -p res
	@cargo near build non-reproducible-wasm --manifest-path ./test-contracts/$(1)/Cargo.toml --locked --no-abi
	@cp target/near/$(1)/$(1).wasm res/$(1).wasm
endef

define build_release_wasm
	@mkdir -p res
	@cargo near build reproducible-wasm --manifest-path ./contracts/$(1)/Cargo.toml
	@cp target/near/$(1)/$(1).wasm res/$(1)_release.wasm
endef

lint:
	@cargo fmt --all -- --check
	@cargo clippy --workspace --all-targets --locked -- -D warnings

unittest:
	@cargo test -p token_wrap -p token_wrap_factory -p mock_ft --lib --locked

sandbox: build mock_ft
	@cargo test -p token_wrap_workspace_tests --locked

test: unittest sandbox

clean:
	@cargo clean
	@rm -rf res
