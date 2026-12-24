// Flat wrappers around the socket structs whose layout differs between
// platforms (sockaddr_in's sin_len on BSDs, ifaddrs' broadcast/destination
// union, servent), for lib/socket.rs.

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/un.h>

int nat_socket_family(const void *address, size_t length) {
    if (length < offsetof(struct sockaddr, sa_family) + sizeof(sa_family_t))
        return -1;
    return ((const struct sockaddr *)address)->sa_family;
}

size_t nat_socket_unix_path_max(void) {
    struct sockaddr_un un;
    return sizeof(un.sun_path);
}

// Writes a sockaddr_un for `path` to `out`, which must hold a
// struct sockaddr_un. Returns its size, or 0 when the path is too long.
size_t nat_socket_pack_unix(const char *path, size_t length, void *out) {
    struct sockaddr_un un;
    if (length > sizeof(un.sun_path))
        return 0;
    memset(&un, 0, sizeof(un));
    un.sun_family = AF_UNIX;
    memcpy(un.sun_path, path, length);
    memcpy(out, &un, sizeof(un));
#ifdef __linux__
    // For abstract sockets every byte in the supplied length is part of the name.
    if (length == 0 || path[0] == '\0')
        return offsetof(struct sockaddr_un, sun_path) + length;
#endif
    return sizeof(un);
}

// Finds the path in a sockaddr_un. Returns 0, or -1 when `address` isn't an
// AF_UNIX sockaddr.
int nat_socket_unpack_unix(const void *address, size_t length, const char **path, size_t *path_length) {
    struct sockaddr_un un;
    if (length < offsetof(struct sockaddr_un, sun_path) || length > sizeof(un))
        return -1;
    memset(&un, 0, sizeof(un));
    memcpy(&un, address, length);
    if (un.sun_family != AF_UNIX)
        return -1;
    const char *start = (const char *)address + offsetof(struct sockaddr_un, sun_path);
    size_t available = length - offsetof(struct sockaddr_un, sun_path);
    // MRI strips trailing padding but preserves leading and embedded NULs.
    while (available && start[available - 1] == '\0')
        available--;
    *path = start;
    *path_length = available;
    return 0;
}

// Reads the port and numeric host of an AF_INET or AF_INET6 sockaddr.
// Returns the family, or -1 for any other sockaddr (or a short one).
int nat_socket_unpack_inet(const void *address, size_t length, int *port, char *host, size_t host_size) {
    struct sockaddr_storage storage;
    memset(&storage, 0, sizeof(storage));
    memcpy(&storage, address, length < sizeof(storage) ? length : sizeof(storage));
    switch (storage.ss_family) {
    case AF_INET: {
        const struct sockaddr_in *in = (const struct sockaddr_in *)&storage;
        if (!inet_ntop(AF_INET, &in->sin_addr, host, host_size))
            return -1;
        *port = ntohs(in->sin_port);
        return AF_INET;
    }
    case AF_INET6: {
        const struct sockaddr_in6 *in6 = (const struct sockaddr_in6 *)&storage;
        if (!inet_ntop(AF_INET6, &in6->sin6_addr, host, host_size))
            return -1;
        *port = ntohs(in6->sin6_port);
        return AF_INET6;
    }
    default:
        return -1;
    }
}

size_t nat_socket_sockaddr_length(int family) {
    switch (family) {
    case AF_INET:
        return sizeof(struct sockaddr_in);
    case AF_INET6:
        return sizeof(struct sockaddr_in6);
    case AF_UNIX:
        return sizeof(struct sockaddr_un);
    default:
        return 0;
    }
}

int nat_socket_getaddrinfo(const char *node, const char *service, int family, int socktype, int protocol, int flags, void **result) {
    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = family;
    hints.ai_socktype = socktype;
    hints.ai_protocol = protocol;
    hints.ai_flags = flags;
    return getaddrinfo(node, service, &hints, (struct addrinfo **)result);
}

// Reads one getaddrinfo result and returns the next one (or NULL).
void *nat_socket_addrinfo_read(void *entry, const void **address, size_t *address_length, int *family, int *socktype,
    int *protocol, const char **canonname) {
    struct addrinfo *info = entry;
    *address = info->ai_addr;
    *address_length = info->ai_addrlen;
    *family = info->ai_family;
    *socktype = info->ai_socktype;
    *protocol = info->ai_protocol;
    *canonname = info->ai_canonname;
    return info->ai_next;
}

void nat_socket_freeaddrinfo(void *result) {
    freeaddrinfo(result);
}

// The values lib/socket.rs needs, in the order of its `Constant` enum.
int nat_socket_constant(int which) {
    static const int values[] = {
        SOL_SOCKET,
        SO_ERROR,
        MSG_DONTWAIT,
        EAGAIN,
        EWOULDBLOCK,
        EINTR,
        EINPROGRESS,
        EALREADY,
        EISCONN,
        ECONNREFUSED,
        EHOSTUNREACH,
        F_GETFL,
        F_SETFL,
        F_SETFD,
        FD_CLOEXEC,
        O_NONBLOCK,
        POLLIN,
        POLLOUT,
        EAI_SYSTEM,
        AF_INET6,
        NI_NAMEREQD,
    };
    if (which < 0 || (size_t)which >= sizeof(values) / sizeof(values[0]))
        return 0;
    return values[which];
}

// Reads one getifaddrs entry and returns the next one (or NULL). The
// broadcast address is set only for IFF_BROADCAST interfaces and the
// destination only for IFF_POINTOPOINT ones.
void *nat_socket_ifaddrs_read(void *entry, const char **name, unsigned int *flags, unsigned int *index, const void **address,
    const void **netmask, const void **broadcast, const void **destination) {
    struct ifaddrs *it = entry;
    *name = it->ifa_name;
    *flags = it->ifa_flags;
    *index = if_nametoindex(it->ifa_name);
    *address = it->ifa_addr;
    *netmask = it->ifa_netmask;
#ifdef __APPLE__
    *broadcast = (it->ifa_flags & IFF_BROADCAST) ? it->ifa_dstaddr : NULL;
    *destination = (it->ifa_flags & IFF_POINTOPOINT) ? it->ifa_dstaddr : NULL;
#else
    *broadcast = (it->ifa_flags & IFF_BROADCAST) ? it->ifa_ifu.ifu_broadaddr : NULL;
    *destination = (it->ifa_flags & IFF_POINTOPOINT) ? it->ifa_ifu.ifu_dstaddr : NULL;
#endif
    return it->ifa_next;
}

// getservbyname and getservbyport return libc's one static servent, so
// lookups take this lock and copy what they need before releasing it.
static pthread_mutex_t servent_lock = PTHREAD_MUTEX_INITIALIZER;

int nat_socket_getservbyname(const char *name, const char *protocol, int *port) {
    pthread_mutex_lock(&servent_lock);
    struct servent *entry = getservbyname(name, protocol);
    if (entry)
        *port = ntohs(entry->s_port);
    pthread_mutex_unlock(&servent_lock);
    return entry ? 0 : -1;
}

// Copies the service name for `port` into `name` (NUL-terminated, truncated
// to fit). Returns -1 when there is no such service.
int nat_socket_getservbyport(int port, const char *protocol, char *name, size_t size) {
    pthread_mutex_lock(&servent_lock);
    struct servent *entry = getservbyport(htons((uint16_t)port), protocol);
    if (entry && size > 0)
        snprintf(name, size, "%s", entry->s_name);
    pthread_mutex_unlock(&servent_lock);
    return entry ? 0 : -1;
}
