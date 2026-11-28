#ifndef NORTHSTAR_CONNECTIVITY_SNAPSHOT_H
#define NORTHSTAR_CONNECTIVITY_SNAPSHOT_H
#include <ifaddrs.h>
#include <net/if.h>
#include <net/route.h>
#include <netinet/in.h>
#include <stdint.h>
#include <stddef.h>
#include <string.h>

static inline uint64_t ns_hash_bytes(uint64_t hash, const void *bytes, size_t size) {
    const unsigned char *p = bytes;
    for (size_t i = 0; i < size; ++i) hash = (hash ^ p[i]) * 1099511628211ULL;
    return hash;
}
static inline int ns_physical_name(const char *name) {
    return name && (!strncmp(name, "en", 2) || !strncmp(name, "bridge", 6) || !strncmp(name, "bond", 4));
}
/* Hash only semantic address fields, never sockaddr padding. */
static inline uint64_t ns_hash_address(uint64_t hash, const struct sockaddr *address, int family, int *valid) {
    int present = address != NULL;
    hash = ns_hash_bytes(hash, &present, sizeof(present));
    if (!address) return hash;
    if (address->sa_family != family ||
        (family == AF_INET && address->sa_len < sizeof(struct sockaddr_in)) ||
        (family == AF_INET6 && address->sa_len < sizeof(struct sockaddr_in6))) {
        *valid = 0;
        return hash;
    }
    if (family == AF_INET) {
        const struct sockaddr_in *a = (const struct sockaddr_in *)address;
        return ns_hash_bytes(hash, &a->sin_addr, sizeof(a->sin_addr));
    }
    const struct sockaddr_in6 *a = (const struct sockaddr_in6 *)address;
    hash = ns_hash_bytes(hash, &a->sin6_addr, sizeof(a->sin6_addr));
    return ns_hash_bytes(hash, &a->sin6_scope_id, sizeof(a->sin6_scope_id));
}
struct ns_physical_snapshot { uint64_t fingerprint; int online; int valid; };
/* Darwin truncates netmasks after their last nonzero octet (e.g. /24 has
 * sa_len 7). Missing suffix bytes are zero, not an invalid or shorter prefix. */
static inline uint64_t ns_hash_mask(uint64_t hash, const struct sockaddr *mask, int family, int *valid) {
    int present = mask != NULL;
    hash = ns_hash_bytes(hash, &present, sizeof(present));
    if (!mask) { *valid = 0; return hash; }
    size_t begin = family == AF_INET ? 4 : 8, width = family == AF_INET ? 4 : 16;
    size_t maximum = family == AF_INET ? sizeof(struct sockaddr_in) : sizeof(struct sockaddr_in6);
    size_t length = mask->sa_len;
    if (length == 1 || length > maximum || (length >= 2 && mask->sa_family != 0 && mask->sa_family != family)) {
        *valid = 0; return hash;
    }
    unsigned char normalized[16] = {0};
    for (size_t i = 0; i < width && begin + i < length; ++i) normalized[i] = ((const unsigned char *)mask)[begin+i];
    return ns_hash_bytes(hash, normalized, width);
}
static inline struct ns_physical_snapshot ns_snapshot(const struct ifaddrs *addresses) {
    uint64_t sum = 0, bits = 0, count = 0;
    int online = 0, valid = 1;
    for (const struct ifaddrs *a = addresses; a; a = a->ifa_next) {
        if (!ns_physical_name(a->ifa_name) || !a->ifa_addr) continue;
        int family = a->ifa_addr->sa_family;
        if (family != AF_INET && family != AF_INET6) continue;
        uint64_t row = ns_hash_bytes(1469598103934665603ULL, a->ifa_name, strlen(a->ifa_name));
        row = ns_hash_bytes(row, &family, sizeof(family));
        unsigned flags = a->ifa_flags & (IFF_UP | IFF_RUNNING | IFF_BROADCAST | IFF_POINTOPOINT | IFF_LOOPBACK | IFF_MULTICAST);
        row = ns_hash_bytes(row, &flags, sizeof(flags));
        row = ns_hash_address(row, a->ifa_addr, family, &valid);
        row = ns_hash_mask(row, a->ifa_netmask, family, &valid);
        if (flags & (IFF_BROADCAST | IFF_POINTOPOINT)) row = ns_hash_address(row, a->ifa_dstaddr, family, &valid);
        sum += row; bits ^= row; count++;
        if (!(flags & IFF_UP) || !(flags & IFF_RUNNING) || !valid) continue;
        if (family == AF_INET) {
            uint32_t ip = ntohl(((const struct sockaddr_in *)a->ifa_addr)->sin_addr.s_addr);
            if (ip && (ip >> 16) != 0xa9fe && (ip >> 24) != 127 && (ip >> 28) < 14) online = 1;
        } else {
            const struct in6_addr *ip = &((const struct sockaddr_in6 *)a->ifa_addr)->sin6_addr;
            if (!IN6_IS_ADDR_LINKLOCAL(ip) && !IN6_IS_ADDR_UNSPECIFIED(ip) && !IN6_IS_ADDR_LOOPBACK(ip) && !IN6_IS_ADDR_MULTICAST(ip)) online = 1;
        }
    }
    uint64_t hash = ns_hash_bytes(1469598103934665603ULL, &sum, sizeof(sum));
    hash = ns_hash_bytes(hash, &bits, sizeof(bits));
    hash = ns_hash_bytes(hash, &count, sizeof(count));
    return (struct ns_physical_snapshot){hash, online && valid, valid};
}
/* A true default route differs from Northstar's split /1 and host routes.
 * Return -1 for malformed relevant input, 1 for /0 mutations, otherwise 0. */
struct ns_default_route { int family; unsigned index; unsigned scoped; uint64_t signature; int deleted; };
static inline int ns_default_route_details(const void *bytes, size_t size, struct ns_default_route *detail) {
    if (size < 4) return -1;
    const unsigned char *prefix = bytes;
    if (prefix[3] != RTM_ADD && prefix[3] != RTM_DELETE && prefix[3] != RTM_CHANGE && prefix[3] != RTM_REDIRECT) return 0;
    if (size < sizeof(struct rt_msghdr)) return -1;
    struct rt_msghdr h; memcpy(&h, bytes, sizeof(h));
    if (h.rtm_version != RTM_VERSION || h.rtm_msglen < sizeof(h) || h.rtm_msglen > size) return -1;
    if (h.rtm_type != RTM_ADD && h.rtm_type != RTM_DELETE && h.rtm_type != RTM_CHANGE && h.rtm_type != RTM_REDIRECT) return 0;
    if (h.rtm_errno || (h.rtm_flags & RTF_HOST)) return 0;
    if (!(h.rtm_addrs & RTA_DST) || (h.rtm_addrs & ~((1 << RTAX_MAX) - 1))) return -1;
    const unsigned char *cursor = (const unsigned char *)bytes + sizeof(h);
    const unsigned char *end = (const unsigned char *)bytes + h.rtm_msglen;
    int family = 0, destination_zero = 0, mask_zero = 0;
    unsigned flags = h.rtm_flags & (RTF_UP | RTF_GATEWAY | RTF_REJECT | RTF_BLACKHOLE);
    uint64_t signature = ns_hash_bytes(1469598103934665603ULL, &flags, sizeof(flags));
    signature = ns_hash_bytes(signature, &h.rtm_index, sizeof(h.rtm_index));
    for (int slot = 0; slot < RTAX_MAX; ++slot) {
        if (!(h.rtm_addrs & (1 << slot))) continue;
        if ((size_t)(end - cursor) < 2) return -1;
        size_t len = cursor[0], padded = (len ? len + 3 : 4) & ~(size_t)3;
        if (len > (size_t)(end - cursor) || padded > (size_t)(end - cursor)) return -1;
        if (slot == RTAX_DST) {
            family = cursor[1];
            size_t begin = family == AF_INET ? 4 : 8, stop = family == AF_INET ? 8 : 24;
            if (family != AF_INET && family != AF_INET6) return 0;
            if (len < stop) return -1;
            destination_zero = 1;
            for (size_t i = begin; i < stop; ++i) if (cursor[i]) destination_zero = 0;
            /* A validated nonzero destination cannot be a /0. Do not let
             * unrelated gateway or mask encodings turn tunnel/subnet route
             * notifications into physical-path invalidations. */
            if (!destination_zero) return 0;
            if (!(h.rtm_addrs & RTA_NETMASK)) return -1;
        } else if (slot == RTAX_GATEWAY) {
            int gateway_family = cursor[1];
            signature = ns_hash_bytes(signature, &gateway_family, sizeof(gateway_family));
            size_t begin = gateway_family == AF_INET ? 4 : 8, stop = gateway_family == AF_INET ? 8 : 28;
            if (gateway_family == AF_INET || gateway_family == AF_INET6) {
                if (gateway_family != family || len < stop) return -1;
                signature = ns_hash_bytes(signature, cursor + begin, stop - begin);
            } else {
                signature = ns_hash_bytes(signature, cursor, len);
            }
        } else if (slot == RTAX_NETMASK) {
            /* Darwin truncates trailing zeroes, including the entire /0 mask. */
            size_t begin = family == AF_INET ? 4 : 8, stop = family == AF_INET ? 8 : 24;
            size_t maximum = family == AF_INET ? sizeof(struct sockaddr_in) : sizeof(struct sockaddr_in6);
            /* Kernel route notifications also use 0xff in sa_family for
             * masks. This field describes an opaque bitmask, not a gateway
             * address family. Validate the extent before reading its bits. */
            if (len == 1 || len > maximum) return -1;
            mask_zero = 1;
            for (size_t i = begin; i < len && i < stop; ++i) if (cursor[i]) mask_zero = 0;
            if (!mask_zero) return 0;
        }
        cursor += padded;
    }
    if (!destination_zero || !mask_zero) return 0;
    if (detail) *detail = (struct ns_default_route){family, h.rtm_index, (h.rtm_flags & RTF_IFSCOPE) != 0, signature, h.rtm_type == RTM_DELETE};
    return 1;
}
static inline int ns_default_route_change(const void *bytes, size_t size) {
    return ns_default_route_details(bytes, size, NULL);
}
/* Bounded, queue-local history suppresses metric/expiry-only refreshes while
 * preserving gateway/interface/usable-flags changes and deletions. No raw
 * addresses are retained. Unknown or overflowed history stays conservative. */
struct ns_default_row { struct ns_default_route route; int present; };
struct ns_default_cache { struct ns_default_row rows[64]; unsigned count; };
static inline int ns_default_changed(struct ns_default_cache *cache, const void *bytes, size_t size) {
    struct ns_default_route route;
    int result = ns_default_route_details(bytes, size, &route);
    if (result != 1) {
        if (result < 0) memset(cache, 0, sizeof(*cache));
        return result;
    }
    for (unsigned i = 0; i < cache->count; ++i) {
        struct ns_default_row *row = &cache->rows[i];
        if (row->route.family != route.family || row->route.scoped != route.scoped ||
            (route.scoped && row->route.index != route.index)) continue;
        int changed = route.deleted ? row->present : (!row->present || row->route.signature != route.signature);
        row->present = !route.deleted; row->route = route;
        return changed;
    }
    if (cache->count < 64) cache->rows[cache->count++] = (struct ns_default_row){route, !route.deleted};
    return 1;
}
#endif
