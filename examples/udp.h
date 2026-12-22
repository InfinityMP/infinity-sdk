/* A UDP socket, on Windows and Linux: for the examples. A game has its own. */
#ifndef UDP_H
#define UDP_H

#include <stdio.h>
#include <string.h>
#ifdef _WIN32
#include <winsock2.h>
#include <windows.h>
#include <ws2tcpip.h>
#define nap() Sleep(16)
typedef int socklen;
#else
#include <arpa/inet.h>
#include <fcntl.h>
#include <netdb.h>
#include <sys/socket.h>
#include <unistd.h>
#define nap() usleep(16000)
typedef socklen_t socklen;
#endif

typedef struct sockaddr_in Address;

/* port 0: any. -1 when it cannot be had. */
static int udp_open(unsigned short port) {
    Address a = {.sin_family = AF_INET, .sin_port = htons(port)};
#ifdef _WIN32
    WSADATA w;
    u_long on = 1;
    WSAStartup(MAKEWORD(2, 2), &w);
#endif
    int s = (int)socket(AF_INET, SOCK_DGRAM, 0);
    if (s < 0 || bind(s, (struct sockaddr *)&a, sizeof a) != 0) return -1;
#ifdef _WIN32
    ioctlsocket(s, FIONBIO, &on);
#else
    fcntl(s, F_SETFL, O_NONBLOCK);
#endif
    return s;
}

static void udp_send(int s, const Address *to, const char *kind, const char *text) {
    char d[1400];
    int n = snprintf(d, sizeof d, "%s %s", kind, text);
    if (n > 0 && n < (int)sizeof d) sendto(s, d, n, 0, (const struct sockaddr *)to, sizeof *to);
}

/* The next datagram, as text: 1, or 0 when there is none. */
static int udp_receive(int s, Address *from, char *out, int cap) {
    socklen size = sizeof *from;
    int n = (int)recvfrom(s, out, cap - 1, 0, (struct sockaddr *)from, &size);
    if (n < 0) return 0;
    out[n] = 0;
    return 1;
}

static int same_address(const Address *a, const Address *b) {
    return a->sin_addr.s_addr == b->sin_addr.s_addr && a->sin_port == b->sin_port;
}

#endif