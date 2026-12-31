// Shared verbatim by the WDK build and the host-side WFP contract tests.
// No heap, waits, kernel file access, or packet data on the classify path.
#define ST_APP FWPS_FIELD_ALE_BIND_REDIRECT_V4_ALE_APP_ID
#define ST_IP  FWPS_FIELD_ALE_BIND_REDIRECT_V4_IP_LOCAL_ADDRESS
#define ST_PROTO FWPS_FIELD_ALE_BIND_REDIRECT_V4_IP_PROTOCOL
#define ST_PORT FWPS_FIELD_ALE_BIND_REDIRECT_V4_IP_LOCAL_PORT
#define ST_TAG 0x53540100u

// BFE performs the full path comparison. Independently narrow this research
// build to a single test basename. Read the unaligned UTF-16LE blob as bytes.
static int StLabImage(const FWP_BYTE_BLOB *app)
{
    static const char suffix[] = "\\splittun-lab-client.exe";
    UINT32 bytes, i, start;
    if (!app || !app->data || (app->size & 1u) || app->size < 2u ||
        app->size > 65536u) return 0;
    bytes = app->size;
    if (!app->data[bytes-1] && !app->data[bytes-2]) bytes -= 2;
    if (bytes <= 2u*(sizeof(suffix)-1u)) return 0;
    start = bytes - (UINT32)(2u*(sizeof(suffix)-1u));
    for (i=0; i < sizeof(suffix)-1u; ++i) {
        UINT8 c = app->data[start+2*i];
        if (c >= 'A' && c <= 'Z') c = (UINT8)(c + 32);
        if (app->data[start+2*i+1] || c != (UINT8)suffix[i]) return 0;
    }
    return 1;
}

// rawContext = version tag in the upper DWORD and host-order IPv4 below.
// The controller must supply both exact conditions. No wildcard filters.
static int StValidFilter(const FWPS_FILTER1 *f, UINT8 *proto)
{
    UINT32 ip, i, seen = 0;
    if (!f || (UINT32)(f->context >> 32) != ST_TAG ||
        f->action.type != FWP_ACTION_CALLOUT_TERMINATING ||
        f->numFilterConditions != 2 || !f->filterCondition ||
        (f->flags & (FWPS_FILTER_FLAG_OR_CONDITIONS |
                     FWPS_FILTER_FLAG_CLEAR_ACTION_RIGHT |
                     FWPS_FILTER_FLAG_PERMIT_IF_CALLOUT_UNREGISTERED))) return 0;
    ip = (UINT32)f->context;
    if ((ip >> 8) != 0xc63364u || !(ip & 255u) ||
        (ip & 255u) == 255u || (ip & 255u) == 10u) return 0;
    for (i=0; i<2; ++i) {
        const FWPS_FILTER_CONDITION0 *c = &f->filterCondition[i];
        if (c->matchType != FWP_MATCH_EQUAL) return 0;
        if (c->fieldId == ST_APP &&
            c->conditionValue.type == FWP_BYTE_BLOB_TYPE &&
            StLabImage(c->conditionValue.byteBlob)) seen |= 1;
        if (c->fieldId == ST_PROTO && c->conditionValue.type == FWP_UINT8) {
            *proto = c->conditionValue.uint8;
            if (*proto == IPPROTO_TCP || *proto == IPPROTO_UDP) seen |= 2;
        }
    }
    return seen == 3;
}

static NTSTATUS NTAPI StNotify(FWPS_CALLOUT_NOTIFY_TYPE type, const GUID *key,
                               FWPS_FILTER1 *filter)
{
    UINT8 protocol = 0;
    (void)key;
    if (type == FWPS_CALLOUT_NOTIFY_ADD_FILTER && !StValidFilter(filter, &protocol))
        return STATUS_INVALID_PARAMETER;
    return STATUS_SUCCESS;
}

static void StDeny(FWPS_CLASSIFY_OUT0 *out)
{
    out->actionType = FWP_ACTION_BLOCK;
    out->rights &= ~FWPS_RIGHT_ACTION_WRITE;
}

static void NTAPI StClassify(const FWPS_INCOMING_VALUES0 *fixed,
    const FWPS_INCOMING_METADATA_VALUES0 *meta, void *layerData,
    const void *context, const FWPS_FILTER1 *filter, UINT64 flowContext,
    FWPS_CLASSIFY_OUT0 *out)
{
    UINT64 handle = 0;
    UINT8 protocol = 0;
    NTSTATUS status;
    void *data = NULL;
    const FWPS_INCOMING_VALUE0 *v;
    FWPS_BIND_REQUEST0 *request;
    SOCKADDR_IN *local;
    (void)meta; (void)layerData; (void)flowContext;
    if (!(out->rights & FWPS_RIGHT_ACTION_WRITE)) return;
    if (!fixed || fixed->layerId != FWPS_LAYER_ALE_BIND_REDIRECT_V4 ||
        !fixed->incomingValue || fixed->valueCount <= ST_PROTO ||
        !StValidFilter(filter, &protocol)) {
        StDeny(out);
        return;
    }
    v = fixed->incomingValue;
    if (v[ST_APP].value.type != FWP_BYTE_BLOB_TYPE ||
        !StLabImage(v[ST_APP].value.byteBlob) ||
        v[ST_PROTO].value.type != FWP_UINT8 || v[ST_PROTO].value.uint8 != protocol ||
        v[ST_IP].value.type != FWP_UINT32 || v[ST_PORT].value.type != FWP_UINT16) {
        StDeny(out);
        return;
    }
    // Leave explicit local addresses and fixed ports to the application's
    // own binding logic. A separate AUTH_CONNECT guard checks actual egress.
    if (v[ST_IP].value.uint32 != 0 || v[ST_PORT].value.uint16 != 0) {
        out->actionType = FWP_ACTION_PERMIT;
        return;
    }
    if (!context || !NT_SUCCESS(FwpsAcquireClassifyHandle0((void *)context, 0, &handle))) {
        StDeny(out);
        return;
    }
    status = FwpsAcquireWritableLayerDataPointer0(handle,filter->filterId,0,&data,out);
    if (!NT_SUCCESS(status) || !data) {
        StDeny(out);
        FwpsReleaseClassifyHandle0(handle);
        return;
    }
    request = (FWPS_BIND_REQUEST0 *)data;
    local = (SOCKADDR_IN *)&request->localAddressAndPort;
    if (local->sin_family != AF_INET) {
        StDeny(out);
    } else {
        // Never overwrite a previous callout's decision or a reserved port.
        if (!local->sin_addr.S_un.S_addr && !local->sin_port &&
            !request->portReservationToken &&
            (!request->previousVersion || !request->previousVersion->modifierFilterId)) {
            const UINT32 source = (UINT32)filter->context;
            UINT8 *octets = (UINT8 *)&local->sin_addr;
            octets[0] = (UINT8)(source >> 24);
            octets[1] = (UINT8)(source >> 16);
            octets[2] = (UINT8)(source >> 8);
            octets[3] = (UINT8)source;
        }
        // Writable acquisition cleared this bit. Restore a soft permit, not
        // an override: Windows Firewall and all remaining policies still apply.
        out->actionType = FWP_ACTION_PERMIT;
        out->rights |= FWPS_RIGHT_ACTION_WRITE;
    }
    FwpsApplyModifiedLayerData0(handle,data,0);
    FwpsReleaseClassifyHandle0(handle);
}
