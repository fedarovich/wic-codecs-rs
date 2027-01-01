//! Reads the settings of the codecs from the environment and the registry.
//!
//! | Setting | Environment variable | Registry value (`REG_DWORD` or `REG_SZ`) |
//! |---|---|---|
//! | Threads per image | `WICCODECSRS_THREADS` | `Threads` |
//! | Memory limit in MiB | `WICCODECSRS_MEMORY_LIMIT_MB` | `MemoryLimitMB` |
//!
//! The registry values live in `Software\WicCodecsRs`, in `HKEY_CURRENT_USER` and `HKEY_LOCAL_MACHINE`. The
//! environment wins over the user's key, which wins over the machine's. On 64-bit Windows 32-bit programs
//! read the same keys as 64-bit programs, not the ones under `WOW6432Node`.

use std::sync::Once;

use wic_codecs_core::Settings;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!(r"Software\WicCodecsRs");

/// 32-bit programs on 64-bit Windows read the key 64-bit programs read: one setting serves both.
const VIEW: REG_ROUTINE_FLAGS = RRF_SUBKEY_WOW6464KEY;

static INIT: Once = Once::new();

/// Reads the settings on the first call and stores them for the codecs.
pub(crate) fn init() {
    INIT.call_once(|| {
        let mut settings = Settings::default();
        if let Some(memory) = physical_memory() {
            settings.memory_limit = Settings::default_memory_limit(memory);
        }
        if let Some(threads) = read("WICCODECSRS_THREADS", "Threads").filter(|&threads| threads >= 1) {
            settings.threads = threads.min(256) as u32;
        }
        if let Some(megabytes) =
            read("WICCODECSRS_MEMORY_LIMIT_MB", "MemoryLimitMB").filter(|&megabytes| megabytes >= 1)
        {
            settings.memory_limit = megabytes.saturating_mul(1 << 20);
        }
        Settings::init(settings);
    });
}

fn physical_memory() -> Option<u64> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the structure is valid for writes and carries its size.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullTotalPhys)
}

fn read(variable: &str, value: &str) -> Option<u64> {
    if let Some(number) = std::env::var(variable).ok().and_then(|text| text.trim().parse().ok()) {
        return Some(number);
    }
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| read_registry(root, value))
}

fn read_registry(root: HKEY, value: &str) -> Option<u64> {
    let name = HSTRING::from(value);
    let mut number = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the buffer is a u32 of the size passed.
    let result = unsafe {
        RegGetValueW(
            root,
            KEY,
            &name,
            RRF_RT_REG_DWORD | VIEW,
            None,
            Some((&raw mut number).cast()),
            Some(&mut size),
        )
    };
    if result.is_ok() {
        return Some(u64::from(number));
    }
    let mut text = [0u16; 32];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: the buffer is valid for writes of the size passed, in bytes.
    let result = unsafe {
        RegGetValueW(
            root,
            KEY,
            &name,
            RRF_RT_REG_SZ | VIEW,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if result.is_err() {
        return None;
    }
    let length = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..length]).trim().parse().ok()
}
