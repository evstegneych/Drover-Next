#ifndef DROVER_PROTOCOL_H
#define DROVER_PROTOCOL_H

#include <stdint.h>

#define DROVER_VERSION 1u
#define DROVER_MAX_PACKET 9216u
#define DROVER_DEVICE_TYPE 0x8337u
#define DROVER_IOCTL(function, access) ((DROVER_DEVICE_TYPE << 16) | ((access) << 14) | ((function) << 2))
#define DROVER_GET_VERSION DROVER_IOCTL(0x800u, 1u)
#define DROVER_READ_PACKET DROVER_IOCTL(0x801u, 1u)
#define DROVER_INJECT_PACKET DROVER_IOCTL(0x802u, 2u)

typedef struct _DROVER_ROUTE {
    uint32_t InterfaceIndex;
    uint32_t SubInterfaceIndex;
    uint32_t CompartmentId;
} DROVER_ROUTE;

typedef struct _DROVER_FRAME {
    DROVER_ROUTE Route;
    uint32_t Length;
} DROVER_FRAME;

typedef struct _DROVER_FLOW {
    uint8_t Version;
    uint8_t Protocol;
    uint16_t LocalPort;
    uint16_t RemotePort;
    uint8_t Local[16];
    uint8_t Remote[16];
} DROVER_FLOW;

int DroverParsePacket(const uint8_t *bytes, uint32_t length, int outbound, DROVER_FLOW *flow);
int DroverParsePacketPrefix(const uint8_t *bytes, uint32_t available, uint32_t length, int outbound, DROVER_FLOW *flow);

#endif
