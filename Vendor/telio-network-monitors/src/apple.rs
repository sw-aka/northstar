//! Module to monitor network changes in Apple

use block2::RcBlock;
use dispatch2::{DispatchQoS, GlobalQueueIdentifier};
use network_framework_sys::{
    nw_path_monitor_create, nw_path_monitor_set_queue, nw_path_monitor_start, nw_path_monitor_t,
};
use std::{
    ffi::c_void,
    sync::atomic::{AtomicBool, Ordering},
};
static NOTIFICATIONS_READY: AtomicBool = AtomicBool::new(false);
/// Whether every required native notification source registered successfully.
pub(crate) fn notifications_ready() -> bool {
    NOTIFICATIONS_READY.load(Ordering::Acquire)
}

#[cfg(target_os = "macos")]
fn await_registration(
    receiver: &std::sync::mpsc::Receiver<Result<(), &'static str>>,
    timeout: std::time::Duration,
) -> Result<(), &'static str> {
    receiver
        .recv_timeout(timeout)
        .map_err(|_| "Native address watcher registration timed out")?
}
use telio_utils::{telio_log_debug, telio_log_info};

extern "C" {
    /// Obj-c signature:
    /// void nw_path_monitor_set_update_handler(nw_path_monitor_t monitor, nw_path_monitor_update_handler_t update_handler);
    /// typedef void (^nw_path_monitor_update_handler_t)(nw_path_t path);
    pub fn nw_path_monitor_set_update_handler(
        monitor: nw_path_monitor_t,
        update_handler: *const c_void,
    );
}

/// This function configuresa a network path monitor using Apple's networking framework that tracks
/// changes in the network path and updates the local interface cache.
///
/// # How it Works
///
/// 1. **Objective-C Blocks**: The Apple `Network.framework` uses blocks as callbacks
///    for handling asynchronous events.
///
/// 3. **Global Queue Setup**: The monitor runs on a background queue using Grand Central Dispatch (GCD).
///    This allows it to handle updates without blocking the main thread.
///
/// 4. **Broadcast Notification**: After the interfaces are updated, a notification is sent via a broadcast channel
///    (`PATH_CHANGE_BROADCAST`) to inform other parts of the system that the path has changed.
///
/// For more details on Apple's `Network.framework` see:
/// - [Apple Network.framework Documentation](https://developer.apple.com/documentation/network)
pub fn setup_network_monitor() -> Result<(), &'static str> {
    let update_handler = RcBlock::new(|_path: *mut c_void| crate::monitor::notify());

    let monitor = unsafe { nw_path_monitor_create() };
    if monitor.is_null() {
        return Err("Failed to create the native network path monitor");
    }

    #[cfg(target_os = "macos")]
    let start = {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let (start_tx, start_rx) = std::sync::mpsc::channel();
        if std::thread::Builder::new()
            .name("Northstar address watcher".into())
            .spawn(move || start_sc_dynamic_store_monitor(ready_tx, start_rx))
            .is_err()
        {
            unsafe {
                network_framework_sys::nw_release(monitor.cast());
            }
            return Err("Failed to create the native address watcher thread");
        }
        if let Err(reason) = await_registration(&ready_rx, std::time::Duration::from_secs(3)) {
            // Dropping start_tx prevents a late registration from entering its
            // run loop; a failed OnceLock result prevents duplicate attempts.
            unsafe {
                network_framework_sys::nw_release(monitor.cast());
            }
            return Err(reason);
        }
        start_tx
    };

    let queue = dispatch2::DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Background,
    ));

    unsafe {
        nw_path_monitor_set_queue(
            monitor,
            std::ptr::from_ref::<dispatch2::DispatchQueue>(&queue)
                .cast_mut()
                .cast::<network_framework_sys::dispatch_queue>(),
        );

        nw_path_monitor_set_update_handler(
            monitor,
            &*update_handler as *const block2::Block<dyn Fn(*mut c_void)> as *const c_void,
        );
        nw_path_monitor_start(monitor);
    }
    NOTIFICATIONS_READY.store(true, Ordering::Release);
    #[cfg(target_os = "macos")]
    if start.send(()).is_err() {
        NOTIFICATIONS_READY.store(false, Ordering::Release);
        unsafe {
            network_framework_sys::nw_path_monitor_cancel(monitor);
            network_framework_sys::nw_release(monitor.cast());
        }
        return Err("The native address watcher exited during registration");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn start_sc_dynamic_store_monitor(
    ready: std::sync::mpsc::SyncSender<Result<(), &'static str>>,
    start: std::sync::mpsc::Receiver<()>,
) {
    use core_foundation::runloop::{kCFRunLoopDefaultMode, CFRunLoop};
    use system_configuration::{
        core_foundation::{array::CFArray, string::CFString},
        dynamic_store::{SCDynamicStore, SCDynamicStoreBuilder, SCDynamicStoreCallBackContext},
    };

    fn callout(_store: SCDynamicStore, changed_keys: CFArray<CFString>, _info: &mut ()) {
        for key in changed_keys.iter() {
            telio_log_debug!("changed key: {}", *key);
        }
        crate::monitor::notify();
    }

    telio_log_info!("Starting registration in SCDynamicStore");

    let callback_context = SCDynamicStoreCallBackContext { callout, info: () };
    let Some(store) = SCDynamicStoreBuilder::new("telio-network-monitors")
        .callback_context(callback_context)
        .build()
    else {
        let _ = ready.send(Err(
            "Failed to create the native address notification store",
        ));
        return;
    };

    let keys: CFArray<CFString> = CFArray::from_CFTypes(&[]);

    // The pattern is a result of:
    // SCDynamicStoreKeyCreateNetworkInterfaceEntity(nil, kSCDynamicStoreDomainState, kSCCompAnyRegex, kSCEntNetIPv4)
    // The SCDynamicStoreKeyCreateNetworkInterfaceEntity is not exported in
    // system-configuration-rs
    let patterns: CFArray<CFString> = CFArray::from_CFTypes(&[
        CFString::new("State:/Network/Interface/[^/]+/IPv4"),
        CFString::new("State:/Network/Interface/[^/]+/IPv6"),
    ]);

    let result = store.set_notification_keys(&keys, &patterns);

    if !result {
        let _ = ready.send(Err("Failed to register native address notification keys"));
        return;
    }

    let Some(run_loop_source) = store.create_run_loop_source() else {
        let _ = ready.send(Err(
            "Failed to create the native address notification source",
        ));
        return;
    };
    let run_loop = CFRunLoop::get_current();
    run_loop.add_source(&run_loop_source, unsafe { kCFRunLoopDefaultMode });

    if !run_loop.contains_source(&run_loop_source, unsafe { kCFRunLoopDefaultMode }) {
        let _ = ready.send(Err(
            "The native address notification source was not attached",
        ));
        return;
    }
    if ready.send(Ok(())).is_err() || start.recv().is_err() {
        return;
    }
    telio_log_info!("Completed registration in SCDynamicStore");
    CFRunLoop::run_current();
    // A registered watcher disappearing must invalidate cached security data.
    NOTIFICATIONS_READY.store(false, Ordering::Release);
    crate::monitor::notify();
}

#[cfg(all(test, target_os = "macos"))]
#[path = "apple_tests.rs"]
mod tests;
