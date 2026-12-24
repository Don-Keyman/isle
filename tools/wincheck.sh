#!/usr/bin/env bash
# Type-check the Windows crate from Linux. std is built from source for the target (this needs the
# rust-src component), with the nightly-only -Zbuild-std flag, hence RUSTC_BOOTSTRAP.
# This checks types only; it cannot link or run. Real builds happen on Windows.
cd "$(git rev-parse --show-toplevel)"
RUSTC_BOOTSTRAP=1 exec cargo check -Zbuild-std --target x86_64-pc-windows-gnu -p isle-win "$@"
