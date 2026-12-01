//! Minimal safe wrapper over the PROJ C API (`proj-sys`).
//!
//! The high-level `proj` crate is not used: its `convert` only handles 2D
//! coordinates (z = 0, t = ∞) and can't express time-dependent operations.

use std::ffi::{CStr, CString, c_int};
use std::path::PathBuf;
use std::ptr::NonNull;

use proj_sys as ffi;

/// An owned PROJ context plus the single operation created in it.
///
/// PROJ objects are bound to their context and are not thread-safe, so the
/// pair moves together (`Send`) but is not `Sync`.
pub(crate) struct Operation {
    ctx: NonNull<ffi::PJ_CONTEXT>,
    pj: NonNull<ffi::PJ>,
}

// SAFETY: the PJ and its PJ_CONTEXT are owned exclusively by this struct and are
// only ever used together, from one thread at a time (Operation is !Sync).
unsafe impl Send for Operation {}

pub(crate) struct CreateError {
    pub message: String,
    pub grid_related: bool,
}

impl Operation {
    pub fn new(
        definition: &str,
        search_paths: &[PathBuf],
        network: bool,
    ) -> Result<Self, CreateError> {
        // SAFETY: proj_context_create has no preconditions.
        let ctx = NonNull::new(unsafe { ffi::proj_context_create() }).ok_or(CreateError {
            message: "failed to allocate PROJ context".into(),
            grid_related: false,
        })?;
        let ctx_guard = ContextGuard(ctx);
        // Errors are returned to the caller; don't also print them to stderr.
        // SAFETY: ctx is a valid context.
        unsafe { ffi::proj_log_level(ctx.as_ptr(), ffi::PJ_LOG_LEVEL_PJ_LOG_NONE) };

        if !search_paths.is_empty() {
            set_search_paths(ctx, search_paths);
        }
        if network {
            // SAFETY: ctx is a valid context.
            unsafe { ffi::proj_context_set_enable_network(ctx.as_ptr(), 1) };
        }

        let def = CString::new(definition).map_err(|e| CreateError {
            message: e.to_string(),
            grid_related: false,
        })?;
        // SAFETY: ctx is valid and def is a NUL-terminated string.
        let pj = unsafe { ffi::proj_create(ctx.as_ptr(), def.as_ptr()) };
        let Some(pj) = NonNull::new(pj) else {
            // SAFETY: ctx is valid.
            let errno = unsafe { ffi::proj_context_errno(ctx.as_ptr()) };
            return Err(CreateError {
                message: context_errno_string(ctx, errno),
                grid_related: is_grid_errno(errno),
            });
        };
        std::mem::forget(ctx_guard);
        Ok(Self { ctx, pj })
    }

    /// Transform columnar data in place (forward direction).
    ///
    /// `x`, `y`, `z` must have equal length. `t` is a constant applied to every point.
    /// Points that fail are set to `f64::INFINITY`. Returns the PROJ error message
    /// if any point failed.
    pub fn trans_columns(
        &self,
        x: &mut [f64],
        y: &mut [f64],
        z: &mut [f64],
        t: f64,
    ) -> Option<String> {
        debug_assert!(x.len() == y.len() && y.len() == z.len());
        let n = x.len();
        let stride = size_of::<f64>();
        // SAFETY: each pointer is valid for `n` elements at the given stride.
        unsafe { self.trans_generic(x.as_mut_ptr(), y.as_mut_ptr(), z.as_mut_ptr(), stride, n, t) }
    }

    /// Transform interleaved `[x, y, z]` triples in place (forward direction).
    pub fn trans_xyz(&self, pts: &mut [[f64; 3]], t: f64) -> Option<String> {
        let n = pts.len();
        let base = pts.as_mut_ptr().cast::<f64>();
        // SAFETY: [[f64; 3]] is contiguous; x/y/z start at offsets 0/1/2 with a
        // stride of one triple, and all n triples are in bounds.
        unsafe { self.trans_generic(base, base.add(1), base.add(2), size_of::<[f64; 3]>(), n, t) }
    }

    /// # Safety
    /// `x`, `y`, `z` must each be valid for reads and writes of `n` f64 values
    /// spaced `stride` bytes apart.
    unsafe fn trans_generic(
        &self,
        x: *mut f64,
        y: *mut f64,
        z: *mut f64,
        stride: usize,
        n: usize,
        t: f64,
    ) -> Option<String> {
        if n == 0 {
            return None;
        }
        let mut t = t;
        let pj = self.pj.as_ptr();
        // SAFETY: pj is valid; caller guarantees the coordinate pointers. A
        // length-1 `t` is broadcast to all points and only written after the loop.
        unsafe {
            ffi::proj_errno_reset(pj);
            ffi::proj_trans_generic(
                pj,
                ffi::PJ_DIRECTION_PJ_FWD,
                x,
                stride,
                n,
                y,
                stride,
                n,
                z,
                stride,
                n,
                &raw mut t,
                0,
                1,
            );
        }
        // SAFETY: pj is valid.
        let errno = unsafe { ffi::proj_errno(pj) };
        (errno != 0).then(|| context_errno_string(self.ctx, errno))
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        // SAFETY: both pointers are valid and owned; the PJ must go before its context.
        unsafe {
            ffi::proj_destroy(self.pj.as_ptr());
            ffi::proj_context_destroy(self.ctx.as_ptr());
        }
    }
}

/// PROJ's per-user writable data directory, where downloaded grids are cached
/// and always searched (e.g. `~/.local/share/proj` on Linux).
#[must_use]
pub fn user_writable_directory() -> Option<PathBuf> {
    // SAFETY: a fresh context is created and destroyed here; the returned string
    // is owned by the context and copied before the context is dropped.
    unsafe {
        let ctx = NonNull::new(ffi::proj_context_create())?;
        let _guard = ContextGuard(ctx);
        let dir = ffi::proj_context_get_user_writable_directory(ctx.as_ptr(), 1);
        (!dir.is_null()).then(|| PathBuf::from(CStr::from_ptr(dir).to_string_lossy().into_owned()))
    }
}

/// Destroys a context if operation creation fails part-way.
struct ContextGuard(NonNull<ffi::PJ_CONTEXT>);

impl Drop for ContextGuard {
    fn drop(&mut self) {
        // SAFETY: the context is valid and not shared.
        unsafe { ffi::proj_context_destroy(self.0.as_ptr()) };
    }
}

fn context_errno_string(ctx: NonNull<ffi::PJ_CONTEXT>, errno: c_int) -> String {
    // SAFETY: ctx is valid; PROJ returns a static or context-owned C string.
    let msg = unsafe { ffi::proj_context_errno_string(ctx.as_ptr(), errno) };
    if msg.is_null() {
        format!("PROJ error {errno}")
    } else {
        // SAFETY: non-null, NUL-terminated.
        unsafe { CStr::from_ptr(msg) }
            .to_string_lossy()
            .into_owned()
    }
}

#[allow(clippy::cast_possible_wrap)]
fn is_grid_errno(errno: c_int) -> bool {
    errno == ffi::PROJ_ERR_INVALID_OP_FILE_NOT_FOUND_OR_INVALID as c_int
        || errno == ffi::PROJ_ERR_OTHER_NETWORK_ERROR as c_int
}

/// Prepend `extra` to PROJ's default search paths (setting search paths
/// replaces the defaults, which also hold `proj.db`).
fn set_search_paths(ctx: NonNull<ffi::PJ_CONTEXT>, extra: &[PathBuf]) {
    // SAFETY: proj_info has no preconditions and returns a struct of static strings.
    let info = unsafe { ffi::proj_info() };
    let defaults = if info.searchpath.is_null() {
        String::new()
    } else {
        // SAFETY: non-null, NUL-terminated.
        unsafe { CStr::from_ptr(info.searchpath) }
            .to_string_lossy()
            .into_owned()
    };
    let sep = if cfg!(windows) { ';' } else { ':' };
    let paths: Vec<CString> = extra
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .chain(
            defaults
                .split(sep)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        )
        .filter_map(|s| CString::new(s).ok())
        .collect();
    let ptrs: Vec<*const std::ffi::c_char> = paths.iter().map(|p| p.as_ptr()).collect();
    let count = c_int::try_from(ptrs.len()).unwrap_or(c_int::MAX);
    // SAFETY: ctx is valid; ptrs point to live CStrings for the duration of the call
    // (PROJ copies them).
    unsafe { ffi::proj_context_set_search_paths(ctx.as_ptr(), count, ptrs.as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CoordType::Cart, CrsSpec, CsrsTransformer, Reference};

    impl Operation {
        fn crs_to_crs(source: &str, target: &str) -> Self {
            // SAFETY: test-only; mirrors `new` but uses proj_create_crs_to_crs.
            unsafe {
                let ctx = NonNull::new(ffi::proj_context_create()).unwrap();
                let (s, t) = (CString::new(source).unwrap(), CString::new(target).unwrap());
                let pj = ffi::proj_create_crs_to_crs(
                    ctx.as_ptr(),
                    s.as_ptr(),
                    t.as_ptr(),
                    std::ptr::null_mut(),
                );
                Self {
                    ctx,
                    pj: NonNull::new(pj).expect("EPSG operation not found in proj.db"),
                }
            }
        }
    }

    /// Our hardcoded NRCan ITRF2014 → NAD83(CSRS) Helmert must agree with the
    /// EPSG operation (ITRF2014 EPSG:7789 → NAD83(CSRS)v7 EPSG:8253) in proj.db.
    #[test]
    fn itrf14_helmert_matches_epsg() {
        let epsg = Operation::crs_to_crs("EPSG:7789", "EPSG:8253");
        for epoch in [1997.0, 2002.0, 2010.0, 2023.5] {
            let ours = CsrsTransformer::new(
                CrsSpec::new(Reference::Itrf14, Cart, epoch),
                CrsSpec::new(Reference::Nad83Csrs, Cart, epoch),
            )
            .unwrap();
            let input = [-2_332_023.0, -3_541_319.0, 4_748_619.0];
            let mut a = [input];
            ours.transform(&mut a).unwrap();
            let mut b = [input];
            assert!(epsg.trans_xyz(&mut b, epoch).is_none());
            for i in 0..3 {
                assert!(
                    (a[0][i] - b[0][i]).abs() < 1e-4,
                    "epoch {epoch}: {a:?} vs {b:?}"
                );
            }
        }
    }
}
