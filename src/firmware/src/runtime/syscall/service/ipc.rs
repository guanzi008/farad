//! Inter-Process Communication (`Op::Ipc`) & Handoff Mailbox (`IPC_HANDOFF`).

use super::{active_caller_pid, ipc_channel_mut, post_sys_event};
use crate::runtime::syscall::{ptr_ref, ptr_ref_mut, ptr_slice, ptr_slice_mut};
use kernel::proc::abi::KrxIpcMessage;

const HANDOFF_KIND_NAV: u8 = 0x4E;

#[repr(C)]
struct IpcHandoffState {
    kind: u8,
    len: u8,
    nav_len: u8,
    _pad: u8,
    nav: [u8; 16],
    buf: [u8; 96],
}

static mut IPC_HANDOFF: IpcHandoffState = IpcHandoffState {
    kind: 0,
    len: 0,
    nav_len: 0,
    _pad: 0,
    nav: [0; 16],
    buf: [0; 96],
};

pub fn take_ipc_nav_slice() -> &'static [u8] {
    unsafe {
        let st = &mut *core::ptr::addr_of_mut!(IPC_HANDOFF);
        let n = (st.nav_len as usize).min(16);
        st.nav_len = 0;
        &st.nav[..n]
    }
}

pub fn restore_ipc_nav(nav: &[u8]) {
    let n = nav.len().min(16);
    unsafe {
        let st = &mut *core::ptr::addr_of_mut!(IPC_HANDOFF);
        st.nav[..n].copy_from_slice(&nav[..n]);
        st.nav_len = n as u8;
    }
}

pub unsafe fn op_ipc(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::ipc;
    let sub = a0 as u8;
    match sub {
        ipc::HANDOFF_PUT | ipc::HANDOFF_TAKE => {
            let kind = (a0 >> 8) as u8;
            let is_nav = kind == HANDOFF_KIND_NAV;
            let st = unsafe { &mut *core::ptr::addr_of_mut!(IPC_HANDOFF) };
            let (buf, len_slot): (&mut [u8], &mut u8) = if is_nav {
                (&mut st.nav, &mut st.nav_len)
            } else {
                (&mut st.buf, &mut st.len)
            };
            if sub == ipc::HANDOFF_PUT {
                let n = a2.min(buf.len());
                if n > 0 {
                    let Some(src) = (unsafe { ptr_slice(a1 as *const u8, n) }) else {
                        return 1;
                    };
                    buf[..n].copy_from_slice(src);
                }
                *len_slot = n as u8;
                if !is_nav {
                    st.kind = if n > 0 { kind } else { 0 };
                }
                0
            } else {
                let cur_len = *len_slot as usize;
                if cur_len == 0 || (!is_nav && kind != 0 && st.kind != kind) {
                    return 0;
                }
                if a1 == 0 {
                    return cur_len;
                }
                let n = cur_len.min(a2);
                let Some(dst) = (unsafe { ptr_slice_mut(a1 as *mut u8, n) }) else {
                    return 0;
                };
                dst.copy_from_slice(&buf[..n]);
                *len_slot = 0;
                n
            }
        }
        ipc::SEND | ipc::CALL => {
            let Some(m) = (unsafe { ptr_ref(a1 as *const KrxIpcMessage) }) else {
                return 1;
            };
            let caller = active_caller_pid();
            if sub == ipc::SEND {
                let sender = if m.sender_pid == 0 {
                    caller
                } else {
                    m.sender_pid
                };
                if ipc_channel_mut().send_from(m, sender) {
                    super::super::super::background::BgManager::notify_pid(
                        m.target_pid,
                        ::abi::sub::wake::IPC,
                    );
                    post_sys_event(m.target_pid, (m.msg_type & 0xFF) as u8, m.seq);
                    0
                } else {
                    1
                }
            } else {
                let Some(resp) = (unsafe { ptr_ref_mut(a2 as *mut KrxIpcMessage) }) else {
                    return 1;
                };
                if super::super::super::background::BgManager::active_bg_slot().is_some()
                    || kernel::sys::SystemDiagnostics::stack_margin_bytes() < 256
                {
                    return 1;
                }
                let Some(slot_idx) =
                    super::super::super::background::BgManager::find_slot_by_pid(m.target_pid)
                else {
                    return 1;
                };
                if !ipc_channel_mut().send_from(m, caller) {
                    return 1;
                }
                let ev = kernel::proc::abi::KrxEvent {
                    kind: kernel::proc::abi::KRX_EV_TICK,
                    key: 0,
                    flags: ::abi::sub::wake::IPC,
                    reserved: 0,
                    payload: ::abi::sub::wake::IPC as u32,
                };
                let _ = super::super::super::background::BgManager::invoke_slot_op(
                    slot_idx,
                    kernel::proc::abi::KRX_OP_EVENT,
                    &raw const ev as *const (),
                );
                usize::from(!ipc_channel_mut().poll_into(caller, resp))
            }
        }
        ipc::RECV => {
            let Some(out) = (unsafe { ptr_ref_mut(a1 as *mut KrxIpcMessage) }) else {
                return 1;
            };
            usize::from(!ipc_channel_mut().poll_into(active_caller_pid(), out))
        }
        _ => 1,
    }
}
