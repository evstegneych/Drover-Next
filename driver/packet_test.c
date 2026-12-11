#include "protocol.h"
#include <assert.h>
#include <stdio.h>

int main(void)
{
    uint8_t v4[28] = {0x45, 0, 0, 28, 0, 0, 0x40, 0, 64, 17,
        0, 0, 192, 0, 2, 1, 198, 51, 100, 4, 0xc3, 0x50, 0x0d, 0x96, 0, 8};
    uint8_t v6[56] = {0x60, 0, 0, 0, 0, 16, 60, 64};
    DROVER_FLOW flow;

    assert(DroverParsePacket(v4, sizeof(v4), 1, &flow));
    assert(flow.Version == 4 && flow.Protocol == 17 && flow.LocalPort == 50000 && flow.RemotePort == 3478);
    assert(flow.Local[0] == 192 && flow.Remote[3] == 4);
    assert(DroverParsePacket(v4, sizeof(v4), 0, &flow));
    assert(flow.LocalPort == 3478 && flow.Local[0] == 198);
    assert(!DroverParsePacket(v4, sizeof(v4) - 1, 1, &flow));
    v4[6] = 0x20;
    assert(!DroverParsePacket(v4, sizeof(v4), 1, &flow));

    v6[8] = 0x20;
    v6[24] = 0x26;
    v6[40] = 17;
    v6[48] = 0xc3;
    v6[49] = 0x50;
    v6[50] = 0x01;
    v6[51] = 0xbb;
    v6[53] = 8;
    assert(DroverParsePacket(v6, sizeof(v6), 1, &flow));
    assert(flow.Version == 6 && flow.Local[0] == 0x20 && flow.Remote[0] == 0x26);
    assert(flow.LocalPort == 50000 && flow.RemotePort == 443);
    v6[41] = 4;
    assert(!DroverParsePacket(v6, sizeof(v6), 1, &flow));
    puts("Native WFP packet parser tests passed");
    return 0;
}
