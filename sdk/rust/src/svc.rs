//! Optional-service client primitive.
//!
//! Any resident Zone A module can publish a service with
//! [`KrxApiTable::register_hook`] and answer `(op, param)` calls. Clients reach it through
//! [`Service::call`], which returns `None` when the provider isn't installed. This lets
//! packages use optional ecosystem services (`notifyd`, Bluetooth, GNSS, ...) without the
//! kernel resident image knowing about any of them. The kernel side is one `ServiceRegistry`
//! lookup plus a GOT-bound call, and adds no per-service code.
//!
//! Provider convention: op [`abi::SVC_OP_PROBE`] (`0`) returns the interface version.

use abi::KrxApiTable;

/// Handle to a `ServiceRegistry` interface (zero-sized beyond its `u16` id).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Service(pub u16);

impl Service {
    /// Invoke `op` on the provider; `None` if no provider is installed.
    #[inline(always)]
    pub fn call(self, api: &KrxApiTable, op: u32, param: *const ()) -> Option<u32> {
        api.call_service(self.0, op, param)
    }

    /// Invoke `op` with a typed request record.
    #[inline(always)]
    pub fn call_with<T>(self, api: &KrxApiTable, op: u32, req: &T) -> Option<u32> {
        self.call(api, op, req as *const T as *const ())
    }

    /// Provider's interface version (`None` = not installed).
    #[inline(always)]
    pub fn version(self, api: &KrxApiTable) -> Option<u32> {
        self.call(api, abi::SVC_OP_PROBE, core::ptr::null())
    }

    /// `true` when a provider is installed and running.
    #[inline(always)]
    pub fn available(self, api: &KrxApiTable) -> bool {
        self.version(api).is_some()
    }
}

/// Provider-side helper: publish `handler` as service `iface` at `version`.
#[inline(always)]
pub fn publish(
    api: &KrxApiTable,
    iface: u16,
    version: u16,
    handler: abi::KrxNativeEntryFn,
) -> bool {
    api.register_hook(iface, version, handler)
}
