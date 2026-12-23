//! The proxy settings of Windows, through WinINet. Writing to the registry
//! instead would miss automatic detection, which outranks a manual proxy.

#![allow(unsafe_code)]

use std::{ffi::c_void, io, net::SocketAddr, ptr};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::{
    Foundation::GlobalFree,
    Networking::WinInet::{
        INTERNET_OPTION_PER_CONNECTION_OPTION, INTERNET_OPTION_PROXY_SETTINGS_CHANGED,
        INTERNET_OPTION_REFRESH, INTERNET_PER_CONN_AUTOCONFIG_URL, INTERNET_PER_CONN_FLAGS,
        INTERNET_PER_CONN_FLAGS_UI, INTERNET_PER_CONN_OPTION_LISTW, INTERNET_PER_CONN_OPTIONW,
        INTERNET_PER_CONN_OPTIONW_0, INTERNET_PER_CONN_PROXY_BYPASS,
        INTERNET_PER_CONN_PROXY_SERVER, InternetQueryOptionW, InternetSetOptionW,
        PROXY_TYPE_DIRECT, PROXY_TYPE_PROXY,
    },
};

use crate::PlatformError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Settings {
    flags: u32,
    server: Option<String>,
    bypass: Option<String>,
    auto_config: Option<String>,
}

pub(super) fn ours(previous: &Settings, addr: SocketAddr) -> Settings {
    Settings {
        flags: PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY,
        server: Some(addr.to_string()),
        // Browsers skip the proxy for localhost unless told otherwise.
        bypass: Some("<-loopback>".to_owned()),
        auto_config: previous.auto_config.clone(),
    }
}

pub(super) fn uses(settings: &Settings, addr: SocketAddr) -> bool {
    settings.flags & PROXY_TYPE_PROXY != 0
        && settings.server.as_deref() == Some(addr.to_string().as_str())
}

/// These settings, but switched off if they lead to `addr`.
pub(super) fn without(settings: &Settings, addr: SocketAddr) -> Settings {
    if !uses(settings, addr) {
        return settings.clone();
    }
    Settings {
        flags: settings.flags & !PROXY_TYPE_PROXY | PROXY_TYPE_DIRECT,
        server: None,
        bypass: None,
        auto_config: settings.auto_config.clone(),
    }
}

pub(super) fn read() -> Result<Settings, PlatformError> {
    // Shows the state of the check boxes, which is what must be put back.
    query(INTERNET_PER_CONN_FLAGS_UI).or_else(|_| query(INTERNET_PER_CONN_FLAGS))
}

fn query(flags: u32) -> Result<Settings, PlatformError> {
    let mut options = [
        flags,
        INTERNET_PER_CONN_PROXY_SERVER,
        INTERNET_PER_CONN_PROXY_BYPASS,
        INTERNET_PER_CONN_AUTOCONFIG_URL,
    ]
    .map(|option| INTERNET_PER_CONN_OPTIONW {
        dwOption: option,
        ..Default::default()
    });
    let mut list = option_list(&mut options);
    let mut size = list.dwSize;
    // SAFETY: `list` points to `options`, which both live until the end of the
    // call, and the sizes are those of the real types.
    let ok = unsafe {
        InternetQueryOptionW(
            ptr::null(),
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            ptr::from_mut(&mut list).cast(),
            &mut size,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let [flags, server, bypass, auto_config] = options;
    // SAFETY: the call succeeded, so the first option holds a number and the
    // others hold strings, each taken exactly once.
    unsafe {
        Ok(Settings {
            flags: flags.Value.dwValue,
            server: take_string(server.Value.pszValue),
            bypass: take_string(bypass.Value.pszValue),
            auto_config: take_string(auto_config.Value.pszValue),
        })
    }
}

pub(super) fn apply(settings: &Settings) -> Result<(), PlatformError> {
    let mut server = wide(&settings.server);
    let mut bypass = wide(&settings.bypass);
    let mut auto_config = wide(&settings.auto_config);
    let text = |option, value: &mut Vec<u16>| INTERNET_PER_CONN_OPTIONW {
        dwOption: option,
        Value: INTERNET_PER_CONN_OPTIONW_0 {
            pszValue: value.as_mut_ptr(),
        },
    };
    let mut options = [
        INTERNET_PER_CONN_OPTIONW {
            dwOption: INTERNET_PER_CONN_FLAGS,
            Value: INTERNET_PER_CONN_OPTIONW_0 {
                dwValue: settings.flags,
            },
        },
        text(INTERNET_PER_CONN_PROXY_SERVER, &mut server),
        text(INTERNET_PER_CONN_PROXY_BYPASS, &mut bypass),
        text(INTERNET_PER_CONN_AUTOCONFIG_URL, &mut auto_config),
    ];
    let list = option_list(&mut options);
    set(
        INTERNET_OPTION_PER_CONNECTION_OPTION,
        ptr::from_ref(&list).cast(),
        list.dwSize,
    )?;
    // Tell running applications to look again.
    set(INTERNET_OPTION_PROXY_SETTINGS_CHANGED, ptr::null(), 0)?;
    set(INTERNET_OPTION_REFRESH, ptr::null(), 0)
}

fn set(option: u32, value: *const c_void, size: u32) -> Result<(), PlatformError> {
    // SAFETY: `value` is either null with size 0 or, from `apply`, a list whose
    // options and strings are still alive.
    if unsafe { InternetSetOptionW(ptr::null(), option, value, size) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn option_list(options: &mut [INTERNET_PER_CONN_OPTIONW]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        // The LAN connection, which stands for every connection except dial-up.
        pszConnection: ptr::null_mut(),
        dwOptionCount: options.len() as u32,
        dwOptionError: 0,
        pOptions: options.as_mut_ptr(),
    }
}

fn wide(text: &Option<String>) -> Vec<u16> {
    text.iter()
        .flat_map(|text| text.encode_utf16())
        .chain([0])
        .collect()
}

/// Copy a string that WinINet allocated, and free it.
///
/// # Safety
///
/// `text` must be null or a string from WinINet that nothing else uses.
unsafe fn take_string(text: *mut u16) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller guarantees a string that ends with a zero, owned by us.
    let copy = unsafe {
        let length = (0..).take_while(|i| *text.add(*i) != 0).count();
        let copy = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        GlobalFree(text.cast());
        copy
    };
    (!copy.is_empty()).then_some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_proxy_is_switched_off() {
        let addr: SocketAddr = "127.0.0.1:9090".parse().unwrap();
        let other = "127.0.0.1:8888".parse().unwrap();
        let before = Settings {
            flags: PROXY_TYPE_DIRECT,
            server: None,
            bypass: None,
            auto_config: Some("http://wpad/wpad.dat".to_owned()),
        };
        let on = ours(&before, addr);
        assert!(uses(&on, addr));
        assert_eq!(without(&on, addr), before);
        assert_eq!(without(&on, other), on);
        assert_eq!(without(&before, addr), before);
    }
}
