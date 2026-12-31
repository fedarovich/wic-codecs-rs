//! Self-registration: what `regsvr32` does with the DLL.
//!
//! The codecs are registered for the machine when the caller may write there (an elevated `regsvr32`) and for
//! the current user otherwise. The environment variable `WICCODECSRS_FORMATS` chooses the formats: a list of
//! format keys separated by `;` or `,`, or `all`; without it, the formats Windows has no codec of its own for.
//! Unregistering removes every format, from the user and, when permitted, from the machine.

use std::path::{Path, PathBuf};

use wic_codecs_core::formats::{self, Format};
use wic_codecs_core::registration::{
    self, PHOTO_THUMBNAIL_PROVIDER, RegistryData, RegistryEntry, SHELL_OWNER_VALUE,
};
use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HMODULE, WIN32_ERROR,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_BINARY, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RRF_RT_ANY, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetValueExW,
};
use windows_core::{HSTRING, PCWSTR, w};

use crate::error::{ComResult, Failure};
use crate::log;

/// The environment variable that chooses the formats to register.
pub(crate) const FORMATS_VARIABLE: &str = "WICCODECSRS_FORMATS";

/// The key COM classes are registered under, in the hive of the machine or of the user.
const CLASSES: PCWSTR = w!(r"Software\Classes");

/// Whether this build has the HEIC codec.
pub(crate) const HEIC: bool = cfg!(feature = "heic");

/// An open registry key, closed when dropped.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this module and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn check(result: WIN32_ERROR) -> ComResult<()> {
    if result == ERROR_SUCCESS { Ok(()) } else { Err(Failure::Com(result.to_hresult())) }
}

impl Key {
    fn open(parent: HKEY, path: &str, access: REG_SAM_FLAGS) -> Result<Key, WIN32_ERROR> {
        let mut key = HKEY::default();
        // SAFETY: the path is a terminated string and `key` is valid for the write of the handle.
        let result = unsafe { RegOpenKeyExW(parent, &HSTRING::from(path), None, access, &mut key) };
        if result == ERROR_SUCCESS { Ok(Key(key)) } else { Err(result) }
    }

    fn create(parent: HKEY, path: PCWSTR) -> Result<Key, WIN32_ERROR> {
        let mut key = HKEY::default();
        // SAFETY: the path is a terminated string and `key` is valid for the write of the handle.
        let result = unsafe {
            RegCreateKeyExW(
                parent,
                path,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                None,
            )
        };
        if result == ERROR_SUCCESS { Ok(Key(key)) } else { Err(result) }
    }

    fn set(&self, name: Option<&str>, kind: REG_VALUE_TYPE, data: &[u8]) -> ComResult<()> {
        let name = name.map(HSTRING::from);
        let name = name.as_ref().map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
        // SAFETY: the name is null or a terminated string that outlives the call.
        check(unsafe { RegSetValueExW(self.0, name, None, kind, Some(data)) })
    }

    fn set_string(&self, name: Option<&str>, value: &str) -> ComResult<()> {
        let units: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        self.set(name, REG_SZ, &units)
    }

    fn has_value(&self, name: &str) -> bool {
        // SAFETY: only the existence of the value is asked for; no buffer is passed.
        let result = unsafe {
            RegGetValueW(self.0, PCWSTR::null(), &HSTRING::from(name), RRF_RT_ANY, None, None, None)
        };
        result == ERROR_SUCCESS
    }

    /// Returns the number of subkeys and of values.
    fn counts(&self) -> Option<(u32, u32)> {
        let (mut keys, mut values) = (0, 0);
        // SAFETY: the two counts are valid for writes; nothing else is asked for.
        let result = unsafe {
            RegQueryInfoKeyW(
                self.0,
                None,
                None,
                None,
                Some(&mut keys),
                None,
                None,
                Some(&mut values),
                None,
                None,
                None,
                None,
            )
        };
        (result == ERROR_SUCCESS).then_some((keys, values))
    }

    fn delete_tree(&self, path: &str) -> ComResult<()> {
        // SAFETY: the path is a terminated string.
        let result = unsafe { RegDeleteTreeW(self.0, &HSTRING::from(path)) };
        if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(result) }
    }
}

/// Writes the registration of formats under a `Software\Classes` key.
fn register(classes: &Key, module_path: &str, selected: &[&'static Format]) -> ComResult<()> {
    for format in selected {
        write(classes, &registration::decoder_entries(format, module_path))?;
        write(classes, &registration::encoder_entries(format, module_path))?;
        for key in registration::shell_handler_keys(format) {
            add_thumbnail_handler(classes, &key)?;
        }
    }
    Ok(())
}

/// Removes the registration of formats from a `Software\Classes` key.
fn unregister(classes: &Key, selected: &[&'static Format]) -> ComResult<()> {
    for format in selected {
        for key in registration::owned_keys(format) {
            classes.delete_tree(&key)?;
        }
        for key in registration::shell_handler_keys(format) {
            remove_thumbnail_handler(classes, &key)?;
        }
    }
    Ok(())
}

fn write(classes: &Key, entries: &[RegistryEntry]) -> ComResult<()> {
    for entry in entries {
        let key = Key::create(classes.0, PCWSTR(HSTRING::from(entry.key.as_str()).as_ptr()))
            .map_err(|error| Failure::Com(error.to_hresult()))?;
        match &entry.data {
            RegistryData::KeyOnly => {}
            RegistryData::String(value) => key.set_string(entry.name, value)?,
            RegistryData::DWord(value) => key.set(entry.name, REG_DWORD, &value.to_le_bytes())?,
            RegistryData::Binary(value) => key.set(entry.name, REG_BINARY, value)?,
        }
    }
    Ok(())
}

/// Makes Explorer show thumbnails of the files of an extension through the photo thumbnail provider of
/// Windows, which asks WIC. A key that exists without the mark of this project belongs to Windows or to another
/// application and is left alone.
fn add_thumbnail_handler(classes: &Key, path: &str) -> ComResult<()> {
    if let Ok(existing) = Key::open(classes.0, path, KEY_READ) {
        if !existing.has_value(SHELL_OWNER_VALUE) {
            return Ok(());
        }
    }
    let handler = Key::create(classes.0, PCWSTR(HSTRING::from(path).as_ptr()))
        .map_err(|error| Failure::Com(error.to_hresult()))?;
    handler.set_string(None, PHOTO_THUMBNAIL_PROVIDER)?;
    handler.set_string(Some(SHELL_OWNER_VALUE), "1")
}

/// Removes a thumbnail provider key this project wrote, and the parents it created with it when nothing else
/// lives in them.
fn remove_thumbnail_handler(classes: &Key, path: &str) -> ComResult<()> {
    match Key::open(classes.0, path, KEY_READ) {
        Ok(handler) if handler.has_value(SHELL_OWNER_VALUE) => {}
        _ => return Ok(()),
    }
    classes.delete_tree(path)?;
    let mut parent = path;
    while let Some((rest, _)) = parent.rsplit_once('\\') {
        parent = rest;
        if parent.eq_ignore_ascii_case("SystemFileAssociations") {
            break;
        }
        match Key::open(classes.0, parent, KEY_READ).ok().and_then(|key| key.counts()) {
            Some((0, 0)) => {}
            _ => break,
        }
        // SAFETY: the path is a terminated string; the key has no subkeys.
        if unsafe { RegDeleteKeyW(classes.0, &HSTRING::from(parent)) } != ERROR_SUCCESS {
            break;
        }
    }
    Ok(())
}

/// Opens `Software\Classes` of the machine when the caller may write there, of the user otherwise.
fn open_classes() -> ComResult<(Key, &'static str)> {
    match Key::create(HKEY_LOCAL_MACHINE, CLASSES) {
        Ok(key) => Ok((key, "Machine")),
        Err(error) if error == ERROR_ACCESS_DENIED => {
            let key =
                Key::create(HKEY_CURRENT_USER, CLASSES).map_err(|error| Failure::Com(error.to_hresult()))?;
            Ok((key, "User"))
        }
        Err(error) => Err(Failure::Com(error.to_hresult())),
    }
}

/// Returns the path of the module this code is in.
fn module_path() -> ComResult<PathBuf> {
    let mut module = HMODULE::default();
    let address = module_path as *const u16;
    // SAFETY: the address is one of this module, and the handle is valid for the write. The reference count
    // of the module is left alone.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(address),
            &mut module,
        )
    }?;
    let mut buffer = vec![0u16; 1024];
    // SAFETY: the buffer is valid for writes of its length.
    let length = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(E_FAIL.into());
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..length])))
}

/// Returns the path applications load to get the codecs of the module at `module`.
///
/// On Windows on ARM the codec is installed as `WicCodecsRs_arm64.dll` and `WicCodecsRs_x64.dll` behind a
/// forwarder `WicCodecsRs.dll`, which hands every process the DLL of its architecture. It is the forwarder
/// that is registered.
fn registered_path(module: &Path) -> PathBuf {
    let stem = module.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    if let Some((base, "arm64" | "x64")) = stem.rsplit_once('_') {
        let forwarder = module.with_file_name(format!("{base}.dll"));
        if forwarder.is_file() {
            return forwarder;
        }
    }
    module.to_path_buf()
}

/// Registers the selected codecs of this DLL: the body of `DllRegisterServer`.
pub(crate) fn register_module() -> ComResult<()> {
    let selection = std::env::var(FORMATS_VARIABLE).ok();
    let selected =
        registration::select_formats(selection.as_deref(), HEIC).map_err(|_| Failure::Com(E_INVALIDARG))?;
    let path = registered_path(&module_path()?);
    let path = path.to_str().ok_or(Failure::Com(E_FAIL))?;
    let (classes, scope) = open_classes()?;
    // What an earlier registration chose and this one does not goes away
    let all: Vec<&'static Format> = formats::available(HEIC).collect();
    unregister(&classes, &all)?;
    register(&classes, path, &selected)?;
    let keys: Vec<&str> = selected.iter().map(|format| format.key).collect();
    log::registration("Register", scope, &keys.join(";"));
    Ok(())
}

/// Removes the registration of every codec, from the user and, when permitted, from the machine: the body of
/// `DllUnregisterServer`.
pub(crate) fn unregister_module() -> ComResult<()> {
    // Formats of a build with HEIC are removed by a build without it as well
    let all: Vec<&'static Format> = formats::all().iter().collect();
    let user = Key::create(HKEY_CURRENT_USER, CLASSES).map_err(|error| Failure::Com(error.to_hresult()))?;
    unregister(&user, &all)?;
    match Key::open(HKEY_LOCAL_MACHINE, r"Software\Classes", KEY_READ | KEY_WRITE) {
        Ok(machine) => unregister(&machine, &all)?,
        // Not elevated: only the registration of the user can be removed
        Err(error) if error == ERROR_ACCESS_DENIED => {}
        Err(error) => return Err(Failure::Com(error.to_hresult())),
    }
    log::registration("Unregister", "All", "");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dll_behind_a_forwarder_registers_the_forwarder() {
        let directory = std::env::temp_dir().join(format!("wic-codecs-rs-register-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let module = directory.join("WicCodecsRs_arm64.dll");
        // Without a forwarder next to it, the DLL registers itself
        assert_eq!(registered_path(&module), module);
        let forwarder = directory.join("WicCodecsRs.dll");
        std::fs::write(&forwarder, b"").unwrap();
        assert_eq!(registered_path(&module), forwarder);
        assert_eq!(registered_path(&directory.join("WicCodecsRs_x64.dll")), forwarder);
        assert_eq!(registered_path(&forwarder), forwarder);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
