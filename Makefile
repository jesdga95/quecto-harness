.PHONY: app test check fmt

# The app and its DMG, written to target/bundle.
app:
	tools/bundle

test:
	tools/cargo test --manifest-path server/Cargo.toml --workspace
	tools/cargo test --manifest-path app/Cargo.toml --workspace --exclude day
	tools/cargo test --manifest-path app/Cargo.toml -p text --features headless --test layout
	app/crates/day/run

check:
	tools/cargo fmt --manifest-path server/Cargo.toml --all --check
	tools/cargo fmt --manifest-path app/Cargo.toml --all --check
	tools/cargo clippy --manifest-path server/Cargo.toml --workspace --all-targets
	tools/cargo clippy --manifest-path app/Cargo.toml --workspace --all-targets

fmt:
	tools/cargo fmt --manifest-path server/Cargo.toml --all
	tools/cargo fmt --manifest-path app/Cargo.toml --all
