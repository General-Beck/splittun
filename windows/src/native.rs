//! Windows-only IP Helper and WFP bindings. No shell, driver, or permanent filters.
#[cfg(feature = "wfp-lab")]
pub mod bind_lab;
use crate::policy::*;
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::c_void,
    net::Ipv4Addr,
    path::Path,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_NOT_FOUND, HANDLE},
        NetworkManagement::{IpHelper::*, Ndis::*, WindowsFilteringPlatform::*},
        Networking::WinSock::*,
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW, GetFileAttributesW,
            INVALID_FILE_ATTRIBUTES,
        },
        System::{
            Rpc::{RPC_C_AUTHN_WINNT, UuidCreate},
            WindowsProgramming::DRIVE_FIXED,
        },
    },
    core::GUID,
};

fn ok(code: u32, api: &str) -> Result<()> {
    if code != 0 {
        bail!(
            "{api}: 0x{code:08X} ({})",
            std::io::Error::from_raw_os_error(code as i32)
        )
    }
    Ok(())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn guid(g: GUID) -> String {
    let d = g.data4;
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

struct Table(*const c_void);
impl Drop for Table {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0) }
    }
}

pub fn adapters() -> Result<Vec<Adapter>> {
    let mut p = null_mut();
    // Both APIs return one OS-owned, variable-length allocation. Read it only
    // before FreeMibTable, and copy all data out before returning.
    unsafe {
        ok(GetIfTable2(&mut p), "GetIfTable2")?;
        ensure!(!p.is_null(), "GetIfTable2: NULL");
        let _table = Table(p.cast());
        let rows = std::slice::from_raw_parts(
            std::ptr::addr_of!((*p).Table).cast::<MIB_IF_ROW2>(),
            (*p).NumEntries as usize,
        );
        let mut list: Vec<_> = rows
            .iter()
            .filter(|r| r.Type != IF_TYPE_SOFTWARE_LOOPBACK && r.InterfaceIndex != 0)
            .map(|r| Adapter {
                guid: guid(r.InterfaceGuid),
                index: r.InterfaceIndex,
                luid: r.InterfaceLuid.Value,
                up: r.OperStatus == IfOperStatusUp,
                name: String::from_utf16_lossy(
                    &r.Alias[..r
                        .Alias
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(r.Alias.len())],
                )
                .chars()
                .filter(|c| !c.is_control())
                .collect(),
            })
            .collect();
        list.sort_by_key(|a| a.index);
        Ok(list)
    }
}

fn ipv4(s: &SOCKADDR_INET) -> Result<Ipv4Addr> {
    unsafe {
        ensure!(s.si_family == AF_INET, "Expected IPv4");
        Ok(Ipv4Addr::from(s.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes()))
    }
}
fn addr(ip: Ipv4Addr) -> SOCKADDR_INET {
    let mut a = SOCKADDR_INET::default();
    a.Ipv4 = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(ip.octets()),
            },
        },
        ..Default::default()
    };
    a
}

fn routes() -> Result<Vec<Route>> {
    unsafe {
        let mut p = null_mut();
        ok(GetIpForwardTable2(AF_INET, &mut p), "GetIpForwardTable2")?;
        ensure!(!p.is_null(), "GetIpForwardTable2: NULL");
        let _table = Table(p.cast());
        let rows = std::slice::from_raw_parts(
            std::ptr::addr_of!((*p).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*p).NumEntries as usize,
        );
        rows.iter()
            .map(|r| {
                Ok(Route {
                    luid: r.InterfaceLuid.Value,
                    net: ipnet::Ipv4Net::new(
                        ipv4(&r.DestinationPrefix.Prefix)?,
                        r.DestinationPrefix.PrefixLength,
                    )?,
                    via: ipv4(&r.NextHop)?,
                })
            })
            .collect()
    }
}

pub(crate) fn check_exe(s: &str) -> Result<()> {
    ensure!(local_exe(s), "Invalid EXE path");
    ensure!(
        unsafe { GetDriveTypeW(wide(&s[..3]).as_ptr()) } == DRIVE_FIXED,
        "EXE: local fixed drive only"
    );
    let path = Path::new(s);
    for p in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let attr = unsafe { GetFileAttributesW(wide(p.to_str().context("EXE path")?).as_ptr()) };
        ensure!(
            attr != INVALID_FILE_ATTRIBUTES && (attr & FILE_ATTRIBUTE_REPARSE_POINT) == 0,
            "EXE: missing, inaccessible or reparse point: {}",
            p.display()
        );
    }
    ensure!(path.is_file(), "Not an EXE file: {s}");
    Ok(())
}

pub fn preflight(p: &Plan) -> Result<Adapter> {
    let a = p.check(
        &adapters()?,
        &if p.networks.is_empty() {
            Vec::new()
        } else {
            routes()?
        },
    )?;
    for s in &p.apps {
        check_exe(s)?;
    }
    if !p.services.is_empty() {
        let current = crate::routing::services()?;
        for service in &p.services {
            ensure!(
                current.contains(service),
                "Service stopped, inaccessible or changed: {}",
                service.name
            );
        }
    }
    Ok(a)
}

/// Query the routing table only. No socket creation, DNS, route, or WFP edits.
fn lookup(ip: Ipv4Addr, selected: Option<&Adapter>) -> Result<serde_json::Value> {
    let mut row = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    let luid = selected.map(|a| NET_LUID_LH { Value: a.luid });
    unsafe {
        ok(
            GetBestRoute2(
                luid.as_ref().map_or(null(), std::ptr::from_ref),
                0,
                null(),
                &addr(ip),
                0,
                &mut row,
                &mut source,
            ),
            "GetBestRoute2",
        )?;
        let id = row.InterfaceLuid.Value;
        ensure!(
            selected.is_none_or(|a| a.luid == id && a.index == row.InterfaceIndex),
            "Adapter changed during lookup"
        );
        let src = ipv4(&source)?;
        ensure!(!src.is_unspecified(), "No IPv4 source");
        Ok(serde_json::json!({
            "interface_index":row.InterfaceIndex,"luid":id.to_string(),"source":src,
            "prefix":format!("{}/{}",ipv4(&row.DestinationPrefix.Prefix)?,row.DestinationPrefix.PrefixLength),
            "next_hop":ipv4(&row.NextHop)?,"route_metric":row.Metric
        }))
    }
}
pub fn diagnose(plan: &Plan, ip: Ipv4Addr) -> Result<()> {
    ensure!(
        !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() && !ip.is_broadcast(),
        "Expected a remote unicast IPv4 address"
    );
    let adapter = preflight(plan)?;
    let mut identities = 0;
    for path in plan
        .apps
        .iter()
        .chain(plan.services.iter().map(|s| &s.path))
    {
        let mut raw = null_mut();
        unsafe {
            ok(
                FwpmGetAppIdFromFileName0(wide(path).as_ptr(), &mut raw),
                "FwpmGetAppIdFromFileName0",
            )?;
            ensure!(!raw.is_null(), "Missing WFP App ID");
            let blob = Blob(raw);
            ensure!(
                (*blob.0).size > 0 && !(*blob.0).data.is_null(),
                "Empty WFP App ID"
            );
        }
        identities += 1;
    }
    let normal = lookup(ip, None).unwrap_or_else(|e| serde_json::json!({"error":e.to_string()}));
    let chosen = lookup(ip, Some(&adapter))?;
    ensure!(adapter == preflight(plan)?, "Adapter changed");
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "destination":ip,"adapter":adapter.name,"guid":adapter.guid,
            "app_ids_checked":identities,"own_process_services":plan.services.len(),
            "system_route":normal,"selected_route":chosen,"network_changes":false,
            "reachability_tested":false,"transparent_redirection":false
        }))?
    );
    Ok(())
}
struct Blob(*mut FWP_BYTE_BLOB);
impl Drop for Blob {
    fn drop(&mut self) {
        let mut mem = self.0.cast::<c_void>();
        unsafe { FwpmFreeMemory0(&mut mem) }
    }
}
struct Engine(HANDLE);
impl Drop for Engine {
    fn drop(&mut self) {
        // Closing a dynamic session releases both the private sublayer and all
        // filters, including if a later route creation failed.
        if let Err(e) = ok(unsafe { FwpmEngineClose0(self.0) }, "FwpmEngineClose0") {
            eprintln!("{e}");
        }
    }
}
impl Engine {
    fn open(p: &Plan, mut luid: u64) -> Result<Self> {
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
        let mut title = wide("SplitTun | Temporary application guard");
        let display = FWPM_DISPLAY_DATA0 {
            name: title.as_mut_ptr(),
            description: null_mut(),
        };
        let mut layer = FWPM_SUBLAYER0 {
            displayData: display,
            weight: 0x7200,
            ..Default::default()
        };
        // The transaction belongs to this handle. On any error its dynamic
        // session closes and WFP aborts uncommitted changes.
        unsafe {
            ok(UuidCreate(&mut layer.subLayerKey) as u32, "UuidCreate")?;
            ok(FwpmTransactionBegin0(handle, 0), "FwpmTransactionBegin0")?;
            ok(
                FwpmSubLayerAdd0(handle, &layer, null_mut()),
                "FwpmSubLayerAdd0",
            )?;
            for name in &p.apps {
                let mut blob = null_mut();
                ok(
                    FwpmGetAppIdFromFileName0(wide(name).as_ptr(), &mut blob),
                    "FwpmGetAppIdFromFileName0",
                )?;
                ensure!(!blob.is_null(), "Missing WFP App ID");
                let app = Blob(blob);
                let mut conditions = [
                    FWPM_FILTER_CONDITION0 {
                        fieldKey: FWPM_CONDITION_ALE_APP_ID,
                        matchType: FWP_MATCH_EQUAL,
                        conditionValue: FWP_CONDITION_VALUE0 {
                            r#type: FWP_BYTE_BLOB_TYPE,
                            Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: app.0 },
                        },
                    },
                    FWPM_FILTER_CONDITION0 {
                        fieldKey: FWPM_CONDITION_IP_NEXTHOP_INTERFACE,
                        matchType: FWP_MATCH_NOT_EQUAL,
                        conditionValue: FWP_CONDITION_VALUE0 {
                            r#type: FWP_UINT64,
                            Anonymous: FWP_CONDITION_VALUE0_0 { uint64: &mut luid },
                        },
                    },
                ];
                for key in [
                    FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                    FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                ] {
                    let filter = FWPM_FILTER0 {
                        displayData: display,
                        layerKey: key,
                        subLayerKey: layer.subLayerKey,
                        numFilterConditions: conditions.len() as u32,
                        filterCondition: conditions.as_mut_ptr(),
                        action: FWPM_ACTION0 {
                            r#type: FWP_ACTION_BLOCK,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    ok(
                        FwpmFilterAdd0(handle, &filter, null_mut(), null_mut()),
                        "FwpmFilterAdd0",
                    )?;
                }
            }
            ok(FwpmTransactionCommit0(handle), "FwpmTransactionCommit0")?;
        }
        Ok(engine)
    }
}

struct Created {
    row: MIB_IPFORWARD_ROW2,
    since: Instant,
}
impl Created {
    fn remove(&self) -> Result<()> {
        let mut current = self.row;
        let status = unsafe { GetIpForwardEntry2(&mut current) };
        if status == ERROR_NOT_FOUND {
            return Ok(());
        }
        ok(status, "GetIpForwardEntry2")?;
        // Do not delete an unlimited, replaced, or externally modified route.
        ensure!(
            current.Metric == self.row.Metric
                && current.Protocol == self.row.Protocol
                && !current.Immortal
                && current.ValidLifetime <= TTL
                && current.PreferredLifetime <= TTL
                && !current.Publish
                && !current.AutoconfigureAddress
                && (current.Age as u64).abs_diff(self.since.elapsed().as_secs()) <= 4,
            "Route identity changed. Not removed: {}/{}",
            ipv4(&self.row.DestinationPrefix.Prefix)?,
            self.row.DestinationPrefix.PrefixLength
        );
        ok(
            unsafe { DeleteIpForwardEntry2(&current) },
            "DeleteIpForwardEntry2",
        )
    }
}

pub struct Session {
    created: Vec<Created>,
    _guard: Option<Engine>,
}
impl Session {
    pub fn start(p: &Plan, expected: &Adapter) -> Result<Self> {
        ensure!(
            p.schema == 1 && p.https_port.is_none() && p.services.is_empty(),
            "Not a WFP profile"
        );
        ensure!(&preflight(p)? == expected, "Adapter changed");
        let mut session = Self {
            created: Vec::with_capacity(p.networks.len()),
            _guard: if p.apps.is_empty() {
                None
            } else {
                Some(Engine::open(p, expected.luid)?)
            },
        };
        for n in &p.networks {
            let mut r = MIB_IPFORWARD_ROW2::default();
            unsafe { InitializeIpForwardEntry(&mut r) }
            r.InterfaceLuid.Value = expected.luid;
            r.InterfaceIndex = expected.index;
            r.DestinationPrefix = IP_ADDRESS_PREFIX {
                Prefix: addr(n.addr()),
                PrefixLength: n.prefix_len(),
            };
            r.SitePrefixLength = n.prefix_len();
            r.NextHop = addr(p.gateway.context("Missing gateway")?);
            r.Metric = METRIC;
            r.Protocol = MIB_IPPROTO_NETMGMT;
            r.ValidLifetime = TTL;
            r.PreferredLifetime = TTL;
            r.Immortal = false;
            r.Publish = false;
            r.AutoconfigureAddress = false;
            let since = Instant::now();
            ok(
                unsafe { CreateIpForwardEntry2(&r) },
                "CreateIpForwardEntry2",
            )?;
            session.created.push(Created { row: r, since });
        }
        Ok(session)
    }
    pub fn clear(&mut self) -> Result<()> {
        let mut errs = Vec::new();
        for row in self.created.drain(..).rev() {
            if let Err(e) = row.remove() {
                errs.push(e.to_string());
            }
        }
        ensure!(errs.is_empty(), "{}", errs.join("; "));
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Err(e) = self.clear() {
            eprintln!("Cleanup: {e}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_roundtrip() {
        for a in ["192.168.0.3", "10.77.0.0", "0.0.0.0"] {
            let ip = a.parse().unwrap();
            assert_eq!(ipv4(&addr(ip)).unwrap(), ip);
        }
    }
    #[test]
    fn guid_format() {
        assert_eq!(
            guid(GUID::from_u128(0xaabbccdd_0011_2233_4455_66778899aabb)),
            "aabbccdd-0011-2233-4455-66778899aabb"
        );
    }
}
