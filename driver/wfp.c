#include <ntddk.h>
#include <ndis.h>
#include <fwpsk.h>
#include <wdmsec.h>
#include "protocol.h"

#define TAG 'rvRD'
#define QUEUE_LIMIT 256u
#define FLOW_SLOTS 4096u
#define SEARCH_SLOTS 16u
#define FLOW_TIMEOUT (300ull * 10000000ull)
#define DROVER_GUID(n) {0xe7648d1c, 0xab05, 0x4d6e, {0xa8,0x1e,0x28,0x88,0x94,0x75,0x21,n}}

static const GUID DeviceClass = DROVER_GUID(0x10);
static const GUID CalloutKeys[] = {
    DROVER_GUID(1), DROVER_GUID(2), DROVER_GUID(3),
    DROVER_GUID(4), DROVER_GUID(5), DROVER_GUID(6)
};
static UNICODE_STRING DeviceName = RTL_CONSTANT_STRING(L"\\Device\\DroverNextWfp");
static UNICODE_STRING DosName = RTL_CONSTANT_STRING(L"\\DosDevices\\Global\\DroverNextWfp");
static UNICODE_STRING DeviceAcl = RTL_CONSTANT_STRING(L"D:P(A;;GA;;;SY)(A;;GA;;;BA)");

typedef struct _FLOW_SLOT {
    DROVER_FLOW Flow;
    UINT64 LastSeen;
    UINT64 Endpoint;
    ULONG Compartment;
    BOOLEAN Used;
} FLOW_SLOT;

typedef struct _PACKET_NODE {
    LIST_ENTRY Link;
    DROVER_FRAME Frame;
    UCHAR Bytes[ANYSIZE_ARRAY];
} PACKET_NODE;

typedef struct _INJECT_PACKET {
    PMDL Mdl;
    UCHAR Bytes[ANYSIZE_ARRAY];
} INJECT_PACKET;

static PDEVICE_OBJECT Device;
static KSPIN_LOCK FlowLock, QueueLock;
static LIST_ENTRY Queue;
static ULONG Queued;
static volatile LONG ClientOpen;
static FLOW_SLOT Flows[FLOW_SLOTS];
static HANDLE Injection[2];
static NDIS_HANDLE Pool;
static UINT32 Callouts[RTL_NUMBER_OF(CalloutKeys)];

static UINT32 FlowHash(const DROVER_FLOW *flow, ULONG compartment)
{
    UINT32 hash = (2166136261u ^ compartment) * 16777619u;
    UINT32 i;
    hash = (hash ^ flow->Protocol) * 16777619u;
    hash = (hash ^ flow->RemotePort) * 16777619u;
    hash = (hash ^ flow->LocalPort) * 16777619u;
    for (i = 0; i < RTL_NUMBER_OF(flow->Remote); ++i) {
        hash = (hash ^ flow->Remote[i]) * 16777619u;
    }
    return hash;
}

static BOOLEAN SamePeer(const DROVER_FLOW *lhs, const DROVER_FLOW *rhs)
{
    return lhs->Version == rhs->Version && lhs->Protocol == rhs->Protocol &&
        lhs->RemotePort == rhs->RemotePort && lhs->LocalPort == rhs->LocalPort &&
        RtlCompareMemory(lhs->Remote, rhs->Remote, sizeof(lhs->Remote)) == sizeof(lhs->Remote);
}

static void RememberFlow(const DROVER_FLOW *flow, ULONG compartment, UINT64 endpoint)
{
    KIRQL irql;
    ULONG start = FlowHash(flow, compartment);
    ULONG i;
    UINT64 now;
    FLOW_SLOT *selected = NULL;
    KeAcquireSpinLock(&FlowLock, &irql);
    now = KeQueryInterruptTime();
    if (!InterlockedCompareExchange(&ClientOpen, 0, 0)) {
        KeReleaseSpinLock(&FlowLock, irql);
        return;
    }
    for (i = 0; i < SEARCH_SLOTS; ++i) {
        FLOW_SLOT *slot = &Flows[(start + i) % FLOW_SLOTS];
        if (slot->Used && slot->Compartment == compartment && SamePeer(&slot->Flow, flow) &&
            RtlCompareMemory(slot->Flow.Local, flow->Local, sizeof(flow->Local)) == sizeof(flow->Local)) {
            selected = slot;
            break;
        }
        if (!selected && (!slot->Used || now - slot->LastSeen > FLOW_TIMEOUT)) selected = slot;
    }
    if (selected) {
        selected->Flow = *flow;
        selected->Compartment = compartment;
        selected->Endpoint = endpoint;
        selected->LastSeen = now;
        selected->Used = TRUE;
    }
    KeReleaseSpinLock(&FlowLock, irql);
}

static BOOLEAN IsSelectedFlow(const DROVER_FLOW *flow, ULONG compartment)
{
    static const UINT8 unspecified[16] = {0};
    KIRQL irql;
    ULONG start = FlowHash(flow, compartment);
    ULONG i;
    FLOW_SLOT *match = NULL;
    UINT64 now;
    KeAcquireSpinLock(&FlowLock, &irql);
    now = KeQueryInterruptTime();
    for (i = 0; i < SEARCH_SLOTS; ++i) {
        FLOW_SLOT *slot = &Flows[(start + i) % FLOW_SLOTS];
        if (!slot->Used || slot->Compartment != compartment || now - slot->LastSeen > FLOW_TIMEOUT ||
            !SamePeer(&slot->Flow, flow)) continue;
        if (RtlCompareMemory(slot->Flow.Local, flow->Local, sizeof(flow->Local)) == sizeof(flow->Local)) {
            match = slot;
            break;
        }
        if (RtlCompareMemory(slot->Flow.Local, unspecified, sizeof(unspecified)) == sizeof(unspecified)) {
            match = slot;
        }
    }
    if (match) match->LastSeen = now;
    KeReleaseSpinLock(&FlowLock, irql);
    return match != NULL;
}

static ULONG Compartment(const FWP_VALUE0 *value, const FWPS_INCOMING_METADATA_VALUES0 *meta)
{
    if (value->type == FWP_UINT32) return value->uint32;
    return FWPS_IS_METADATA_FIELD_PRESENT(meta, FWPS_METADATA_FIELD_COMPARTMENT_ID) ?
        meta->compartmentId : UNSPECIFIED_COMPARTMENT_ID;
}

static void ReadAddress(const FWP_VALUE0 *value, BOOLEAN v4, UINT8 *address)
{
    if (v4 && value->type == FWP_UINT32) {
        address[0] = (UINT8)(value->uint32 >> 24);
        address[1] = (UINT8)(value->uint32 >> 16);
        address[2] = (UINT8)(value->uint32 >> 8);
        address[3] = (UINT8)value->uint32;
    } else if (!v4 && value->type == FWP_BYTE_ARRAY16_TYPE && value->byteArray16) {
        RtlCopyMemory(address, value->byteArray16->byteArray16, 16);
    }
}

#define CLASSIFY_ARGS const FWPS_INCOMING_VALUES0 *incoming, \
    const FWPS_INCOMING_METADATA_VALUES0 *meta, void *layerData, \
    const FWPS_FILTER0 *filter, UINT64 flowContext, FWPS_CLASSIFY_OUT0 *out

static void NTAPI Track(CLASSIFY_ARGS)
{
    DROVER_FLOW flow = {0};
    const FWPS_INCOMING_VALUE0 *v = incoming->incomingValue;
    BOOLEAN v4 = incoming->layerId == FWPS_LAYER_ALE_AUTH_CONNECT_V4;
    UINT64 endpoint;
    UNREFERENCED_PARAMETER(layerData);
    UNREFERENCED_PARAMETER(filter);
    UNREFERENCED_PARAMETER(flowContext);

    if (out->rights & FWPS_RIGHT_ACTION_WRITE) out->actionType = FWP_ACTION_CONTINUE;
    if (!InterlockedCompareExchange(&ClientOpen, 0, 0) ||
        !FWPS_IS_METADATA_FIELD_PRESENT(meta, FWPS_METADATA_FIELD_TRANSPORT_ENDPOINT_HANDLE)) return;
    endpoint = meta->transportEndpointHandle;
    flow.Version = v4 ? 4 : 6;
    flow.Protocol = v[v4 ? FWPS_FIELD_ALE_AUTH_CONNECT_V4_IP_PROTOCOL :
        FWPS_FIELD_ALE_AUTH_CONNECT_V6_IP_PROTOCOL].value.uint8;
    if (flow.Protocol != IPPROTO_TCP && flow.Protocol != IPPROTO_UDP) return;
    flow.LocalPort = v[v4 ? FWPS_FIELD_ALE_AUTH_CONNECT_V4_IP_LOCAL_PORT :
        FWPS_FIELD_ALE_AUTH_CONNECT_V6_IP_LOCAL_PORT].value.uint16;
    flow.RemotePort = v[v4 ? FWPS_FIELD_ALE_AUTH_CONNECT_V4_IP_REMOTE_PORT :
        FWPS_FIELD_ALE_AUTH_CONNECT_V6_IP_REMOTE_PORT].value.uint16;
    if (!flow.LocalPort || !flow.RemotePort || !endpoint) return;
    ReadAddress(&v[v4 ? FWPS_FIELD_ALE_AUTH_CONNECT_V4_IP_LOCAL_ADDRESS :
        FWPS_FIELD_ALE_AUTH_CONNECT_V6_IP_LOCAL_ADDRESS].value, v4, flow.Local);
    ReadAddress(&v[v4 ? FWPS_FIELD_ALE_AUTH_CONNECT_V4_IP_REMOTE_ADDRESS :
        FWPS_FIELD_ALE_AUTH_CONNECT_V6_IP_REMOTE_ADDRESS].value, v4, flow.Remote);
    RememberFlow(&flow, Compartment(&v[v4 ? FWPS_FIELD_ALE_AUTH_CONNECT_V4_COMPARTMENT_ID :
        FWPS_FIELD_ALE_AUTH_CONNECT_V6_COMPARTMENT_ID].value, meta), endpoint);
}

static void NTAPI Forget(CLASSIFY_ARGS)
{
    KIRQL irql;
    ULONG i;
    UNREFERENCED_PARAMETER(incoming);
    UNREFERENCED_PARAMETER(layerData);
    UNREFERENCED_PARAMETER(filter);
    UNREFERENCED_PARAMETER(flowContext);
    if (out->rights & FWPS_RIGHT_ACTION_WRITE) out->actionType = FWP_ACTION_CONTINUE;
    if (!FWPS_IS_METADATA_FIELD_PRESENT(meta, FWPS_METADATA_FIELD_TRANSPORT_ENDPOINT_HANDLE)) return;
    KeAcquireSpinLock(&FlowLock, &irql);
    for (i = 0; i < FLOW_SLOTS; ++i) {
        if (Flows[i].Used && Flows[i].Endpoint == meta->transportEndpointHandle) Flows[i].Used = FALSE;
    }
    KeReleaseSpinLock(&FlowLock, irql);
}

static void NTAPI Capture(CLASSIFY_ARGS)
{
    KIRQL irql;
    NET_BUFFER_LIST *list = layerData;
    NET_BUFFER *buffer;
    ULONG length, prefixLength;
    UCHAR prefix[256];
    UCHAR *bytes;
    DROVER_FLOW flow;
    DROVER_ROUTE route;
    PACKET_NODE *packet;
    BOOLEAN v4 = incoming->layerId == FWPS_LAYER_OUTBOUND_IPPACKET_V4;
    const FWPS_INCOMING_VALUE0 *v = incoming->incomingValue;
    UINT32 flags = v[v4 ? FWPS_FIELD_OUTBOUND_IPPACKET_V4_FLAGS : FWPS_FIELD_OUTBOUND_IPPACKET_V6_FLAGS].value.uint32;
    UNREFERENCED_PARAMETER(filter);
    UNREFERENCED_PARAMETER(flowContext);

    if ((out->rights & FWPS_RIGHT_ACTION_WRITE) == 0) return;
    out->actionType = FWP_ACTION_CONTINUE;
    if (!InterlockedCompareExchange(&ClientOpen, 0, 0) || (flags & FWP_CONDITION_FLAG_IS_LOOPBACK) ||
        !list || NET_BUFFER_LIST_NEXT_NBL(list)) return;
    buffer = NET_BUFFER_LIST_FIRST_NB(list);
    if (!buffer || NET_BUFFER_NEXT_NB(buffer)) return;
    length = NET_BUFFER_DATA_LENGTH(buffer);
    if (length == 0 || length > DROVER_MAX_PACKET) return;
    prefixLength = min(length, sizeof(prefix));
    bytes = NdisGetDataBuffer(buffer, prefixLength, prefix, 1, 0);
    if (!bytes || !DroverParsePacketPrefix(bytes, prefixLength, length, 1, &flow)) return;
    route.CompartmentId = Compartment(&v[v4 ? FWPS_FIELD_OUTBOUND_IPPACKET_V4_COMPARTMENT_ID :
        FWPS_FIELD_OUTBOUND_IPPACKET_V6_COMPARTMENT_ID].value, meta);
    if (!IsSelectedFlow(&flow, route.CompartmentId)) return;

    route.InterfaceIndex = v[v4 ? FWPS_FIELD_OUTBOUND_IPPACKET_V4_INTERFACE_INDEX :
        FWPS_FIELD_OUTBOUND_IPPACKET_V6_INTERFACE_INDEX].value.uint32;
    route.SubInterfaceIndex = v[v4 ? FWPS_FIELD_OUTBOUND_IPPACKET_V4_SUB_INTERFACE_INDEX :
        FWPS_FIELD_OUTBOUND_IPPACKET_V6_SUB_INTERFACE_INDEX].value.uint32;
    out->actionType = FWP_ACTION_BLOCK;
    out->flags |= FWPS_CLASSIFY_OUT_FLAG_ABSORB;
    out->rights &= ~FWPS_RIGHT_ACTION_WRITE;
    if (!route.InterfaceIndex) return;
    packet = ExAllocatePool2(POOL_FLAG_NON_PAGED, FIELD_OFFSET(PACKET_NODE, Bytes) + length, TAG);
    if (!packet) return;
    bytes = NdisGetDataBuffer(buffer, length, packet->Bytes, 1, 0);
    if (!bytes) {
        ExFreePoolWithTag(packet, TAG);
        return;
    }
    if (bytes != packet->Bytes) RtlCopyMemory(packet->Bytes, bytes, length);
    packet->Frame.Route = route;
    packet->Frame.Length = length;

    KeAcquireSpinLock(&QueueLock, &irql);
    if (Queued < QUEUE_LIMIT && InterlockedCompareExchange(&ClientOpen, 0, 0)) {
        InsertTailList(&Queue, &packet->Link);
        ++Queued;
        packet = NULL;
    }
    KeReleaseSpinLock(&QueueLock, irql);
    if (packet) ExFreePoolWithTag(packet, TAG);
}

static NTSTATUS NTAPI Notify(FWPS_CALLOUT_NOTIFY_TYPE type, const GUID *key, FWPS_FILTER0 *filter)
{
    UNREFERENCED_PARAMETER(type);
    UNREFERENCED_PARAMETER(key);
    UNREFERENCED_PARAMETER(filter);
    return STATUS_SUCCESS;
}

static void NTAPI InjectDone(void *context, NET_BUFFER_LIST *list, BOOLEAN atDispatch)
{
    INJECT_PACKET *packet = context;
    UNREFERENCED_PARAMETER(atDispatch);
    FwpsFreeNetBufferList0(list);
    IoFreeMdl(packet->Mdl);
    ExFreePoolWithTag(packet, TAG);
}

static NTSTATUS Inject(const DROVER_FRAME *frame, ULONG input)
{
    const UCHAR *bytes = (const UCHAR *)(frame + 1);
    ULONG length = frame->Length;
    INJECT_PACKET *packet;
    NET_BUFFER_LIST *list = NULL;
    DROVER_FLOW flow;
    NTSTATUS status;
    if (input < sizeof(*frame) || length != input - sizeof(*frame) || length > DROVER_MAX_PACKET ||
        !frame->Route.InterfaceIndex || !DroverParsePacket(bytes, length, 0, &flow)) return STATUS_INVALID_PARAMETER;
    if (!IsSelectedFlow(&flow, frame->Route.CompartmentId)) return STATUS_NOT_FOUND;
    packet = ExAllocatePool2(POOL_FLAG_NON_PAGED, FIELD_OFFSET(INJECT_PACKET, Bytes) + length, TAG);
    if (!packet) return STATUS_INSUFFICIENT_RESOURCES;
    RtlCopyMemory(packet->Bytes, bytes, length);
    packet->Mdl = IoAllocateMdl(packet->Bytes, length, FALSE, FALSE, NULL);
    if (!packet->Mdl) {
        ExFreePoolWithTag(packet, TAG);
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    MmBuildMdlForNonPagedPool(packet->Mdl);
    status = FwpsAllocateNetBufferAndNetBufferList0(Pool, 0, 0, packet->Mdl, 0, length, &list);
    if (!NT_SUCCESS(status)) {
        IoFreeMdl(packet->Mdl);
        ExFreePoolWithTag(packet, TAG);
        return status;
    }
    status = FwpsInjectNetworkReceiveAsync0(Injection[flow.Version == 4 ? 0 : 1], NULL, 0,
        frame->Route.CompartmentId, frame->Route.InterfaceIndex, frame->Route.SubInterfaceIndex, list, InjectDone, packet);
    if (!NT_SUCCESS(status)) InjectDone(packet, list, FALSE);
    return status;
}

static PACKET_NODE *PopPacket(void)
{
    KIRQL irql;
    PACKET_NODE *packet = NULL;
    KeAcquireSpinLock(&QueueLock, &irql);
    if (!IsListEmpty(&Queue)) {
        packet = CONTAINING_RECORD(RemoveHeadList(&Queue), PACKET_NODE, Link);
        --Queued;
    }
    KeReleaseSpinLock(&QueueLock, irql);
    return packet;
}

static void ClearClient(void)
{
    KIRQL irql;
    PACKET_NODE *packet;
    InterlockedExchange(&ClientOpen, 0);
    while ((packet = PopPacket()) != NULL) ExFreePoolWithTag(packet, TAG);
    KeAcquireSpinLock(&FlowLock, &irql);
    RtlZeroMemory(Flows, sizeof(Flows));
    KeReleaseSpinLock(&FlowLock, irql);
}

static NTSTATUS Dispatch(PDEVICE_OBJECT device, PIRP irp)
{
    PIO_STACK_LOCATION stack = IoGetCurrentIrpStackLocation(irp);
    NTSTATUS status = STATUS_SUCCESS;
    ULONG returned = 0;
    UNREFERENCED_PARAMETER(device);
    switch (stack->MajorFunction) {
    case IRP_MJ_CREATE:
        if (InterlockedCompareExchange(&ClientOpen, 1, 0)) status = STATUS_SHARING_VIOLATION;
        break;
    case IRP_MJ_CLEANUP:
        ClearClient();
        break;
    case IRP_MJ_CLOSE:
        break;
    case IRP_MJ_DEVICE_CONTROL: {
        ULONG input = stack->Parameters.DeviceIoControl.InputBufferLength;
        ULONG output = stack->Parameters.DeviceIoControl.OutputBufferLength;
        void *buffer = irp->AssociatedIrp.SystemBuffer;
        switch (stack->Parameters.DeviceIoControl.IoControlCode) {
        case DROVER_GET_VERSION:
            if (output < sizeof(UINT32)) {
                status = STATUS_BUFFER_TOO_SMALL;
            } else {
                *(UINT32 *)buffer = DROVER_VERSION;
                returned = sizeof(UINT32);
            }
            break;
        case DROVER_READ_PACKET: {
            PACKET_NODE *packet;
            if (output < sizeof(DROVER_FRAME) + DROVER_MAX_PACKET) {
                status = STATUS_BUFFER_TOO_SMALL;
                break;
            }
            packet = PopPacket();
            if (packet) {
                returned = (ULONG)sizeof(packet->Frame) + packet->Frame.Length;
                RtlCopyMemory(buffer, &packet->Frame, sizeof(packet->Frame));
                RtlCopyMemory((UCHAR *)buffer + sizeof(packet->Frame), packet->Bytes, packet->Frame.Length);
                ExFreePoolWithTag(packet, TAG);
            }
            break;
        }
        case DROVER_INJECT_PACKET:
            status = input < sizeof(DROVER_FRAME) ? STATUS_BUFFER_TOO_SMALL : Inject(buffer, input);
            break;
        default:
            status = STATUS_INVALID_DEVICE_REQUEST;
        }
        break;
    }
    default:
        status = STATUS_INVALID_DEVICE_REQUEST;
    }
    irp->IoStatus.Status = status;
    irp->IoStatus.Information = returned;
    IoCompleteRequest(irp, IO_NO_INCREMENT);
    return status;
}

static void Unload(PDRIVER_OBJECT driver)
{
    ULONG i;
    UNREFERENCED_PARAMETER(driver);
    for (i = 0; i < RTL_NUMBER_OF(Callouts); ++i) {
        if (Callouts[i]) FwpsCalloutUnregisterById0(Callouts[i]);
    }
    ClearClient();
    for (i = 0; i < RTL_NUMBER_OF(Injection); ++i) {
        if (Injection[i]) FwpsInjectionHandleDestroy0(Injection[i]);
    }
    if (Pool) NdisFreeNetBufferListPool(Pool);
    IoDeleteSymbolicLink(&DosName);
    if (Device) IoDeleteDevice(Device);
}

DRIVER_INITIALIZE DriverEntry;

NTSTATUS DriverEntry(PDRIVER_OBJECT driver, PUNICODE_STRING registry)
{
    FWPS_CALLOUT_CLASSIFY_FN0 functions[] = {Track, Track, Capture, Capture, Forget, Forget};
    NET_BUFFER_LIST_POOL_PARAMETERS params = {0};
    NTSTATUS status;
    ULONG i;
    UNREFERENCED_PARAMETER(registry);

    KeInitializeSpinLock(&FlowLock);
    KeInitializeSpinLock(&QueueLock);
    InitializeListHead(&Queue);
    for (i = 0; i <= IRP_MJ_MAXIMUM_FUNCTION; ++i) driver->MajorFunction[i] = Dispatch;
    driver->DriverUnload = Unload;
    status = IoCreateDeviceSecure(driver, 0, &DeviceName, DROVER_DEVICE_TYPE, FILE_DEVICE_SECURE_OPEN,
        TRUE, &DeviceAcl, &DeviceClass, &Device);
    if (!NT_SUCCESS(status)) return status;
    status = IoCreateSymbolicLink(&DosName, &DeviceName);
    if (!NT_SUCCESS(status)) goto Failed;

    params.Header.Type = NDIS_OBJECT_TYPE_DEFAULT;
    params.Header.Revision = NET_BUFFER_LIST_POOL_PARAMETERS_REVISION_1;
    params.Header.Size = NDIS_SIZEOF_NET_BUFFER_LIST_POOL_PARAMETERS_REVISION_1;
    params.ProtocolId = NDIS_PROTOCOL_ID_DEFAULT;
    params.fAllocateNetBuffer = TRUE;
    params.PoolTag = TAG;
    Pool = NdisAllocateNetBufferListPool(NULL, &params);
    if (!Pool) {
        status = STATUS_INSUFFICIENT_RESOURCES;
        goto Failed;
    }
    for (i = 0; i < RTL_NUMBER_OF(Injection); ++i) {
        status = FwpsInjectionHandleCreate0(i == 0 ? AF_INET : AF_INET6, FWPS_INJECTION_TYPE_NETWORK, &Injection[i]);
        if (!NT_SUCCESS(status)) goto Failed;
    }
    for (i = 0; i < RTL_NUMBER_OF(Callouts); ++i) {
        FWPS_CALLOUT0 callout = {0};
        callout.calloutKey = CalloutKeys[i];
        callout.classifyFn = functions[i];
        callout.notifyFn = Notify;
        status = FwpsCalloutRegister0(Device, &callout, &Callouts[i]);
        if (!NT_SUCCESS(status)) goto Failed;
    }
    Device->Flags &= ~DO_DEVICE_INITIALIZING;
    return STATUS_SUCCESS;

Failed:
    Unload(driver);
    return status;
}
