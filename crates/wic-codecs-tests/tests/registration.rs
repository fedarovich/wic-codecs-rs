//! Self-registration: what `regsvr32` does with the DLL, done to a corner of the registry made for the test.
//!
//! `HKEY_LOCAL_MACHINE` and `HKEY_CURRENT_USER` are pointed at keys of the test for the whole process, so
//! everything is in one test, and nothing of it reaches the registry the machine lives by.

#![allow(clippy::unwrap_used, reason = "tests fail by panicking")]

use std::collections::BTreeMap;
use std::path::Path;

use wic_codecs_core::formats::{self, Format, FormatId};
use wic_codecs_core::registration::{
    self, PHOTO_THUMBNAIL_PROVIDER, RegistryData, SHELL_OWNER_VALUE, select_formats,
};
use wic_codecs_tests::{register_server, unregister_server};
use windows::Win32::Foundation::{E_INVALIDARG, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_READ, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW,
    RegDeleteTreeW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegOverridePredefKey, RegSetKeySecurity,
    RegSetValueExW,
};
use windows_core::{HSTRING, PWSTR};

const FORMATS_VARIABLE: &str = "WICCODECSRS_FORMATS";
const CLASSES: &str = r"Software\Classes";
/// Where the keys of the test are, in the registry of the user.
const ROOT: &str = r"Software\WicCodecsRs.Test";
const HEIC: bool = cfg!(feature = "heic");
/// The right to change who may do what with a key.
const WRITE_DAC: REG_SAM_FLAGS = REG_SAM_FLAGS(0x0004_0000);

/// A value of the registry: its key under `Software\Classes`, its name, and what it holds.
type Values = BTreeMap<(String, String), Data>;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Data {
    Text(String),
    Number(u32),
    Other(Vec<u8>),
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key is open and closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn create(parent: HKEY, path: &str, access: REG_SAM_FLAGS) -> Key {
        let mut key = HKEY::default();
        // SAFETY: plain calls with valid pointers.
        let status = unsafe {
            RegCreateKeyExW(
                parent,
                &HSTRING::from(path),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &mut key,
                None,
            )
        };
        assert_eq!(status, ERROR_SUCCESS, "{path}");
        Key(key)
    }

    fn open(parent: HKEY, path: &str) -> Option<Key> {
        let mut key = HKEY::default();
        // SAFETY: plain calls with valid pointers.
        let status = unsafe { RegOpenKeyExW(parent, &HSTRING::from(path), None, KEY_READ, &mut key) };
        (status == ERROR_SUCCESS).then_some(Key(key))
    }

    fn set(&self, name: &str, value: &str) {
        let text: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        // SAFETY: plain calls with valid pointers.
        let status = unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_SZ, Some(&text)) };
        assert_eq!(status, ERROR_SUCCESS);
    }

    /// Collects the values of the key and of every key under it.
    fn values(&self, path: &str, found: &mut Values) {
        // SAFETY: plain calls; the buffers have the sizes passed.
        unsafe {
            for index in 0.. {
                let mut name = [0u16; 512];
                let (mut length, mut kind, mut size) = (name.len() as u32, 0u32, 0u32);
                let mut data = vec![0u8; 8192];
                size = size.max(data.len() as u32);
                let status = RegEnumValueW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr()),
                    Some(&mut size),
                );
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                assert_eq!(status, ERROR_SUCCESS, "{path}");
                data.truncate(size as usize);
                let data = if kind == REG_SZ.0 {
                    let units: Vec<u16> =
                        data.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
                    Data::Text(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
                } else if kind == REG_DWORD.0 && data.len() == 4 {
                    Data::Number(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
                } else {
                    Data::Other(data)
                };
                let name = String::from_utf16_lossy(&name[..length as usize]);
                found.insert((path.to_owned(), name), data);
            }
            let mut children = Vec::new();
            for index in 0.. {
                let mut name = [0u16; 512];
                let mut length = name.len() as u32;
                let status = RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                );
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                assert_eq!(status, ERROR_SUCCESS, "{path}");
                children.push(String::from_utf16_lossy(&name[..length as usize]));
            }
            for child in children {
                let key = Key::open(self.0, &child).unwrap();
                let path = if path.is_empty() { child } else { format!(r"{path}\{child}") };
                key.values(&path, found);
            }
        }
    }
}

/// The registry of the machine and of the user, for as long as this lives, are two keys of the test.
struct Redirect {
    base: String,
    machine: Key,
    user: Key,
}

impl Redirect {
    fn new() -> Self {
        let base = format!(r"{ROOT}\{}", std::process::id());
        let machine = Key::create(HKEY_CURRENT_USER, &format!(r"{base}\Machine"), KEY_ALL_ACCESS);
        let user = Key::create(HKEY_CURRENT_USER, &format!(r"{base}\User"), KEY_ALL_ACCESS);
        let redirect = Self { base, machine, user };
        // Were either of these to fail, the test would write to the registry itself: it does not go on
        // SAFETY: plain calls with open keys.
        unsafe {
            assert_eq!(RegOverridePredefKey(HKEY_LOCAL_MACHINE, Some(redirect.machine.0)), ERROR_SUCCESS);
            assert_eq!(RegOverridePredefKey(HKEY_CURRENT_USER, Some(redirect.user.0)), ERROR_SUCCESS);
        }
        redirect
    }

    /// Makes the classes of the machine a key that cannot be written to, as it is for a program that is not
    /// elevated, or one that can again.
    fn lock_machine(&self, locked: bool) {
        // Everyone may read and, unless locked, write; nothing is inherited from the keys above
        let rights = HSTRING::from(if locked { "D:P(A;CI;KR;;;WD)" } else { "D:P(A;CI;KA;;;WD)" });
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut classes = HKEY::default();
        // SAFETY: plain calls with valid pointers; the descriptor is made by the first and read by the last.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(&rights, 1, &mut descriptor, None).unwrap();
            // The owner of a key may always change who may do what with it
            let status =
                RegOpenKeyExW(self.machine.0, &HSTRING::from(CLASSES), None, WRITE_DAC, &mut classes);
            assert_eq!(status, ERROR_SUCCESS);
            let classes = Key(classes);
            let status = RegSetKeySecurity(classes.0, DACL_SECURITY_INFORMATION, descriptor);
            assert_eq!(status, ERROR_SUCCESS);
        }
    }

    fn values(root: &Key) -> Values {
        let mut found = Values::new();
        if let Some(classes) = Key::open(root.0, CLASSES) {
            classes.values("", &mut found);
        }
        found
    }
}

impl Drop for Redirect {
    fn drop(&mut self) {
        if Key::open(self.machine.0, CLASSES).is_some() {
            self.lock_machine(false);
        }
        // SAFETY: plain calls; the registry is itself again before the keys of the test are removed from it.
        unsafe {
            let _ = RegOverridePredefKey(HKEY_LOCAL_MACHINE, None);
            let _ = RegOverridePredefKey(HKEY_CURRENT_USER, None);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(self.base.as_str()));
            // The key the tests of all processes share goes with the last of them
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(ROOT));
        }
    }
}

/// What the registration of formats is to leave in a registry that held `before`.
fn expected(selected: &[&'static Format], module: &str, before: &Values) -> Values {
    let mut values = before.clone();
    for format in selected {
        let entries =
            [registration::decoder_entries(format, module), registration::encoder_entries(format, module)]
                .concat();
        for entry in entries {
            let data = match entry.data {
                RegistryData::KeyOnly => continue,
                RegistryData::String(text) => Data::Text(text),
                RegistryData::DWord(number) => Data::Number(number),
                RegistryData::Binary(bytes) => Data::Other(bytes),
            };
            values.insert((entry.key, entry.name.unwrap_or_default().to_owned()), data);
        }
        for key in registration::shell_handler_keys(format) {
            // A thumbnail provider someone else has chosen stays chosen
            if before.contains_key(&(key.clone(), String::new())) {
                continue;
            }
            values.insert((key.clone(), String::new()), Data::Text(PHOTO_THUMBNAIL_PROVIDER.to_owned()));
            values.insert((key, SHELL_OWNER_VALUE.to_owned()), Data::Text("1".to_owned()));
        }
    }
    values
}

fn select(selection: Option<&str>) {
    // SAFETY: the test is the only one of its program, and nothing else reads the environment meanwhile.
    unsafe {
        match selection {
            Some(selection) => std::env::set_var(FORMATS_VARIABLE, selection),
            None => std::env::remove_var(FORMATS_VARIABLE),
        }
    }
}

#[test]
fn registration_writes_what_the_model_says_and_takes_it_back() {
    let redirect = Redirect::new();
    let machine = || Redirect::values(&redirect.machine);
    let user = || Redirect::values(&redirect.user);

    // The thumbnails of one extension belong to another program already
    let jxl = formats::get(FormatId::JpegXl);
    let taken = registration::shell_handler_keys(jxl).remove(0);
    let other = "{11111111-2222-3333-4444-555555555555}";
    Key::create(redirect.machine.0, &format!(r"{CLASSES}\{taken}"), KEY_ALL_ACCESS).set("", other);
    let before = machine();
    assert_eq!(before.len(), 1);

    // Without a choice: the formats Windows has no codec for
    select(None);
    assert!(register_server().is_ok());
    let defaults = select_formats(None, HEIC).unwrap();
    assert!(defaults.iter().any(|format| format.id == FormatId::JpegXl));
    assert!(defaults.iter().all(|format| !format.inbox));
    let registered = machine();
    let server = (format!(r"CLSID\{}\InprocServer32", jxl.decoder_clsid()), String::new());
    let Some(Data::Text(module)) = registered.get(&server).cloned() else {
        panic!("no server is registered")
    };
    assert!(Path::new(&module).is_file(), "{module} is registered, and is no file");
    assert_eq!(registered, expected(&defaults, &module, &before));
    assert_eq!(registered.get(&(taken.clone(), String::new())), Some(&Data::Text(other.to_owned())));
    assert!(user().is_empty());

    // A choice replaces the one before it: what is not chosen again goes away
    select(Some("jpeg; WebP"));
    assert!(register_server().is_ok());
    let chosen = [formats::get(FormatId::Jpeg), formats::get(FormatId::WebP)];
    assert_eq!(machine(), expected(&chosen, &module, &before));
    select(Some("all"));
    assert!(register_server().is_ok());
    let all: Vec<&'static Format> = formats::available(HEIC).collect();
    assert_eq!(machine(), expected(&all, &module, &before));
    assert_eq!(all.len(), if HEIC { 7 } else { 6 });

    // A choice that names what is not there changes nothing
    for unknown in ["Jpeg;Tiff", "none"].into_iter().chain((!HEIC).then_some("Heic")) {
        select(Some(unknown));
        assert_eq!(register_server(), E_INVALIDARG, "{unknown}");
        assert_eq!(machine(), expected(&all, &module, &before));
    }

    // Unregistering takes back everything, and only that
    assert!(unregister_server().is_ok());
    assert_eq!(machine(), before);
    assert!(unregister_server().is_ok());
    assert_eq!(machine(), before);

    // A program that may not write to the registry of the machine registers for its user
    redirect.lock_machine(true);
    select(None);
    assert!(register_server().is_ok());
    assert_eq!(machine(), before);
    assert_eq!(user(), expected(&defaults, &module, &Values::new()));
    // ... and unregisters what it can
    assert!(unregister_server().is_ok());
    assert!(user().is_empty());
    assert_eq!(machine(), before);
}
