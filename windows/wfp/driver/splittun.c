// SplitTun lab bind callout, Windows 11 x64. No named device, IOCTL, service
// installer, packet interception, persistent filters or outbound connections.
#include <ntddk.h>
#include <fwpsk.h>
#include "classify.inl"

static const GUID StBindKey = {0x05f603de,0x7ced,0x43a9,
    {0xb3,0x60,0x72,0x4b,0xf1,0x18,0x6d,0x2e}};
static UINT32 StCalloutId;
DRIVER_INITIALIZE DriverEntry;
static DRIVER_UNLOAD StUnload;

_Use_decl_annotations_
static void StUnload(PDRIVER_OBJECT driver)
{
    // No flow contexts, asynchronous operations or deferred callbacks.
    // Do not return to the loader while WFP can still call this image.
    for (;;) {
        NTSTATUS status = FwpsCalloutUnregisterById0(StCalloutId);
        LARGE_INTEGER delay;
        if (NT_SUCCESS(status) || status == STATUS_FWP_CALLOUT_NOT_FOUND) break;
        delay.QuadPart = -1000000;
        KeDelayExecutionThread(KernelMode, FALSE, &delay);
    }
    IoDeleteDevice(driver->DeviceObject);
}

_Use_decl_annotations_
NTSTATUS DriverEntry(PDRIVER_OBJECT driver, PUNICODE_STRING registry)
{
    FWPS_CALLOUT1 callout = {0};
    PDEVICE_OBJECT device = NULL;
    NTSTATUS status;
    UNREFERENCED_PARAMETER(registry);
    status = IoCreateDevice(driver,0,NULL,FILE_DEVICE_NETWORK,
                            FILE_DEVICE_SECURE_OPEN,FALSE,&device);
    if (!NT_SUCCESS(status)) return status;
    callout.calloutKey = StBindKey;
    callout.classifyFn = StClassify;
    callout.notifyFn = StNotify;
    status = FwpsCalloutRegister1(device,&callout,&StCalloutId);
    if (!NT_SUCCESS(status)) {
        IoDeleteDevice(device);
        return status;
    }
    driver->DriverUnload = StUnload;
    device->Flags &= ~DO_DEVICE_INITIALIZING;
    return STATUS_SUCCESS;
}
