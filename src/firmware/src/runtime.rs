//! Microkernel Executable Application Runtimes & Execution Adapters.
//!
//! Provides decoupled execution adapters for the active KRX execution classes:
//! - Class 0 (`Native`): Zero-overhead single-base PIC ARM Thumb-1 machine code.
//! - Class 1 (`Paged`): Demand-paged fixed-window overlay cache with LR-thunking.
//! - `syscall`: Modular per-capability VTables, `ServiceRegistry`, and GOT binder.

#[cfg(feature = "krx_native")]
pub mod background;
#[cfg(feature = "krx_native")]
pub mod fault;
#[cfg(feature = "krx_native")]
pub mod loader;
#[cfg(feature = "krx_native")]
pub mod native_runner;
#[cfg(any(test, feature = "app_hibernation"))]
pub mod swap;
#[cfg(feature = "krx_native")]
pub mod syscall;

pub use crate::data::arena::{
    TRANSIENT_ARENA_BYTES, TRANSIENT_ARENA_WORDS, arena_base_ptr, transient_arena_bytes_mut,
};

#[cfg(feature = "krx_native")]
pub use loader::*;
#[cfg(feature = "krx_native")]
pub use native_runner::*;
#[cfg(any(test, feature = "app_hibernation"))]
pub use swap::*;
#[cfg(feature = "krx_native")]
pub use syscall::*;

/// Read and parse a KRX package header from storage without clobbering live foreground RAM.
///
/// Prefers the dedicated `512 B` `KERNEL_IO_SCRATCH` buffer (strictly disjoint from
/// `TRANSIENT_ARENA`, holding both the header and `KrxSummary` for every standard `.pkg`/`.dmn`/
/// `.svc`/`.drv` package). Falls back to `TRANSIENT_ARENA`'s top scratch tail only for oversized
/// headers when no resident `N1` foreground app is live, preventing live RAM corruption.
pub fn read_krx_summary_in_scratch<D: kernfs::BlockDevice>(
    storage: &mut kernfs::KernFS<'_, D>,
    path: &str,
) -> Result<
    (&'static [u8], &'static kernel::runtime::KrxSummary<'static>),
    kernel::runtime::KrxLaunchError,
> {
    const HDR_RESERVE: usize = kernel::runtime::KrxPreamble::MAX_HEADER_SIZE;
    const SUMMARY_RESERVE: usize =
        (core::mem::size_of::<kernel::runtime::KrxSummary<'static>>() + 7) & !7;
    const _: () = assert!(
        HDR_RESERVE + SUMMARY_RESERVE
            <= crate::data::arena::TRANSIENT_ARENA_BYTES
                - crate::data::arena::TRANSIENT_SCRATCH_OFFSET
    );

    if let Some(staging) = crate::data::arena::try_staging_buf() {
        let disjoint_cap = staging.len().saturating_sub(SUMMARY_RESERVE);
        if disjoint_cap >= kernel::runtime::KrxPreamble::SIZE {
            let (hdr_buf, sum_bytes) = staging.split_at_mut(disjoint_cap);
            let read_len = storage
                .read_file_at(path, 0, hdr_buf)
                .map_err(|e| match e {
                    kernfs::FsError::NotFound => kernel::runtime::KrxLaunchError::FileNotFound,
                    _ => kernel::runtime::KrxLaunchError::ReadFailed,
                })?;
            if read_len >= kernel::runtime::KrxPreamble::SIZE {
                let hdr_len = u16::from_le_bytes([hdr_buf[8], hdr_buf[9]]) as usize;
                if hdr_len >= kernel::runtime::KrxPreamble::SIZE && hdr_len <= read_len {
                    let hdr: &'static [u8] =
                        unsafe { core::slice::from_raw_parts(hdr_buf.as_ptr(), read_len) };
                    let summary_slot = unsafe {
                        &mut *(sum_bytes.as_mut_ptr()
                            as *mut core::mem::MaybeUninit<kernel::runtime::KrxSummary<'static>>)
                    };
                    let summary = kernel::runtime::KrxPreamble::summarize_into(hdr, summary_slot)?;
                    return Ok((hdr, summary));
                }
            }
        }
    }

    // Fallback to `TRANSIENT_ARENA`'s top scratch tail: refuse to clobber a live resident N1 app.
    #[cfg(feature = "krx_native")]
    {
        let fg = native_runner::slot_ref();
        if fg.is_loaded && !fg.is_paged {
            return Err(kernel::runtime::KrxLaunchError::InsufficientRam);
        }
    }
    #[cfg(feature = "krx_paged")]
    native_runner::invalidate_paged_cache();
    let tail = crate::data::arena::scratch_tail_bytes_mut();
    let tail_len = tail.len();
    let (pre_hdr, hdr_buf) = tail.split_at_mut(tail_len - HDR_RESERVE);
    let summary_slot = unsafe {
        &mut *(pre_hdr.as_mut_ptr().add(pre_hdr.len() - SUMMARY_RESERVE)
            as *mut core::mem::MaybeUninit<kernel::runtime::KrxSummary<'static>>)
    };
    let read_len = storage
        .read_file_at(path, 0, hdr_buf)
        .map_err(|e| match e {
            kernfs::FsError::NotFound => kernel::runtime::KrxLaunchError::FileNotFound,
            _ => kernel::runtime::KrxLaunchError::ReadFailed,
        })?;
    let hdr: &'static [u8] = unsafe { core::slice::from_raw_parts(hdr_buf.as_ptr(), read_len) };
    let summary = kernel::runtime::KrxPreamble::summarize_into(hdr, summary_slot)?;
    Ok((hdr, summary))
}

#[cfg(not(feature = "krx_native"))]
pub fn launch_krx_package(
    _path: &str,
    _start_arg: u32,
) -> Result<usize, kernel::runtime::KrxLaunchError> {
    Err(kernel::runtime::KrxLaunchError::UnsupportedProfile)
}

#[cfg(not(feature = "krx_native"))]
pub fn show_launch_error_dialog(_path: &str, _err: kernel::runtime::KrxLaunchError) {}
