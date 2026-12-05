#include <netdb.h>
#include <netinet/in.h>
#include <sys/socket.h>

typedef enum {
    VITA_TCP_STREAM,
    VITA_TCP_LISTENER,
    VITA_UDP
} VitaSocketKind;

typedef struct VitaSocket VitaSocket;
struct VitaSocket {
    VitaSocket *next;
    int64_t handle;
    int descriptor;
    VitaSocketKind kind;
};

VitaSocket *__vita_net_sockets;

/* The interpreter moves its session's registry under the host binding lock. */
void *__vita_net_swap(void *registry) {
    VitaSocket *previous = __vita_net_sockets;
    __vita_net_sockets = registry;
    return previous;
}

void __vita_net_cleanup(void *registry) {
    VitaSocket *entry = registry;
    while (entry) {
        VitaSocket *next = entry->next;
        close(entry->descriptor);
        free(entry);
        entry = next;
    }
}

static VitaSocket **net_find(int64_t handle) {
    VitaSocket **entry = &__vita_net_sockets;
    while (*entry && (*entry)->handle != handle) entry = &(*entry)->next;
    return entry;
}

static const char *net_register(int descriptor, VitaSocketKind kind, size_t *out) {
    int64_t handle;
    do {
        uint64_t random;
        if (!service_entropy(&random, sizeof random)) {
            close(descriptor);
            return service_error("cannot allocate a socket handle", out);
        }
        handle = (int64_t)(random & INT64_MAX);
    } while (!handle || *net_find(handle));

    VitaSocket *entry = allocate(sizeof *entry);
    *entry = (VitaSocket){__vita_net_sockets, handle, descriptor, kind};
    __vita_net_sockets = entry;
    return service_number(handle, out);
}

static VitaSocket *net_lookup(Text token, VitaSocketKind kind) {
    VitaSocket *entry = *net_find(integer(token));
    return entry && entry->kind == kind ? entry : NULL;
}

static int net_address(Text host, long port, int type, bool passive, struct addrinfo **out) {
    if (port < 0 || port > 65535 || (!passive && (!host.length || !port)) ||
        memchr(host.data, '\0', host.length)) return EAI_NONAME;
    char service[6];
    snprintf(service, sizeof service, "%ld", port);
    char *name = host.length ? string(host) : NULL;
    struct addrinfo hints = {
        .ai_family = AF_UNSPEC,
        .ai_socktype = type,
        .ai_flags = AI_NUMERICSERV | (passive ? AI_PASSIVE : 0),
    };
    int status = getaddrinfo(name, service, &hints, out);
    free(name);
    return status;
}

BINDING(net_resolve) {
    struct addrinfo *addresses;
    int status = net_address((Text){input, length}, 1, SOCK_STREAM, false, &addresses);
    if (status != 0) return service_error("cannot resolve host", out);
    char address[NI_MAXHOST];
    status = getnameinfo(addresses->ai_addr, addresses->ai_addrlen, address, sizeof address,
                         NULL, 0, NI_NUMERICHOST);
    freeaddrinfo(addresses);
    if (status != 0) return service_error("cannot format network address", out);
    return service_value(address, out);
}

static const char *net_open(Text packed, VitaSocketKind kind, size_t *out) {
    Text host;
    long port = integer(split(packed.data, packed.length, &host));
    bool passive = kind != VITA_TCP_STREAM;
    int type = kind == VITA_UDP ? SOCK_DGRAM : SOCK_STREAM;
    struct addrinfo *addresses;
    if (net_address(host, port, type, passive, &addresses) != 0) {
        return service_error("cannot resolve socket address", out);
    }
    int descriptor = -1;
    for (struct addrinfo *addr = addresses; addr; addr = addr->ai_next) {
        descriptor = socket(addr->ai_family, addr->ai_socktype | SOCK_CLOEXEC, addr->ai_protocol);
        if (descriptor < 0) continue;

        if (kind == VITA_TCP_LISTENER) {
            int enable = 1;
            setsockopt(descriptor, SOL_SOCKET, SO_REUSEADDR, &enable, sizeof enable);
        }
        int status = passive ? bind(descriptor, addr->ai_addr, addr->ai_addrlen)
                             : connect(descriptor, addr->ai_addr, addr->ai_addrlen);
        if (status == 0 && (kind != VITA_TCP_LISTENER || listen(descriptor, SOMAXCONN) == 0)) break;
        close(descriptor);
        descriptor = -1;
    }
    freeaddrinfo(addresses);
    if (descriptor < 0) return service_error(passive ? "cannot bind socket" : "cannot connect TCP socket", out);
    return net_register(descriptor, kind, out);
}

BINDING(net_tcp_connect) { return net_open((Text){input, length}, VITA_TCP_STREAM, out); }
BINDING(net_tcp_listen) { return net_open((Text){input, length}, VITA_TCP_LISTENER, out); }
BINDING(net_udp_bind) { return net_open((Text){input, length}, VITA_UDP, out); }

BINDING(net_tcp_accept) {
    VitaSocket *listener = net_lookup((Text){input, length}, VITA_TCP_LISTENER);
    if (!listener) return service_error("invalid TCP listener handle", out);
    int descriptor;
    do {
        descriptor = accept4(listener->descriptor, NULL, NULL, SOCK_CLOEXEC);
    } while (descriptor < 0 && errno == EINTR);
    if (descriptor < 0) return service_error("cannot accept TCP connection", out);
    return net_register(descriptor, VITA_TCP_STREAM, out);
}

BINDING(net_local_port) {
    VitaSocket *entry = *net_find(integer((Text){input, length}));
    if (!entry) return service_error("invalid socket handle", out);
    struct sockaddr_storage address;
    socklen_t size = sizeof address;
    if (getsockname(entry->descriptor, (struct sockaddr *)&address, &size) < 0) {
        return service_error("cannot read local socket address", out);
    }
    if (address.ss_family == AF_INET) {
        return service_number(ntohs(((struct sockaddr_in *)&address)->sin_port), out);
    }
    if (address.ss_family == AF_INET6) {
        return service_number(ntohs(((struct sockaddr_in6 *)&address)->sin6_port), out);
    }
    return service_error("unsupported socket address family", out);
}

static int net_nibble(unsigned char digit) {
    if (digit >= '0' && digit <= '9') return digit - '0';
    if (digit >= 'a' && digit <= 'f') return digit - 'a' + 10;
    if (digit >= 'A' && digit <= 'F') return digit - 'A' + 10;
    return -1;
}

static unsigned char *net_decode(Text hex) {
    if (hex.length % 2 || hex.length / 2 > VITA_SERVICE_LIMIT) return NULL;
    unsigned char *buffer = allocate(hex.length / 2 + 1);
    for (size_t i = 0; i < hex.length; i += 2) {
        int high = net_nibble((unsigned char)hex.data[i]);
        int low = net_nibble((unsigned char)hex.data[i + 1]);
        if (high < 0 || low < 0) {
            free(buffer);
            return NULL;
        }
        buffer[i / 2] = (unsigned char)(high * 16 + low);
    }
    return buffer;
}

BINDING(net_tcp_send) {
    Text hex;
    VitaSocket *entry = net_lookup(split(input, length, &hex), VITA_TCP_STREAM);
    if (!entry) return service_error("invalid TCP stream handle", out);
    unsigned char *bytes = net_decode(hex);
    if (!bytes) return service_error("invalid or oversized hex payload", out);
    ssize_t count;
    do {
        count = send(entry->descriptor, bytes, hex.length / 2, MSG_NOSIGNAL);
    } while (count < 0 && errno == EINTR);
    free(bytes);
    if (count < 0) return service_error("cannot send TCP data", out);
    return service_number(count, out);
}

BINDING(net_udp_send) {
    Text args, host, hex;
    VitaSocket *entry = net_lookup(split(input, length, &args), VITA_UDP);
    if (!entry) return service_error("invalid UDP socket handle", out);
    long port = integer(split(args.data, args.length, &args));
    host = split_sized(args, &hex);
    unsigned char *bytes = net_decode(hex);
    if (!bytes) return service_error("invalid or oversized hex payload", out);
    struct addrinfo *addresses;
    if (net_address(host, port, SOCK_DGRAM, false, &addresses) != 0) {
        free(bytes);
        return service_error("cannot resolve UDP destination", out);
    }
    ssize_t count = -1;
    for (struct addrinfo *addr = addresses; addr; addr = addr->ai_next) {
        do {
            count = sendto(entry->descriptor, bytes, hex.length / 2, MSG_NOSIGNAL,
                           addr->ai_addr, addr->ai_addrlen);
        } while (count < 0 && errno == EINTR);
        if (count >= 0) break;
        if (errno != EAFNOSUPPORT && errno != EINVAL) break;
    }
    freeaddrinfo(addresses);
    free(bytes);
    if (count < 0) return service_error("cannot send UDP datagram", out);
    return service_number(count, out);
}

static const char *net_receive(Text packed, VitaSocketKind kind, size_t *out) {
    Text maximum;
    VitaSocket *entry = net_lookup(split(packed.data, packed.length, &maximum), kind);
    if (!entry) return service_error("invalid receive socket handle", out);
    long limit = integer(maximum);
    if (limit < 1 || limit > VITA_SERVICE_LIMIT) return service_error("receive size is out of range", out);

    unsigned char *bytes = allocate((size_t)limit);
    ssize_t count;
    do {
        count = recv(entry->descriptor, bytes, (size_t)limit, kind == VITA_UDP ? MSG_TRUNC : 0);
    } while (count < 0 && errno == EINTR);
    const char *reply;
    if (count < 0) reply = service_error("cannot receive socket data", out);
    else if (count > limit) reply = service_error("UDP datagram exceeded receive size", out);
    else reply = service_hex(bytes, (size_t)count, out);
    free(bytes);
    return reply;
}

BINDING(net_tcp_recv) { return net_receive((Text){input, length}, VITA_TCP_STREAM, out); }
BINDING(net_udp_recv) { return net_receive((Text){input, length}, VITA_UDP, out); }

BINDING(net_close) {
    VitaSocket **location = net_find(integer((Text){input, length}));
    VitaSocket *entry = *location;
    if (!entry) return literal("0", out);
    *location = entry->next;
    int status = close(entry->descriptor);
    free(entry);
    return literal(status == 0 ? "1" : "0", out);
}
