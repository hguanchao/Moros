//! `support::version` 的公开行为测试（对应原 `version.ts`）。

use moros_core::support::version::VERSION;

#[test]
fn version_comes_from_cargo_package_version() {
    assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    assert!(!VERSION.is_empty());
}
