#![cfg(windows)]

use std::ptr;

use windows::core::{IUnknown, Interface, BSTR, VARIANT};
use windows::Win32::Foundation::S_FALSE;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket, CoUninitialize,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayCreateVector, SafeArrayDestroy, SafeArrayGetLBound,
    SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VT_ARRAY, VT_UI1};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};

use crate::backend::{BiosWmiBackend, WmiResponse};
use crate::error::LogoError;
use crate::protocol::{WMI_CLASS, WMI_INPUT_CLASS, WMI_NAMESPACE, WMI_SIGNATURE};

/// Native Windows WMI backend mirroring `HP::Shared::ChpqWmiBiosInterface` (`HPBIOSUPDREC.exe`).
pub struct WindowsWmiBackend {
    services: IWbemServices,
    instance_path: BSTR,
    com_initialized: bool,
}

impl WindowsWmiBackend {
    pub fn connect() -> Result<Self, LogoError> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let com_initialized = hr.is_ok();
            // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread.
            if hr.is_err() && hr.0 != -2147417850i32 {
                return Err(LogoError::Transport(format!(
                    "CoInitializeEx failed: 0x{:08X}",
                    hr.0 as u32
                )));
            }

            // Ignore RPC_E_TOO_LATE if security was already initialized.
            let _ = CoInitializeSecurity(
                None,
                -1,
                None,
                None,
                RPC_C_AUTHN_LEVEL_DEFAULT,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
                None,
            );

            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(|e| {
                    LogoError::Transport(format!("CoCreateInstance(WbemLocator) failed: {e}"))
                })?;

            let ns = BSTR::from(WMI_NAMESPACE);
            let services = locator
                .ConnectServer(
                    &ns,
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .map_err(|e| {
                    LogoError::Transport(format!(
                        "WMI ConnectServer({WMI_NAMESPACE}) failed (run as Administrator): {e}"
                    ))
                })?;

            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .map_err(|e| LogoError::Transport(format!("CoSetProxyBlanket failed: {e}")))?;

            let instance_path = find_hpqbintm_instance_path(&services)?;

            Ok(Self {
                services,
                instance_path,
                com_initialized,
            })
        }
    }
}

impl Drop for WindowsWmiBackend {
    fn drop(&mut self) {
        if self.com_initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

impl BiosWmiBackend for WindowsWmiBackend {
    fn execute(
        &mut self,
        command: u32,
        command_type: u32,
        in_data: &[u8],
        out_size: usize,
    ) -> Result<WmiResponse, LogoError> {
        let method_name = BSTR::from(format!("hpqBIOSInt{out_size}"));
        unsafe {
            let mut class_obj: Option<IWbemClassObject> = None;
            self.services
                .GetObject(
                    &BSTR::from(WMI_CLASS),
                    Default::default(),
                    None,
                    Some(&mut class_obj),
                    None,
                )
                .map_err(|e| {
                    LogoError::Transport(format!("GetObject({WMI_CLASS}) failed: {e}"))
                })?;
            let class_obj = class_obj.ok_or_else(|| {
                LogoError::Transport(format!("GetObject({WMI_CLASS}) returned null"))
            })?;

            let mut in_params_def: Option<IWbemClassObject> = None;
            class_obj
                .GetMethod(&method_name, 0, &mut in_params_def, ptr::null_mut())
                .map_err(|e| {
                    LogoError::Transport(format!("GetMethod({method_name}) failed: {e}"))
                })?;
            let in_params_def = in_params_def.ok_or_else(|| {
                LogoError::Transport(format!("GetMethod({method_name}) returned null in_params"))
            })?;

            let in_params = in_params_def.SpawnInstance(0).map_err(|e| {
                LogoError::Transport(format!("SpawnInstance(in_params) failed: {e}"))
            })?;

            // Create hpqBDataIn instance and populate Sign, Command, CommandType, Size, hpqBData
            let mut data_in_class: Option<IWbemClassObject> = None;
            self.services
                .GetObject(
                    &BSTR::from(WMI_INPUT_CLASS),
                    Default::default(),
                    None,
                    Some(&mut data_in_class),
                    None,
                )
                .map_err(|e| {
                    LogoError::Transport(format!("GetObject({WMI_INPUT_CLASS}) failed: {e}"))
                })?;
            let data_in_class = data_in_class.ok_or_else(|| {
                LogoError::Transport(format!("GetObject({WMI_INPUT_CLASS}) returned null"))
            })?;
            let data_in = data_in_class.SpawnInstance(0).map_err(|e| {
                LogoError::Transport(format!("SpawnInstance({WMI_INPUT_CLASS}) failed: {e}"))
            })?;

            put_byte_array(&data_in, "Sign", &WMI_SIGNATURE)?;
            put_i32(&data_in, "Command", command as i32)?;
            put_i32(&data_in, "CommandType", command_type as i32)?;
            put_i32(&data_in, "Size", in_data.len() as i32)?;
            if !in_data.is_empty() {
                put_byte_array(&data_in, "hpqBData", in_data)?;
            }

            // Attach data_in to in_params.InData
            let data_in_unk: IUnknown = data_in.into();
            let in_data_var = VARIANT::from(data_in_unk);
            in_params
                .Put(&BSTR::from("InData"), 0, &in_data_var, 0)
                .map_err(|e| LogoError::Transport(format!("Put(InData) failed: {e}")))?;
            drop(in_data_var);

            let mut out_params: Option<IWbemClassObject> = None;
            self.services
                .ExecMethod(
                    &self.instance_path,
                    &method_name,
                    Default::default(),
                    None,
                    &in_params,
                    Some(&mut out_params),
                    None,
                )
                .map_err(|e| {
                    LogoError::Transport(format!("ExecMethod({method_name}) failed: {e}"))
                })?;

            let out_params = out_params.ok_or_else(|| {
                LogoError::Transport("ExecMethod returned null out_params".into())
            })?;

            let mut out_data_var = VARIANT::default();
            out_params
                .Get(&BSTR::from("OutData"), 0, &mut out_data_var, None, None)
                .map_err(|e| LogoError::Transport(format!("Get(OutData) failed: {e}")))?;

            let out_data_obj: IWbemClassObject = extract_wbem_object(&out_data_var)?;
            let return_code = get_u32(&out_data_obj, "rwReturnCode")?;
            let data = if out_size > 0 {
                get_byte_array(&out_data_obj, "Data")?
            } else {
                Vec::new()
            };

            Ok(WmiResponse { return_code, data })
        }
    }
}

unsafe fn find_hpqbintm_instance_path(services: &IWbemServices) -> Result<BSTR, LogoError> {
    let query = BSTR::from(format!("SELECT * FROM {WMI_CLASS}"));
    let enumerator = services
        .ExecQuery(
            &BSTR::from("WQL"),
            &query,
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
        .map_err(|e| {
            LogoError::Transport(format!("ExecQuery(SELECT * FROM {WMI_CLASS}) failed: {e}"))
        })?;

    let mut objects = [None; 1];
    let mut returned = 0u32;
    let hr = enumerator.Next(WBEM_INFINITE, &mut objects, &mut returned);
    if hr == S_FALSE || returned == 0 {
        return Err(LogoError::Transport(format!(
            "no WMI instance of {WMI_CLASS} found (not an HP system or HP BIOS WMI driver missing)"
        )));
    }
    let obj = objects[0]
        .take()
        .ok_or_else(|| LogoError::Transport("WMI enumerator returned empty object".into()))?;

    let mut relpath_var = VARIANT::default();
    obj.Get(&BSTR::from("__RELPATH"), 0, &mut relpath_var, None, None)
        .map_err(|e| LogoError::Transport(format!("Get(__RELPATH) failed: {e}")))?;

    let path_str = BSTR::try_from(&relpath_var)
        .map_err(|e| LogoError::Transport(format!("__RELPATH is not a BSTR: {e}")))?;
    Ok(path_str)
}

unsafe fn put_i32(obj: &IWbemClassObject, name: &str, value: i32) -> Result<(), LogoError> {
    let var = VARIANT::from(value);
    obj.Put(&BSTR::from(name), 0, &var, 0)
        .map_err(|e| LogoError::Transport(format!("Put({name}) failed: {e}")))
}

#[repr(C)]
struct RawSafeArrayVariant {
    vt: u16,
    w_reserved1: u16,
    w_reserved2: u16,
    w_reserved3: u16,
    parray: *mut SAFEARRAY,
}

unsafe fn put_byte_array(obj: &IWbemClassObject, name: &str, bytes: &[u8]) -> Result<(), LogoError> {
    let psa = SafeArrayCreateVector(VT_UI1, 0, bytes.len() as u32);
    if psa.is_null() {
        return Err(LogoError::Transport(format!(
            "SafeArrayCreateVector failed for {name}"
        )));
    }
    let mut raw_ptr: *mut std::ffi::c_void = ptr::null_mut();
    if let Err(e) = SafeArrayAccessData(psa, &mut raw_ptr) {
        let _ = SafeArrayDestroy(psa);
        return Err(LogoError::Transport(format!(
            "SafeArrayAccessData failed for {name}: {e}"
        )));
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), raw_ptr as *mut u8, bytes.len());
    let _ = SafeArrayUnaccessData(psa);

    let mut var = VARIANT::default();
    let raw = (&mut var as *mut VARIANT).cast::<RawSafeArrayVariant>();
    (*raw).vt = (VT_ARRAY | VT_UI1).0;
    (*raw).parray = psa;

    let res = obj.Put(&BSTR::from(name), 0, &var, 0);
    drop(var);
    res.map_err(|e| LogoError::Transport(format!("Put({name}) failed: {e}")))
}

unsafe fn extract_wbem_object(var: &VARIANT) -> Result<IWbemClassObject, LogoError> {
    let unk = IUnknown::try_from(var)
        .map_err(|e| LogoError::Transport(format!("OutData is not an IUnknown object: {e}")))?;
    unk.cast()
        .map_err(|e| LogoError::Transport(format!("cast OutData to IWbemClassObject failed: {e}")))
}

unsafe fn get_u32(obj: &IWbemClassObject, name: &str) -> Result<u32, LogoError> {
    let mut var = VARIANT::default();
    obj.Get(&BSTR::from(name), 0, &mut var, None, None)
        .map_err(|e| LogoError::Transport(format!("Get({name}) failed: {e}")))?;
    if let Ok(v) = u32::try_from(&var) {
        return Ok(v);
    }
    let v = i32::try_from(&var)
        .map_err(|e| LogoError::Transport(format!("convert {name} to integer failed: {e}")))?;
    Ok(v as u32)
}

unsafe fn get_byte_array(obj: &IWbemClassObject, name: &str) -> Result<Vec<u8>, LogoError> {
    let mut var = VARIANT::default();
    obj.Get(&BSTR::from(name), 0, &mut var, None, None)
        .map_err(|e| LogoError::Transport(format!("Get({name}) failed: {e}")))?;

    let raw = (&var as *const VARIANT).cast::<RawSafeArrayVariant>();
    let vt = (*raw).vt;
    if vt != (VT_ARRAY | VT_UI1).0 {
        return Err(LogoError::Transport(format!(
            "expected VT_ARRAY|VT_UI1 for {name}, got vt=0x{vt:X}"
        )));
    }
    let psa = (*raw).parray;
    if psa.is_null() {
        return Ok(Vec::new());
    }
    let lbound = SafeArrayGetLBound(psa, 1)
        .map_err(|e| LogoError::Transport(format!("SafeArrayGetLBound failed: {e}")))?;
    let ubound = SafeArrayGetUBound(psa, 1)
        .map_err(|e| LogoError::Transport(format!("SafeArrayGetUBound failed: {e}")))?;
    let len = (ubound - lbound + 1).max(0) as usize;

    let mut data_ptr: *mut std::ffi::c_void = ptr::null_mut();
    SafeArrayAccessData(psa, &mut data_ptr)
        .map_err(|e| LogoError::Transport(format!("SafeArrayAccessData failed: {e}")))?;
    let slice = std::slice::from_raw_parts(data_ptr as *const u8, len);
    let out = slice.to_vec();
    let _ = SafeArrayUnaccessData(psa);
    Ok(out)
}
