//! Compile-time opt-in. No SCM installation, driver loading, DNS or route writes.
use super::*;
use crate::wfp_lab::{self, CALLOUT, PEER, PORT};
use std::io::{self, IsTerminal};

const KEY: GUID = GUID::from_u128(CALLOUT);

fn source(a: &Adapter) -> Result<Ipv4Addr> {
    let mut row = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    let luid = NET_LUID_LH { Value: a.luid };
    unsafe {
        ok(
            GetBestRoute2(&luid, 0, null(), &addr(PEER), 0, &mut row, &mut source),
            "GetBestRoute2",
        )?;
        ensure!(
            row.InterfaceLuid.Value == a.luid
                && row.InterfaceIndex == a.index
                && ipv4(&row.NextHop)?.is_unspecified()
                && row.DestinationPrefix.PrefixLength == 24
                && ipv4(&row.DestinationPrefix.Prefix)? == Ipv4Addr::new(198, 51, 100, 0),
            "Need an on-link lab /24, not a default route"
        );
        let ip = ipv4(&source)?;
        wfp_lab::context(ip)?;
        let mut unicast = MIB_UNICASTIPADDRESS_ROW {
            Address: source,
            InterfaceLuid: luid,
            ..Default::default()
        };
        ok(
            GetUnicastIpAddressEntry(&mut unicast),
            "GetUnicastIpAddressEntry",
        )?;
        ensure!(
            unicast.InterfaceIndex == a.index
                && unicast.DadState == IpDadStatePreferred
                && !unicast.SkipAsSource
                && unicast.OnLinkPrefixLength == 24
                && unicast.ValidLifetime > 0
                && ipv4(&unicast.Address)? == ip,
            "Unusable local address"
        );
        Ok(ip)
    }
}

fn condition(
    key: GUID,
    op: FWP_MATCH_TYPE,
    ty: FWP_DATA_TYPE,
    value: FWP_CONDITION_VALUE0_0,
) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: key,
        matchType: op,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: ty,
            Anonymous: value,
        },
    }
}
fn add(
    engine: &Engine,
    layer: GUID,
    sub: &FWPM_SUBLAYER0,
    conditions: &mut [FWPM_FILTER_CONDITION0],
    redirect: Option<u64>,
) -> Result<()> {
    let action = if redirect.is_some() {
        FWPM_ACTION0 {
            r#type: FWP_ACTION_CALLOUT_TERMINATING,
            Anonymous: FWPM_ACTION0_0 { calloutKey: KEY },
        }
    } else {
        FWPM_ACTION0 {
            r#type: FWP_ACTION_BLOCK,
            ..Default::default()
        }
    };
    let filter = FWPM_FILTER0 {
        layerKey: layer,
        subLayerKey: sub.subLayerKey,
        displayData: sub.displayData,
        filterCondition: conditions.as_mut_ptr(),
        numFilterConditions: conditions.len() as u32,
        action,
        Anonymous: FWPM_FILTER0_0 {
            rawContext: redirect.unwrap_or_default(),
        },
        ..Default::default()
    };
    ok(
        unsafe { FwpmFilterAdd0(engine.0, &filter, null_mut(), null_mut()) },
        "FwpmFilterAdd0",
    )
}

fn activate(p: &Plan, a: &Adapter, ip: Ipv4Addr) -> Result<Engine> {
    let tag = wfp_lab::context(ip)?;
    let mut handle = null_mut();
    let session = FWPM_SESSION0 {
        flags: FWPM_SESSION_FLAG_DYNAMIC,
        txnWaitTimeoutInMSec: 5000,
        ..Default::default()
    };
    unsafe {
        ok(
            FwpmEngineOpen0(null(), RPC_C_AUTHN_WINNT, null(), &session, &mut handle),
            "FwpmEngineOpen0",
        )?;
    }
    let engine = Engine(handle);
    let mut title = wide("SplitTun Lab | temporary IPv4 bind");
    let display = FWPM_DISPLAY_DATA0 {
        name: title.as_mut_ptr(),
        description: null_mut(),
    };
    let mut sub = FWPM_SUBLAYER0 {
        displayData: display,
        weight: 0x7201,
        ..Default::default()
    };
    let callout = FWPM_CALLOUT0 {
        calloutKey: KEY,
        displayData: display,
        applicableLayer: FWPM_LAYER_ALE_BIND_REDIRECT_V4,
        ..Default::default()
    };
    let mut blob = null_mut();
    unsafe {
        ok(
            FwpmGetAppIdFromFileName0(wide(&p.apps[0]).as_ptr(), &mut blob),
            "FwpmGetAppIdFromFileName0",
        )?;
        ensure!(!blob.is_null(), "No App ID");
    }
    let app = Blob(blob);
    // Closing a dynamic engine on any failure aborts the whole transaction.
    unsafe {
        ok(UuidCreate(&mut sub.subLayerKey) as u32, "UuidCreate")?;
        ok(FwpmTransactionBegin0(handle, 0), "FwpmTransactionBegin0")?;
        ok(
            FwpmSubLayerAdd0(handle, &sub, null_mut()),
            "FwpmSubLayerAdd0",
        )?;
        ok(
            FwpmCalloutAdd0(handle, &callout, null_mut(), null_mut()),
            "FwpmCalloutAdd0",
        )?;
        let mut actual = null_mut();
        ok(
            FwpmCalloutGetByKey0(handle, &KEY, &mut actual),
            "FwpmCalloutGetByKey0",
        )?;
        ensure!(!actual.is_null(), "No callout");
        let registered = (*actual).flags & FWPM_CALLOUT_FLAG_REGISTERED != 0;
        let mut owned = actual.cast::<c_void>();
        FwpmFreeMemory0(&mut owned);
        ensure!(
            registered,
            "Kernel callout not registered, refusing to commit"
        );
    }
    let exe = condition(
        FWPM_CONDITION_ALE_APP_ID,
        FWP_MATCH_EQUAL,
        FWP_BYTE_BLOB_TYPE,
        FWP_CONDITION_VALUE0_0 { byteBlob: app.0 },
    );
    for protocol in [6, 17] {
        let proto = condition(
            FWPM_CONDITION_IP_PROTOCOL,
            FWP_MATCH_EQUAL,
            FWP_UINT8,
            FWP_CONDITION_VALUE0_0 { uint8: protocol },
        );
        add(
            &engine,
            FWPM_LAYER_ALE_BIND_REDIRECT_V4,
            &sub,
            &mut [exe, proto],
            Some(tag),
        )?;
    }
    // Independent vetoes, not a single AND of all four mismatches.
    let mut luid = a.luid;
    for veto in [
        condition(
            FWPM_CONDITION_IP_NEXTHOP_INTERFACE,
            FWP_MATCH_NOT_EQUAL,
            FWP_UINT64,
            FWP_CONDITION_VALUE0_0 { uint64: &mut luid },
        ),
        condition(
            FWPM_CONDITION_IP_LOCAL_ADDRESS,
            FWP_MATCH_NOT_EQUAL,
            FWP_UINT32,
            FWP_CONDITION_VALUE0_0 {
                uint32: u32::from(ip),
            },
        ),
        condition(
            FWPM_CONDITION_IP_REMOTE_ADDRESS,
            FWP_MATCH_NOT_EQUAL,
            FWP_UINT32,
            FWP_CONDITION_VALUE0_0 {
                uint32: u32::from(PEER),
            },
        ),
        condition(
            FWPM_CONDITION_IP_REMOTE_PORT,
            FWP_MATCH_NOT_EQUAL,
            FWP_UINT16,
            FWP_CONDITION_VALUE0_0 { uint16: PORT },
        ),
    ] {
        add(
            &engine,
            FWPM_LAYER_ALE_AUTH_CONNECT_V4,
            &sub,
            &mut [exe, veto],
            None,
        )?;
    }
    add(
        &engine,
        FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        &sub,
        &mut [exe],
        None,
    )?;
    ensure!(
        &preflight(p)? == a && source(a)? == ip,
        "Lab adapter changed"
    );
    ok(
        unsafe { FwpmTransactionCommit0(handle) },
        "FwpmTransactionCommit0",
    )?;
    Ok(engine)
}
pub fn run(p: &Plan, apply: bool) -> Result<()> {
    wfp_lab::validate(p)?;
    let a = preflight(p)?;
    let ip = source(&a)?;
    println!(
        "{} | {} #{} | {ip} -> {PEER}:{PORT}",
        p.apps[0], a.name, a.index
    );
    println!(
        "{}",
        tr!(
            "Только VM: 2 фильтра привязки TCP/UDP и 5 ограничений выхода для этого EXE (все пользователи). Без системных маршрутов.",
            "VM only: 2 TCP/UDP bind filters and 5 outbound restrictions for this EXE (all users). No system routes."
        )
    );
    if !apply {
        return Ok(());
    }
    ensure!(
        crate::catalog::elevated() && io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Interactive administrator console required"
    );
    println!(
        "{}",
        tr!(
            "Закройте тестовый клиент. Для запуска в изолированной VM введите BIND LAB, для отмены Enter.",
            "Close the test client. Type BIND LAB in an isolated VM or press Enter to cancel."
        )
    );
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    if line.trim() != "BIND LAB" {
        return Ok(());
    }
    let session = activate(p, &a, ip)?;
    println!(
        "{}",
        tr!(
            "Фильтры активны. Сначала закройте клиент, затем нажмите Enter для удаления.",
            "Filters active. Close client before pressing Enter to remove them."
        )
    );
    line.clear();
    io::stdin().read_line(&mut line)?;
    drop(session);
    Ok(())
}
