//! Module to monitor changes in network.
//! Get notified when network paths change
//! and update local IP address cache
use crate::local_interfaces::GetIfAddrs;
use if_addrs::Interface;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::{
    io,
    net::IpAddr,
    sync::{Arc, Weak},
};
use telio_utils::{telio_log_debug, telio_log_info, telio_log_trace, telio_log_warn};
use tokio::{sync::broadcast::Sender, task::JoinHandle};
/// Sender to notify if there is a change in OS interface order
pub static PATH_CHANGE_BROADCAST: Lazy<Sender<()>> = Lazy::new(|| Sender::new(10));
#[cfg(all(
    not(test),
    any(target_os = "macos", target_os = "ios", target_os = "tvos")
))]
static NW_PATH_MONITOR_START: std::sync::OnceLock<Result<(), &'static str>> =
    std::sync::OnceLock::new();

#[derive(Default, Debug)]
struct PausedState {
    is_paused: bool,
    is_path_change_enqueued: bool,
}

/// Trait which should be implemented to receive local address change notifications
pub trait LocalInterfacesObserver: Sync + Send {
    /// Callback which allows to take certain actions when local interfaces changed
    fn notify(&self, addrs: &[IpAddr]);
    /// Mark the previous address snapshot as untrusted after enumeration fails.
    /// Observers without security-sensitive cached state may keep their behavior.
    fn invalidate(&self) {}
    /// Publish local unicast addresses and directed broadcasts atomically.
    fn notify_with_metadata(&self, addrs: &[IpAddr], _broadcasts: &[IpAddr]) {
        self.notify(addrs);
    }
}

#[derive(Debug)]
/// Struct to monitor network
pub struct NetworkMonitor {
    if_cache_updater_handle: Option<JoinHandle<io::Result<()>>>,
    // Mac and Windows use callbacks, whereas in Linux a socket is registered
    // with netlink multicast group messages
    #[cfg(target_os = "linux")]
    monitor_handle: Option<JoinHandle<io::Result<()>>>,
    #[cfg(target_os = "windows")]
    monitor_handle: crate::windows::SafeHandle,
    paused_state: Arc<Mutex<PausedState>>,
}

/// Result of a gather operation containing interface IPs and change status.
struct GatheredInterfaceIps {
    addrs: Vec<IpAddr>,
    broadcasts: Vec<IpAddr>,
    changed: bool,
}

fn gather_and_cache_local_interfaces<G: GetIfAddrs>(
    get_if_addr: &G,
    iface_cache: &Mutex<Vec<Interface>>,
) -> io::Result<GatheredInterfaceIps> {
    #[cfg(all(
        not(test),
        any(target_os = "macos", target_os = "ios", target_os = "tvos")
    ))]
    if !crate::apple::notifications_ready() {
        return Err(io::ErrorKind::NotConnected.into());
    }
    telio_log_trace!("Gathering local interfaces list");
    // Security observers need every actual local address. The separate
    // discovery helper filters Meshnet/IPv6 addresses and cannot prove self.
    let v = get_if_addr.get()?;
    let addrs = v.iter().map(|iface| iface.ip()).collect::<Vec<_>>();

    let mut broadcasts = Vec::new();
    for iface in &v {
        if let if_addrs::IfAddr::V4(address) = &iface.addr {
            if iface.is_p2p {
                continue;
            }
            let mask = u32::from(address.netmask);
            let prefix = mask.leading_ones();
            if mask != 0 && (prefix == 0 || mask != u32::MAX << (32 - prefix)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if (1..=30).contains(&prefix) {
                broadcasts.push(IpAddr::V4(std::net::Ipv4Addr::from(
                    u32::from(address.ip) | !mask,
                )));
                if let Some(broadcast) = address.broadcast {
                    broadcasts.push(IpAddr::V4(broadcast));
                }
            }
        }
    }
    broadcasts.sort_unstable();
    broadcasts.dedup();

    let mut cache = iface_cache.lock();
    let changed = *cache != v;
    if changed {
        telio_log_debug!("Gathered interfaces list differs from cached one");
    }

    *cache = v;
    Ok(GatheredInterfaceIps {
        addrs,
        broadcasts,
        changed,
    })
}

/// Guard that will unpause the network monitoring when dropped
pub struct NetworkMonitorPausedGuard(Arc<Mutex<PausedState>>);

impl NetworkMonitorPausedGuard {
    fn new(paused_state: Arc<Mutex<PausedState>>) -> Self {
        paused_state.lock().is_paused = true;
        Self(paused_state)
    }
}

impl Drop for NetworkMonitorPausedGuard {
    fn drop(&mut self) {
        let is_path_change_enqueued = {
            let mut paused_state = self.0.lock();
            let is_path_change_enqueued = paused_state.is_path_change_enqueued;
            paused_state.is_path_change_enqueued = false;
            paused_state.is_paused = false;
            is_path_change_enqueued
        };
        if is_path_change_enqueued {
            let _ = PATH_CHANGE_BROADCAST.send(());
        }
    }
}

impl NetworkMonitor {
    /// Sets up and spawns network monitor with predefined observers.
    pub async fn new<G: GetIfAddrs>(
        get_if_addr: G,
        observers: Vec<Weak<dyn LocalInterfacesObserver>>,
    ) -> std::io::Result<NetworkMonitor> {
        // Subscribe before watcher startup and the first snapshot so changes
        // during initialization remain queued for reconciliation.
        let mut notify = PATH_CHANGE_BROADCAST.subscribe();
        // Register required native watchers before publishing any address
        // snapshot. Cache failures until restart rather than duplicating an
        // incompletely initialized platform watcher on reconnect attempts.
        #[cfg(all(
            not(test),
            any(target_os = "macos", target_os = "ios", target_os = "tvos")
        ))]
        {
            if let Err(reason) =
                NW_PATH_MONITOR_START.get_or_init(crate::apple::setup_network_monitor)
            {
                return Err(io::Error::new(io::ErrorKind::NotConnected, *reason));
            }
            if !crate::apple::notifications_ready() {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "Native address notifications stopped; restart the service",
                ));
            }
        }
        let paused_state = Arc::new(Mutex::new(PausedState::default()));
        let iface_cache = Arc::new(Mutex::new(Vec::new()));
        let mut observers_invalidated = false;
        match gather_and_cache_local_interfaces(&get_if_addr, &iface_cache) {
            Ok(gathered) => {
                for obs in &observers {
                    if let Some(observer) = obs.upgrade() {
                        observer.notify_with_metadata(&gathered.addrs, &gathered.broadcasts);
                    }
                }
            }
            Err(e) => {
                observers_invalidated = true;
                for obs in &observers {
                    if let Some(observer) = obs.upgrade() {
                        observer.invalidate();
                    }
                }
                telio_log_warn!("Unable to get local interfaces {e}");
            }
        }

        let paused_state_copy = paused_state.clone();
        let if_cache_updater_handle = Some(tokio::spawn({
            async move {
                loop {
                    // Retry only an invalid snapshot. This is per-monitor and
                    // never broadcasts retries to other Device instances.
                    let notification = if observers_invalidated {
                        tokio::select! {
                            notification = notify.recv() => notification,
                            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => Ok(()),
                        }
                    } else {
                        notify.recv().await
                    };
                    match notification {
                        Ok(()) => {
                            let is_paused = {
                                let mut paused_state = paused_state_copy.lock();
                                let is_paused = paused_state.is_paused;
                                if is_paused {
                                    paused_state.is_path_change_enqueued = true;
                                }
                                is_paused
                            };
                            if is_paused {
                                telio_log_debug!("Received OS interface change notification but the module is paused.");
                            } else {
                                telio_log_trace!("Received OS interface change notification");
                            }

                            if !is_paused {
                                let gathered = match gather_and_cache_local_interfaces(
                                    &get_if_addr,
                                    &iface_cache,
                                ) {
                                    Ok(gathered) => gathered,
                                    Err(e) => {
                                        observers_invalidated = true;
                                        for obs in &observers {
                                            if let Some(observer) = obs.upgrade() {
                                                observer.invalidate();
                                            }
                                        }
                                        telio_log_warn!("Unable to get local interfaces {e}");
                                        continue;
                                    }
                                };
                                if !gathered.changed && !observers_invalidated {
                                    continue;
                                }
                                observers_invalidated = false;

                                telio_log_debug!(
                                    "Notifying registered observers about OS interface change"
                                );
                                for obs in &observers {
                                    if let Some(observer) = obs.upgrade() {
                                        observer.notify_with_metadata(
                                            &gathered.addrs,
                                            &gathered.broadcasts,
                                        );
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            observers_invalidated = true;
                            for obs in &observers {
                                if let Some(observer) = obs.upgrade() {
                                    observer.invalidate();
                                }
                            }
                            telio_log_warn!("Failed to receive new path for sockets ({e}): ");
                        }
                    }
                }
            }
        }));

        // TODO (LLT-7082): real OS monitors should not be instantiated in unit tests
        #[cfg(target_os = "linux")]
        let monitor_handle = crate::linux::setup_network_monitor().await;

        #[cfg(target_os = "windows")]
        let monitor_handle = crate::windows::setup_network_monitor();

        Ok(Self {
            if_cache_updater_handle,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            monitor_handle,
            paused_state,
        })
    }

    /// Start the pause of the network monitoring
    pub fn pause(&self) -> NetworkMonitorPausedGuard {
        NetworkMonitorPausedGuard::new(self.paused_state.clone())
    }
}

impl Drop for NetworkMonitor {
    fn drop(&mut self) {
        if let Some(handle) = &self.if_cache_updater_handle {
            handle.abort();
        }
        #[cfg(target_os = "linux")]
        if let Some(handle) = &self.monitor_handle {
            handle.abort();
        }
        #[cfg(target_os = "windows")]
        if !self.monitor_handle.is_null() {
            crate::windows::deregister_network_monitor(self.monitor_handle.clone());
        }
    }
}

pub(crate) fn notify() {
    telio_log_info!("Detected network interface modification, notifying..");
    if let Err(e) = PATH_CHANGE_BROADCAST.send(()) {
        telio_log_warn!("Failed to notify about changed path: {e}");
    }
}

#[cfg(test)]
mod tests {
    use crate::local_interfaces::MockGetIfAddrs;

    use super::*;
    use if_addrs::IfOperStatus;
    use serial_test::serial;
    use std::{
        net::IpAddr,
        net::Ipv4Addr,
        sync::atomic::{AtomicU8, Ordering},
    };

    static CALL_COUNT: AtomicU8 = AtomicU8::new(0);

    fn mk_interface(ip: Ipv4Addr) -> if_addrs::Interface {
        if_addrs::Interface {
            name: "correct".to_owned(),
            addr: if_addrs::IfAddr::V4(if_addrs::Ifv4Addr {
                ip,
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                prefixlen: 24,
                broadcast: None,
            }),
            index: None,
            oper_status: IfOperStatus::Testing,
            is_p2p: false,
            #[cfg(windows)]
            adapter_name: "{78f73923-a518-4936-ba87-2a30427b1f63}".to_string(),
        }
    }

    #[derive(Default)]
    struct LocalAddrsSnapshotObserver {
        notification_history: Mutex<Vec<Vec<IpAddr>>>,
        invalidations: Mutex<usize>,
    }

    impl LocalInterfacesObserver for LocalAddrsSnapshotObserver {
        fn invalidate(&self) {
            *self.invalidations.lock() += 1;
        }
        fn notify(&self, addrs: &[IpAddr]) {
            self.notification_history.lock().push(addrs.to_vec());
        }
    }

    async fn setup_network_monitor() -> NetworkMonitor {
        CALL_COUNT.store(0, Ordering::SeqCst);
        let mut get_if_addrs_mock = MockGetIfAddrs::new();
        get_if_addrs_mock.expect_get().returning(|| {
            CALL_COUNT.fetch_add(1, Ordering::SeqCst);
            Ok(vec![mk_interface(Ipv4Addr::new(10, 0, 0, 1))])
        });
        NetworkMonitor::new(get_if_addrs_mock, Vec::new())
            .await
            .unwrap()
    }


    #[tokio::test]
    #[serial]
    async fn test_path_change_triggers_regather() {
        let _network_monitor = setup_network_monitor().await;
        if let Err(e) = PATH_CHANGE_BROADCAST.send(()) {
            panic!("Failed to notify about changed path, error: {}", e);
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

        assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    #[serial]
    async fn test_multiple_monitor_instances() {
        let _network_monitor = setup_network_monitor().await;
        let _network_mon = setup_network_monitor().await;

        CALL_COUNT.store(0, Ordering::SeqCst);
        if let Err(e) = PATH_CHANGE_BROADCAST.send(()) {
            panic!("Failed to notify about changed path, error: {}", e);
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

        assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    #[serial]
    async fn test_monitor_dropping() {
        let _network_monitor = setup_network_monitor().await;
        if let Err(e) = PATH_CHANGE_BROADCAST.send(()) {
            panic!("Failed to notify about changed path, error: {}", e);
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

        drop(_network_monitor);
        let _network_monitor = setup_network_monitor().await;

        assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    #[serial]
    async fn test_gather_if_error() {
        let mut get_if_addrs_mock = MockGetIfAddrs::new();
        get_if_addrs_mock
            .expect_get()
            .returning(|| Err(io::ErrorKind::NotFound.into()));

        if let Err(e) = NetworkMonitor::new(get_if_addrs_mock, Vec::new()).await {
            panic!("Network monitor not started with {}", e);
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_observer_notified_on_startup_and_path_change() {
        let mut get_if_addrs_mock = MockGetIfAddrs::new();
        get_if_addrs_mock.expect_get().times(3).returning({
            let mut first = true;
            move || {
                let ip = if first {
                    first = false;
                    Ipv4Addr::new(10, 0, 0, 42)
                } else {
                    Ipv4Addr::new(10, 0, 0, 43)
                };
                Ok(vec![mk_interface(ip)])
            }
        });

        let observer = Arc::new(LocalAddrsSnapshotObserver::default());
        let observer_dyn: Arc<dyn LocalInterfacesObserver> = observer.clone();

        let _network_monitor =
            NetworkMonitor::new(get_if_addrs_mock, vec![Arc::downgrade(&observer_dyn)])
                .await
                .unwrap();

        // Startup gather
        let startup_expected = vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 42))];
        assert_eq!(
            observer.notification_history.lock().last(),
            Some(&startup_expected)
        );

        PATH_CHANGE_BROADCAST.send(()).unwrap();
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

        // Changed interface gather
        let changed_expected = vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 43))];
        assert_eq!(
            observer.notification_history.lock().last(),
            Some(&changed_expected)
        );

        // Unchanged interfaces should not trigger observer notification.
        PATH_CHANGE_BROADCAST.send(()).unwrap();
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

        assert_eq!(
            *observer.notification_history.lock(),
            vec![
                vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 42))],
                vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 43))]
            ]
        );
    }

    #[path = "monitor_tests.rs"]
    mod northstar_tests;
}
