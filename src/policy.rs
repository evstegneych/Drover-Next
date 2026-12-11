use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use anyhow::{Context, Result};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_WINNT;
use windows_sys::core::{GUID, w};

use drover_next::routing::discord_executables;

const BASE: u128 = 0xe7648d1c_ab05_4d6e_a81e_288894752100;
const SUBLAYER: GUID = GUID::from_u128(BASE | 0x11);
const LAYERS: [GUID; 6] = [
    FWPM_LAYER_ALE_AUTH_CONNECT_V4,
    FWPM_LAYER_ALE_AUTH_CONNECT_V6,
    FWPM_LAYER_OUTBOUND_IPPACKET_V4,
    FWPM_LAYER_OUTBOUND_IPPACKET_V6,
    FWPM_LAYER_ALE_ENDPOINT_CLOSURE_V4,
    FWPM_LAYER_ALE_ENDPOINT_CLOSURE_V6,
];

fn checked(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

pub struct Policy {
    // The WFP session is owned by this value and can move between worker threads.
    engine: usize,
    apps: BTreeMap<PathBuf, [u64; 4]>,
}

impl Policy {
    pub fn new(root: &Path) -> Result<Self> {
        let session = FWPM_SESSION0 {
            flags: FWPM_SESSION_FLAG_DYNAMIC,
            txnWaitTimeoutInMSec: 3000,
            ..Default::default()
        };
        let mut engine = null_mut();
        checked(unsafe {
            FwpmEngineOpen0(null(), RPC_C_AUTHN_WINNT, null(), &session, &mut engine)
        })
        .context("open dynamic Windows Filtering Platform session")?;
        let mut policy = Self {
            engine: engine as usize,
            apps: BTreeMap::new(),
        };
        policy.transaction(|policy| {
            let sublayer = FWPM_SUBLAYER0 {
                subLayerKey: SUBLAYER,
                displayData: display_name(),
                weight: 0x5000,
                ..Default::default()
            };
            checked(unsafe { FwpmSubLayerAdd0(policy.handle(), &sublayer, null_mut()) })
                .context("add Drover Next WFP sublayer")?;
            for (index, layer) in LAYERS.into_iter().enumerate() {
                let callout = FWPM_CALLOUT0 {
                    calloutKey: GUID::from_u128(BASE | (index as u128 + 1)),
                    displayData: display_name(),
                    applicableLayer: layer,
                    ..Default::default()
                };
                checked(unsafe {
                    FwpmCalloutAdd0(policy.handle(), &callout, null_mut(), null_mut())
                })
                .with_context(|| format!("register WFP callout {}", index + 1))?;
            }
            policy.filter(2, None)?;
            policy.filter(3, None)?;
            Ok(())
        })?;
        policy.refresh(root)?;
        Ok(policy)
    }

    pub fn refresh(&mut self, root: &Path) -> Result<()> {
        let desired = discord_executables(root).context("discover Discord executables")?;
        let installed: BTreeSet<_> = self.apps.keys().cloned().collect();
        if desired == installed {
            return Ok(());
        }
        let next = self.transaction(|policy| {
            let mut next = policy.apps.clone();
            for path in installed.difference(&desired) {
                if let Some(filters) = next.remove(path) {
                    for id in filters {
                        checked(unsafe { FwpmFilterDeleteById0(policy.handle(), id) })?;
                    }
                }
            }
            for path in desired.difference(&installed) {
                let id = AppId::for_path(path)?;
                let filters = [
                    policy.filter(0, Some(&id))?,
                    policy.filter(1, Some(&id))?,
                    policy.filter(4, Some(&id))?,
                    policy.filter(5, Some(&id))?,
                ];
                next.insert(path.clone(), filters);
            }
            Ok(next)
        })?;
        self.apps = next;
        log::info!("Matching {} Discord executables in WFP", self.apps.len());
        Ok(())
    }

    fn handle(&self) -> HANDLE {
        self.engine as HANDLE
    }

    fn transaction<T>(&mut self, operation: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        checked(unsafe { FwpmTransactionBegin0(self.handle(), 0) })
            .context("begin WFP transaction")?;
        let result = operation(self).and_then(|value| {
            checked(unsafe { FwpmTransactionCommit0(self.handle()) })
                .context("commit WFP transaction")?;
            Ok(value)
        });
        if result.is_err() {
            unsafe { FwpmTransactionAbort0(self.handle()) };
        }
        result
    }

    fn filter(&self, index: usize, app: Option<&AppId>) -> Result<u64> {
        let mut condition = app.map(|id| FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_ALE_APP_ID,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_BYTE_BLOB_TYPE,
                Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: id.0 },
            },
        });
        let filter = FWPM_FILTER0 {
            displayData: display_name(),
            layerKey: LAYERS[index],
            subLayerKey: SUBLAYER,
            numFilterConditions: u32::from(condition.is_some()),
            filterCondition: condition.as_mut().map_or(null_mut(), |value| value),
            action: FWPM_ACTION0 {
                r#type: if app.is_none() {
                    FWP_ACTION_CALLOUT_UNKNOWN
                } else {
                    FWP_ACTION_CALLOUT_INSPECTION
                },
                Anonymous: FWPM_ACTION0_0 {
                    calloutKey: GUID::from_u128(BASE | (index as u128 + 1)),
                },
            },
            ..Default::default()
        };
        let mut id = 0;
        checked(unsafe { FwpmFilterAdd0(self.handle(), &filter, null_mut(), &mut id) })
            .with_context(|| format!("add filter for WFP callout {}", index + 1))?;
        Ok(id)
    }
}

impl Drop for Policy {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.handle()) };
    }
}

fn display_name() -> FWPM_DISPLAY_DATA0 {
    FWPM_DISPLAY_DATA0 {
        name: w!("Drover Next").cast_mut(),
        description: null_mut(),
    }
}

struct AppId(*mut FWP_BYTE_BLOB);

impl AppId {
    fn for_path(path: &Path) -> Result<Self> {
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut id = null_mut();
        checked(unsafe { FwpmGetAppIdFromFileName0(name.as_ptr(), &mut id) })
            .with_context(|| format!("resolve WFP application identity for {}", path.display()))?;
        Ok(Self(id))
    }
}

impl Drop for AppId {
    fn drop(&mut self) {
        let mut memory = self.0.cast();
        unsafe { FwpmFreeMemory0(&mut memory) };
    }
}
