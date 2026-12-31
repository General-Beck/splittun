// Linux test doubles, not an ABI declaration. The .sys always uses WDK headers.
#include <stdint.h>
typedef uint8_t UINT8;
typedef uint32_t UINT32;
typedef uint64_t UINT64;
typedef int NTSTATUS;
typedef unsigned FWPS_CALLOUT_NOTIFY_TYPE;
typedef struct { UINT8 bytes[16]; } GUID;
#define NTAPI
#define NT_SUCCESS(x) ((x)>=0)
#define STATUS_INVALID_PARAMETER (-1)
#define STATUS_SUCCESS 0
enum { IPPROTO_TCP=6,IPPROTO_UDP=17,AF_INET=2,AF_INET6=23,
    FWPS_FIELD_ALE_BIND_REDIRECT_V4_ALE_APP_ID=0, FWPS_FIELD_ALE_BIND_REDIRECT_V4_IP_LOCAL_ADDRESS=2,
    FWPS_FIELD_ALE_BIND_REDIRECT_V4_IP_LOCAL_PORT=4, FWPS_FIELD_ALE_BIND_REDIRECT_V4_IP_PROTOCOL=5,
    FWPS_LAYER_ALE_BIND_REDIRECT_V4=67, FWP_ACTION_CALLOUT_TERMINATING=101,
    FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_MATCH_EQUAL, FWP_MATCH_NOT_EQUAL,
    FWP_UINT8,FWP_UINT16,FWP_UINT32,FWP_BYTE_BLOB_TYPE,
    FWPS_CALLOUT_NOTIFY_ADD_FILTER,FWPS_CALLOUT_NOTIFY_DELETE_FILTER };
#define FWPS_FILTER_FLAG_CLEAR_ACTION_RIGHT 1u
#define FWPS_FILTER_FLAG_PERMIT_IF_CALLOUT_UNREGISTERED 2u
#define FWPS_FILTER_FLAG_OR_CONDITIONS 4u
#define FWPS_RIGHT_ACTION_WRITE 1u
typedef struct { UINT32 size; UINT8 *data; } FWP_BYTE_BLOB;
typedef struct { UINT32 type; union {UINT8 uint8;uint16_t uint16;UINT32 uint32;FWP_BYTE_BLOB *byteBlob;}; } Value;
typedef struct {Value value;} FWPS_INCOMING_VALUE0;
typedef struct {UINT32 fieldId,matchType;Value conditionValue;} FWPS_FILTER_CONDITION0;
typedef struct {UINT32 layerId,valueCount;FWPS_INCOMING_VALUE0 *incomingValue;} FWPS_INCOMING_VALUES0;
typedef struct {int unused;} FWPS_INCOMING_METADATA_VALUES0;
typedef struct {UINT32 actionType,rights;} FWPS_CLASSIFY_OUT0;
typedef struct {UINT64 context,filterId;UINT32 numFilterConditions,flags;struct {UINT32 type;} action;FWPS_FILTER_CONDITION0 *filterCondition;} FWPS_FILTER1;
typedef struct {uint16_t sin_family,sin_port; struct {struct {UINT32 S_addr;} S_un;} sin_addr;} SOCKADDR_IN;
typedef struct Bind {SOCKADDR_IN localAddressAndPort;UINT64 portReservationToken,modifierFilterId;struct Bind *previousVersion;} FWPS_BIND_REQUEST0;
