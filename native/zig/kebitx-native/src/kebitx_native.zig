//! kebitx-native: the C ABI of kebitx's native kernel, built by Zig as a static
//! library for the target Cargo builds for. Rust's `kebitx-native` crate is the
//! only caller. Its kernels are in C (`native/c`), and Zig is their compiler.

/// The ABI version: Rust checks it at start-up.
export fn kebitx_native_abi() c_uint {
    return 5;
}
