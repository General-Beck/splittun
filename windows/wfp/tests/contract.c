// Link as a normal console program. WDK types on Windows, no driver load.
#ifdef _WIN32
#include <ntddk.h>
#include <fwpsk.h>
#else
#include "host-types.h"
#endif
#include <stdio.h>
#include <string.h>
#include <stdlib.h>

static unsigned tests;
#define CHECK(x) do { ++tests; if (!(x)) {printf("FAIL line %d: %s\n",__LINE__,#x); exit(1);} } while (0)
static int fail_at, phase;
static FWPS_BIND_REQUEST0 data, prior;
static NTSTATUS acquire(void *ctx, UINT32 flags, UINT64 *handle)
{
    CHECK(ctx && !flags && !phase);
    if (fail_at == 1) return STATUS_INVALID_PARAMETER;
    phase=1;
    *handle=17;
    return STATUS_SUCCESS;
}
static NTSTATUS writable(UINT64 handle,UINT64 id,UINT32 flags,void **ptr,FWPS_CLASSIFY_OUT0 *out)
{
    CHECK(phase==1 && handle==17 && id==31 && !flags);
    out->actionType=FWP_ACTION_BLOCK;
    out->rights &= ~FWPS_RIGHT_ACTION_WRITE;
    if (fail_at == 2) return STATUS_INVALID_PARAMETER;
    phase=2;
    *ptr=&data;
    return STATUS_SUCCESS;
}
static void apply(UINT64 h,void *ptr,UINT32 flags)
{
    CHECK(phase==2 && h==17 && ptr==&data && !flags);
    phase=3;
}
static void release(UINT64 h)
{
    CHECK(h==17 && phase==(fail_at==2?1:3));
    phase=4;
}
#define FwpsAcquireClassifyHandle0 acquire
#define FwpsAcquireWritableLayerDataPointer0 writable
#define FwpsApplyModifiedLayerData0 apply
#define FwpsReleaseClassifyHandle0 release
#include "../driver/classify.inl"

static FWPS_FILTER_CONDITION0 cond[2];
static FWPS_INCOMING_VALUE0 values[ST_PROTO+1];
static FWPS_INCOMING_VALUES0 in;
static FWPS_FILTER1 f;
static FWPS_CLASSIFY_OUT0 result;
static UINT8 image[256];
static FWP_BYTE_BLOB app;
static SOCKADDR_IN *local;
static void init(UINT8 protocol)
{
    const char *path="\\device\\harddiskvolume2\\lab\\SplitTun-Lab-Client.exe";
    size_t i;
    fail_at=phase=0;
    memset(&data,0,sizeof(data)); memset(&prior,0,sizeof(prior));
    memset(&f,0,sizeof(f)); memset(&result,0,sizeof(result));
    memset(values,0,sizeof(values)); memset(cond,0,sizeof(cond));
    memset(image,0,sizeof(image));
    for (i=0;path[i];++i) image[i*2]=(UINT8)path[i];
    app.size=(UINT32)(2*(i+1)); app.data=image;
    in.layerId=FWPS_LAYER_ALE_BIND_REDIRECT_V4;
    in.valueCount=ST_PROTO+1;in.incomingValue=values;
    f.filterId=31;f.context=0x53540100c6336402ULL;
    f.action.type=FWP_ACTION_CALLOUT_TERMINATING;
    f.numFilterConditions=2;f.filterCondition=cond;
    cond[0].fieldId=ST_APP;cond[0].matchType=FWP_MATCH_EQUAL;
    cond[0].conditionValue.type=FWP_BYTE_BLOB_TYPE;
    cond[0].conditionValue.byteBlob=&app;
    cond[1].fieldId=ST_PROTO;cond[1].matchType=FWP_MATCH_EQUAL;
    cond[1].conditionValue.type=FWP_UINT8;cond[1].conditionValue.uint8=protocol;
    values[ST_APP].value.type=FWP_BYTE_BLOB_TYPE;
    values[ST_APP].value.byteBlob=&app;
    values[ST_IP].value.type=FWP_UINT32;
    values[ST_PORT].value.type=FWP_UINT16;
    values[ST_PROTO].value.type=FWP_UINT8;
    values[ST_PROTO].value.uint8=protocol;
    data.previousVersion=&prior;
    local=(SOCKADDR_IN *)&data.localAddressAndPort;
    local->sin_family=AF_INET;
    result.rights=FWPS_RIGHT_ACTION_WRITE;
}
static void run(int state,UINT32 action)
{
    StClassify(&in,NULL,NULL,&in,&f,0,&result);
    CHECK(phase==state);CHECK(result.actionType==action);
    CHECK((result.rights&FWPS_RIGHT_ACTION_WRITE)==(action==FWP_ACTION_PERMIT?1u:0u));
}
static void reject(void)
{
    CHECK(StNotify(FWPS_CALLOUT_NOTIFY_ADD_FILTER,NULL,&f)==STATUS_INVALID_PARAMETER);
    run(0,FWP_ACTION_BLOCK);
}
int main(void)
{
    const UINT8 expected[4]={198,51,100,2};
    unsigned p;
    for(p=0;p<256;++p) {
        init((UINT8)p);
        if(p==IPPROTO_TCP || p==IPPROTO_UDP) {
            CHECK(StNotify(FWPS_CALLOUT_NOTIFY_ADD_FILTER,NULL,&f)==STATUS_SUCCESS);
            run(4,FWP_ACTION_PERMIT);
            CHECK(!memcmp(&local->sin_addr,expected,sizeof(expected)));
            CHECK(!local->sin_port && data.previousVersion==&prior && !data.portReservationToken);
        } else reject();
    }
    init(6);f.context=0x53540100c6336400ULL;reject();
    init(6);f.context=0x53540100c63364ffULL;reject();
    init(6);f.context=0x53540100c633640aULL;reject();
    init(6);f.context=0x53540100c0a80101ULL;reject();
    init(6);f.context=0xc6336402;reject();
    init(6);f.flags=FWPS_FILTER_FLAG_OR_CONDITIONS;reject();
    init(6);f.flags=FWPS_FILTER_FLAG_CLEAR_ACTION_RIGHT;reject();
    init(6);f.flags=FWPS_FILTER_FLAG_PERMIT_IF_CALLOUT_UNREGISTERED;reject();
    init(6);f.numFilterConditions=1;reject();
    init(6);cond[1].matchType=FWP_MATCH_NOT_EQUAL;reject();
    init(6);cond[0]=cond[1];reject();
    init(6);app.size--;reject();
    init(6);app.size=0;reject();
    init(6);app.data=NULL;reject();
    init(6);image[app.size-4]='x';reject();
    init(6);values[ST_PROTO].value.uint8=17;run(0,FWP_ACTION_BLOCK);
    init(6);in.valueCount=1;run(0,FWP_ACTION_BLOCK);
    init(6);in.layerId=0;run(0,FWP_ACTION_BLOCK);
    init(6);result.rights=0;result.actionType=FWP_ACTION_BLOCK;run(0,FWP_ACTION_BLOCK);
    init(6);values[ST_IP].value.uint32=0x7f000001;run(0,FWP_ACTION_PERMIT);
    init(6);values[ST_PORT].value.uint16=9000;run(0,FWP_ACTION_PERMIT);
    init(6);fail_at=1;run(0,FWP_ACTION_BLOCK);
    init(17);fail_at=2;run(4,FWP_ACTION_BLOCK);
    init(6);local->sin_family=AF_INET6;run(4,FWP_ACTION_BLOCK);
    init(17);local->sin_port=42;run(4,FWP_ACTION_PERMIT);CHECK(!local->sin_addr.S_un.S_addr && local->sin_port==42);
    init(6);local->sin_addr.S_un.S_addr=123;run(4,FWP_ACTION_PERMIT);CHECK(local->sin_addr.S_un.S_addr==123);
    init(6);data.portReservationToken=789;run(4,FWP_ACTION_PERMIT);CHECK(!local->sin_addr.S_un.S_addr);
    init(17);prior.modifierFilterId=31;run(4,FWP_ACTION_PERMIT);CHECK(!local->sin_addr.S_un.S_addr);
    init(6);prior.modifierFilterId=32;run(4,FWP_ACTION_PERMIT);CHECK(!local->sin_addr.S_un.S_addr);
    CHECK(StNotify(FWPS_CALLOUT_NOTIFY_DELETE_FILTER,NULL,NULL)==STATUS_SUCCESS);
    printf("PASS: %u checks, all 256 IP protocol values, WFP calls simulated\n", tests);
    return 0;
}
