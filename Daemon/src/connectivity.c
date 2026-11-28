// Native notifications are independent of the GUI and never prevent sleep.
#include <Network/Network.h>
#include <CoreFoundation/CoreFoundation.h>
#include <IOKit/IOMessage.h>
#include <IOKit/pwr_mgt/IOPMLib.h>
#include <dispatch/dispatch.h>
#include <ifaddrs.h>
#include <netinet/in.h>
#include <net/if.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/socket.h>
#include <unistd.h>
#include "connectivity_snapshot.h"

static _Atomic uint64_t generation = 0;
static _Atomic int available = -1;
static _Atomic int sleeping = 0;
static io_connect_t power_port;
static pthread_once_t once = PTHREAD_ONCE_INIT;
static _Atomic int route_watch_ready = 0;
static uint64_t previous_physical;
static dispatch_source_t route_source;
static struct ns_default_cache defaults;

// Called only on the one serial connectivity queue. No polling, subprocesses,
// route dumps or OS queries occur on the packet send path.
static void refresh_physical(void) {
    struct ifaddrs *addresses = NULL;
    struct ns_physical_snapshot snapshot = {0, 0, 0};
    if (getifaddrs(&addresses) == 0) {
        snapshot = ns_snapshot(addresses);
        freeifaddrs(addresses);
    }
    int online = snapshot.online && atomic_load(&route_watch_ready);
    int old = atomic_exchange(&available, online);
    if (old != online || previous_physical != snapshot.fingerprint) {
        previous_physical = snapshot.fingerprint;
        atomic_fetch_add(&generation, 1);
    }
}

static int physical_index(unsigned index) {
    char name[IF_NAMESIZE];
    return if_indextoname(index, name) && ns_physical_name(name);
}

static void routing_event(const unsigned char *bytes, size_t size) {
    if (size < 4) { memset(&defaults, 0, sizeof(defaults)); atomic_fetch_add(&generation, 1); refresh_physical(); return; }
    unsigned type = bytes[3];
    if ((type == RTM_NEWADDR || type == RTM_DELADDR) && size >= sizeof(struct ifa_msghdr)) {
        struct ifa_msghdr h; memcpy(&h, bytes, sizeof(h));
        if (physical_index(h.ifam_index)) refresh_physical();
    } else if (type == RTM_IFINFO && size >= sizeof(struct if_msghdr)) {
        struct if_msghdr h; memcpy(&h, bytes, sizeof(h));
        if (physical_index(h.ifm_index)) refresh_physical();
    } else if (ns_default_changed(&defaults, bytes, size) != 0) {
        // Includes gateway-only changes with unchanged address/mask. Northstar
        // adds /1 and exact host routes, never a /0 route, so these events do
        // not create a reconnect loop from our own tunnel configuration.
        atomic_fetch_add(&generation, 1);
        refresh_physical();
    }
}

static void start_route_watch(dispatch_queue_t queue) {
    int fd = socket(PF_ROUTE, SOCK_RAW, 0);
    if (fd < 0) return;
    if (fcntl(fd, F_SETFL, O_NONBLOCK) || fcntl(fd, F_SETFD, FD_CLOEXEC)) { close(fd); return; }
    int buffer_size = 512 * 1024;
    (void)setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &buffer_size, sizeof(buffer_size));
    route_source = dispatch_source_create(DISPATCH_SOURCE_TYPE_READ, fd, 0, queue);
    if (!route_source) { close(fd); return; }
    dispatch_source_set_cancel_handler(route_source, ^{ close(fd); });
    dispatch_source_set_event_handler(route_source, ^{
        for (int i = 0; i < 64; ++i) {
            unsigned char bytes[65536];
            struct iovec vector = {bytes, sizeof(bytes)};
            struct msghdr message = {0}; message.msg_iov = &vector; message.msg_iovlen = 1;
            ssize_t size = recvmsg(fd, &message, MSG_DONTWAIT);
            if (size < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) break;
            if (size < 0 && errno == EINTR) continue;
            if ((size < 0 && errno == ENOBUFS) || (message.msg_flags & MSG_TRUNC)) {
                // Lost event history invalidates every old lease. New leases
                // require fresh authoritative route/policy verification.
                memset(&defaults, 0, sizeof(defaults));
                atomic_fetch_add(&generation, 1); refresh_physical(); break;
            }
            if (size <= 0) {
                atomic_store(&route_watch_ready, 0);
                atomic_store(&available, 0);
                atomic_fetch_add(&generation, 1);
                dispatch_source_cancel(route_source); break;
            }
            routing_event(bytes, (size_t)size);
        }
    });
    atomic_store(&route_watch_ready, 1);
    dispatch_resume(route_source);
    dispatch_async(queue, ^{ refresh_physical(); });
}

static void power_changed(void *context, io_service_t service, natural_t type, void *argument) {
    (void)context; (void)service;
    if (type == kIOMessageSystemWillSleep) {
        atomic_store(&sleeping, 1);
        atomic_fetch_add(&generation, 1);
        IOAllowPowerChange(power_port, (intptr_t)argument);
    } else if (type == kIOMessageCanSystemSleep) {
        IOAllowPowerChange(power_port, (intptr_t)argument);
    } else if (type == kIOMessageSystemHasPoweredOn) {
        atomic_store(&sleeping, 0);
        atomic_fetch_add(&generation, 1);
    }
}

static void *watch_power(void *unused) {
    (void)unused;
    IONotificationPortRef notification = NULL;
    io_object_t notifier = 0;
    power_port = IORegisterForSystemPower(NULL, &notification, power_changed, &notifier);
    if (power_port && notification) {
        CFRunLoopAddSource(CFRunLoopGetCurrent(), IONotificationPortGetRunLoopSource(notification), kCFRunLoopDefaultMode);
        CFRunLoopRun();
    }
    return NULL;
}

static void start(void) {
    nw_path_monitor_t monitor = nw_path_monitor_create();
    dispatch_queue_t queue = dispatch_queue_create("dev.northstar.connectivity", DISPATCH_QUEUE_SERIAL);
    start_route_watch(queue);
    nw_path_monitor_set_update_handler(monitor, ^(nw_path_t path) {
        (void)path;
        // A path monitor can report unsatisfied when our split default routes
        // select a utun prohibited by that monitor. Use it only as an event
        // source, and fingerprint physical interfaces independently. Our own
        // routes, DNS and utun addresses must never trigger a reconnect loop.
        refresh_physical();
    });
    nw_path_monitor_set_queue(monitor, queue);
    nw_path_monitor_start(monitor);
    pthread_t thread;
    if (pthread_create(&thread, NULL, watch_power, NULL) == 0) pthread_detach(thread);
    // The monitor, queue and notification port live for the daemon's lifetime.
}

void northstar_connectivity_start(void) { pthread_once(&once, start); }
uint64_t northstar_connectivity_generation(void) { return atomic_load(&generation); }
int northstar_connectivity_available(void) { return atomic_load(&available); }
int northstar_connectivity_sleeping(void) { return atomic_load(&sleeping); }
