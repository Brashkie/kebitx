//! kebitx-native: the optional native kernel, kebitx's own code in C, built by
//! Zig, measured against the Rust it replaces and kept only where it is faster:
//! the checksums of worlds, with the processor's own instructions, and the
//! DEFLATE compressor, the same steps as the Rust with no bounds to check, about
//! a tenth faster. PNG unfiltering was in Zig until the Rust caught up with it.
//!
//! Built only with the `native` feature (Zig 0.14 builds it for the target).
//! Without it each kernel answers that it is not there, and the caller uses its
//! Rust. Either way the bytes are the same: `kebitx-core`'s tests compare them.
//!
//! With `native`, this is the second crate of the workspace with `unsafe`
//! (after `kebitx-ffi`), only at the boundary below; every block says why it
//! holds.

#![cfg_attr(not(feature = "native"), forbid(unsafe_code))]
#![cfg_attr(feature = "native", deny(unsafe_op_in_unsafe_fn))]

/// Whether the native kernel is built in.
pub const AVAILABLE: bool = cfg!(feature = "native");

#[cfg(feature = "native")]
mod sys {
    use std::ffi::{c_int, c_uint};

    extern "C" {
        pub fn kebitx_native_abi() -> c_uint;
        pub fn kebitx_native_adler32(data: *const u8, size: usize, out: *mut u32) -> c_int;
        pub fn kebitx_native_crc32c(
            state: u32,
            data: *const u8,
            size: usize,
            out: *mut u32,
        ) -> c_int;
        pub fn kebitx_native_deflate_state() -> usize;
        #[allow(clippy::too_many_arguments)]
        pub fn kebitx_native_deflate(
            state: *mut u64,
            data: *const u8,
            len: usize,
            chain: c_uint,
            nice: usize,
            lazy: usize,
            out: *mut u8,
            room: usize,
            written: *mut usize,
        ) -> c_int;
    }

    /// The library this crate was built with is the one it was written for.
    pub fn abi_ok() -> bool {
        // SAFETY: no arguments, no state.
        unsafe { kebitx_native_abi() == 5 }
    }
}

/// Adler-32 in C, with the processor's vectors. `None`: not built with `native`, or a processor
/// without them.
pub fn adler32(data: &[u8]) -> Option<u32> {
    #[cfg(feature = "native")]
    {
        let mut sum = 0;
        // SAFETY: the pointer and the length are a live slice's, which is only read; `sum` lives
        // through the call.
        let done = unsafe { sys::kebitx_native_adler32(data.as_ptr(), data.len(), &mut sum) };
        (done == 1).then_some(sum)
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = data;
        None
    }
}

/// Raw DEFLATE of `data` after what `out` has, as kebitx's Rust writes it with this effort: `chain`,
/// `nice` and `lazy` are `kebitx_core::codec::Effort`'s. False, and `out` as it was: not built with
/// `native`, or (never seen) what it wrote did not fit the room the Rust's bound gives.
pub fn deflate(data: &[u8], chain: usize, nice: usize, lazy: usize, out: &mut Vec<u8>) -> bool {
    #[cfg(feature = "native")]
    {
        use std::cell::RefCell;
        thread_local! {
            /// The compressor's tables, kept from one input to the next as the Rust's are.
            static STATE: RefCell<Box<[u64]>> = RefCell::new(
                // SAFETY: no arguments, no state.
                vec![0; unsafe { sys::kebitx_native_deflate_state() }.div_ceil(8)].into_boxed_slice(),
            );
        }
        let Ok(chain) = u32::try_from(chain) else {
            return false;
        };
        if !sys::abi_ok() {
            return false;
        }
        // stored blocks, as long as what they hold and five bytes each, and room for the rest
        let room = data.len() + data.len() / 2048 + 64;
        out.reserve(room);
        let start = out.len();
        let mut written = 0;
        let done = STATE.with_borrow_mut(|state| {
            // SAFETY: `state` is this thread's, zeroed when it was made, 8-aligned and as long as the
            // kernel asks; `data` is read within its length; the kernel writes `out` only past its
            // length and within the `room` just reserved, and says how much in `written`.
            unsafe {
                sys::kebitx_native_deflate(
                    state.as_mut_ptr(),
                    data.as_ptr(),
                    data.len(),
                    chain,
                    nice,
                    lazy,
                    out.as_mut_ptr().add(start),
                    out.capacity() - start,
                    &mut written,
                )
            }
        });
        if done != 1 || written > out.capacity() - start {
            return false;
        }
        // SAFETY: the kernel wrote these `written` bytes, all within the capacity, just checked.
        unsafe { out.set_len(start + written) };
        true
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = (data, chain, nice, lazy, out);
        false
    }
}

/// CRC-32C in C, with the processor's own instruction, from the state the bytes before left.
/// `None` as `adler32`.
pub fn crc32c(state: u32, data: &[u8]) -> Option<u32> {
    #[cfg(feature = "native")]
    {
        let mut sum = 0;
        // SAFETY: as in `adler32`.
        let done = unsafe { sys::kebitx_native_crc32c(state, data.as_ptr(), data.len(), &mut sum) };
        (done == 1).then_some(sum)
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = (state, data);
        None
    }
}
