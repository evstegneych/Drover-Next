#include "protocol.h"

static uint16_t Read16(const uint8_t *bytes)
{
    return (uint16_t)(((uint16_t)bytes[0] << 8) | bytes[1]);
}

int DroverParsePacketPrefix(const uint8_t *bytes, uint32_t available, uint32_t length, int outbound, DROVER_FLOW *flow)
{
    uint32_t addressSize, offset, source, destination, i;
    uint8_t version, next;
    if (available == 0 || available > length) return 0;
    version = bytes[0] >> 4;
    if (version == 4) {
        if (available < 20 || Read16(bytes + 2) != length || (Read16(bytes + 6) & 0x3fffu)) return 0;
        offset = (bytes[0] & 15u) * 4u;
        if (offset < 20) return 0;
        next = bytes[9];
        addressSize = 4;
        source = 12;
        destination = 16;
    } else if (version == 6) {
        if (available < 40 || 40u + Read16(bytes + 4) != length) return 0;
        offset = 40;
        next = bytes[6];
        addressSize = 16;
        source = 8;
        destination = 24;
        for (i = 0; i < 8 && (next == 0 || next == 43 || next == 60); ++i) {
            if (offset + 2 > available) return 0;
            next = bytes[offset];
            offset += 8u * (1u + bytes[offset + 1]);
        }
    } else {
        return 0;
    }

    if ((next != 6 && next != 17) || offset + 4 > available ||
        offset + (next == 6 ? 20u : 8u) > length) return 0;
    flow->Version = version;
    flow->Protocol = next;
    flow->LocalPort = Read16(bytes + offset + (outbound ? 0 : 2));
    flow->RemotePort = Read16(bytes + offset + (outbound ? 2 : 0));
    for (i = 0; i < 16; ++i) {
        flow->Local[i] = i < addressSize ? bytes[(outbound ? source : destination) + i] : 0;
        flow->Remote[i] = i < addressSize ? bytes[(outbound ? destination : source) + i] : 0;
    }
    return flow->LocalPort != 0 && flow->RemotePort != 0;
}

int DroverParsePacket(const uint8_t *bytes, uint32_t length, int outbound, DROVER_FLOW *flow)
{
    return DroverParsePacketPrefix(bytes, length, length, outbound, flow);
}
