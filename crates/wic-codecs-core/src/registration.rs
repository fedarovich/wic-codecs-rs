//! The registry content that makes WIC find the codecs.
//!
//! Self-registration (`DllRegisterServer`) and the generator of the installer both take the keys and values from
//! here, so the two cannot drift apart. All keys are relative to `Software\Classes` of `HKEY_LOCAL_MACHINE` or
//! `HKEY_CURRENT_USER`.

use crate::Guid;
use crate::formats::{self, Format};

/// The class of the Windows photo thumbnail provider, which renders thumbnails through WIC.
pub const PHOTO_THUMBNAIL_PROVIDER: &str = "{C7657C4A-9F68-40fa-A4DF-96BC08EB3551}";

/// The shell extension slot of a thumbnail provider.
pub const THUMBNAIL_PROVIDER_SLOT: &str = "{e357fccd-a995-4576-b01f-234630154e96}";

/// The name of the value that marks a thumbnail provider key written by this product.
pub const SHELL_OWNER_VALUE: &str = "WicCodecsRs";

/// The data of a registry value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RegistryData {
    /// The key is created; no value is written.
    KeyOnly,
    /// `REG_SZ`.
    String(String),
    /// `REG_DWORD`.
    DWord(u32),
    /// `REG_BINARY`.
    Binary(Vec<u8>),
}

/// One registry value of the registration of a codec.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegistryEntry {
    /// The key, relative to `Software\Classes`.
    pub key: String,
    /// The name of the value; `None` for the default value of the key.
    pub name: Option<&'static str>,
    /// The data.
    pub data: RegistryData,
}

impl RegistryEntry {
    fn string(key: &str, name: Option<&'static str>, value: impl Into<String>) -> Self {
        Self { key: key.to_owned(), name, data: RegistryData::String(value.into()) }
    }

    fn dword(key: &str, name: &'static str, value: u32) -> Self {
        Self { key: key.to_owned(), name: Some(name), data: RegistryData::DWord(value) }
    }
}

/// Returns the registry values of the decoder of a format.
///
/// `module_path` is the path of the DLL applications load.
#[must_use]
pub fn decoder_entries(format: &Format, module_path: &str) -> Vec<RegistryEntry> {
    let clsid = format.decoder_clsid();
    let name = format!("{} Decoder ({})", format.display_name, formats::PRODUCT);
    let mut entries = Vec::new();
    add_codec(&mut entries, format, clsid, &name, module_path, formats::CATID_WIC_BITMAP_DECODERS);
    for pixel_format in format.decoder_formats {
        entries.push(RegistryEntry {
            key: format!(r"CLSID\{clsid}\Formats\{}", pixel_format.guid()),
            name: None,
            data: RegistryData::KeyOnly,
        });
    }
    for (index, pattern) in format.patterns.iter().enumerate() {
        let key = format!(r"CLSID\{clsid}\Patterns\{index}");
        entries.push(RegistryEntry::dword(&key, "Position", pattern.position));
        entries.push(RegistryEntry::dword(&key, "Length", pattern.bytes.len() as u32));
        entries.push(RegistryEntry {
            key: key.clone(),
            name: Some("Pattern"),
            data: RegistryData::Binary(pattern.bytes.to_vec()),
        });
        entries.push(RegistryEntry {
            key,
            name: Some("Mask"),
            data: RegistryData::Binary(pattern.mask.to_vec()),
        });
    }
    entries
}

/// Returns the registry values of the encoder of a format.
///
/// `module_path` is the path of the DLL applications load.
#[must_use]
pub fn encoder_entries(format: &Format, module_path: &str) -> Vec<RegistryEntry> {
    let clsid = format.encoder_clsid();
    let name = format!("{} Encoder ({})", format.display_name, formats::PRODUCT);
    let mut entries = Vec::new();
    add_codec(&mut entries, format, clsid, &name, module_path, formats::CATID_WIC_BITMAP_ENCODERS);
    for pixel_format in format.encoder_formats {
        entries.push(RegistryEntry {
            key: format!(r"CLSID\{clsid}\Formats\{}", pixel_format.guid()),
            name: None,
            data: RegistryData::KeyOnly,
        });
    }
    entries
}

/// Returns the keys under which Explorer looks for the thumbnail provider of the files of a format. Their default
/// value is [`PHOTO_THUMBNAIL_PROVIDER`].
///
/// Windows, or another application, may already own such a key. A registration only writes a key that does not
/// exist, marks it with the value [`SHELL_OWNER_VALUE`], and only ever removes keys that carry the mark. Formats
/// Windows has a codec for take no part: Windows shows their thumbnails already.
#[must_use]
pub fn shell_handler_keys(format: &Format) -> Vec<String> {
    if format.inbox {
        return Vec::new();
    }
    let mut keys = Vec::new();
    for extension in format.extensions {
        keys.push(format!(r"{extension}\ShellEx\{THUMBNAIL_PROVIDER_SLOT}"));
        keys.push(format!(r"SystemFileAssociations\{extension}\ShellEx\{THUMBNAIL_PROVIDER_SLOT}"));
    }
    keys
}

/// Returns the keys the registration of the codecs of a format owns entirely; unregistering deletes them.
#[must_use]
pub fn owned_keys(format: &Format) -> [String; 4] {
    [
        format!(r"CLSID\{}", format.decoder_clsid()),
        format!(r"CLSID\{}", format.encoder_clsid()),
        format!(r"CLSID\{}\Instance\{}", formats::CATID_WIC_BITMAP_DECODERS, format.decoder_clsid()),
        format!(r"CLSID\{}\Instance\{}", formats::CATID_WIC_BITMAP_ENCODERS, format.encoder_clsid()),
    ]
}

fn add_codec(
    entries: &mut Vec<RegistryEntry>,
    format: &Format,
    clsid: Guid,
    friendly_name: &str,
    module_path: &str,
    category: Guid,
) {
    let key = format!(r"CLSID\{clsid}");
    let version = format!("{}.0", formats::VERSION);
    entries.push(RegistryEntry::string(&key, None, friendly_name));
    entries.push(RegistryEntry::string(&key, Some("Author"), formats::AUTHOR));
    entries.push(RegistryEntry::string(&key, Some("Description"), friendly_name));
    entries.push(RegistryEntry::string(&key, Some("FriendlyName"), friendly_name));
    entries.push(RegistryEntry::string(&key, Some("ContainerFormat"), format.container_format().to_string()));
    // WIC reads the vendor from the value "Vendor"; IWICComponentInfo::GetVendorGUID only names the method
    entries.push(RegistryEntry::string(&key, Some("Vendor"), formats::VENDOR.to_string()));
    entries.push(RegistryEntry::string(&key, Some("FileExtensions"), format.extensions.join(",")));
    entries.push(RegistryEntry::string(&key, Some("MimeTypes"), format.mime_types.join(",")));
    entries.push(RegistryEntry::string(&key, Some("Version"), version.clone()));
    entries.push(RegistryEntry::string(&key, Some("SpecVersion"), version.clone()));
    entries.push(RegistryEntry::string(&key, Some("ColorManagementVersion"), version));
    entries.push(RegistryEntry::dword(&key, "SupportAnimation", u32::from(format.animation)));
    entries.push(RegistryEntry::dword(&key, "SupportChromakey", u32::from(format.supports_alpha())));
    entries.push(RegistryEntry::dword(&key, "SupportLossless", u32::from(format.lossless)));
    entries.push(RegistryEntry::dword(&key, "SupportMultiframe", u32::from(format.animation)));

    let server = format!(r"{key}\InprocServer32");
    entries.push(RegistryEntry::string(&server, None, module_path));
    entries.push(RegistryEntry::string(&server, Some("ThreadingModel"), "Both"));

    let instance = format!(r"CLSID\{category}\Instance\{clsid}");
    entries.push(RegistryEntry::string(&instance, Some("CLSID"), clsid.to_string()));
    entries.push(RegistryEntry::string(&instance, Some("FriendlyName"), friendly_name));
}

/// Selects the formats to register from a selection string: a list of format keys separated by `;` or `,`,
/// `all`, or nothing for the formats Windows has no codec of its own for.
///
/// # Errors
///
/// The key that names no format of this build.
pub fn select_formats(selection: Option<&str>, heic: bool) -> Result<Vec<&'static Format>, String> {
    let selection = selection.map(str::trim).filter(|selection| !selection.is_empty());
    let Some(selection) = selection else {
        return Ok(formats::available(heic).filter(|format| !format.inbox).collect());
    };
    if selection.eq_ignore_ascii_case("all") {
        return Ok(formats::available(heic).collect());
    }
    let mut selected: Vec<&'static Format> = Vec::new();
    for key in selection.split([';', ',']).map(str::trim).filter(|key| !key.is_empty()) {
        let format = formats::find(key)
            .filter(|format| heic || !format.requires_heic)
            .ok_or_else(|| key.to_owned())?;
        if !selected.iter().any(|other| other.id == format.id) {
            selected.push(format);
        }
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::FormatId;

    const PATH: &str = r"C:\Codecs\WicCodecsRs.dll";

    fn find<'a>(entries: &'a [RegistryEntry], key_suffix: &str, name: Option<&str>) -> &'a RegistryData {
        &entries
            .iter()
            .find(|entry| entry.key.ends_with(key_suffix) && entry.name == name)
            .unwrap_or_else(|| panic!("no entry {key_suffix} / {name:?}"))
            .data
    }

    #[test]
    fn decoder_registration_has_what_wic_reads() {
        let format = formats::get(FormatId::WebP);
        let entries = decoder_entries(format, PATH);
        let clsid = format.decoder_clsid().to_string();
        assert_eq!(
            find(&entries, &clsid, Some("ContainerFormat")),
            &RegistryData::String(format.container_format().to_string())
        );
        assert_eq!(find(&entries, &clsid, Some("FileExtensions")), &RegistryData::String(".webp".into()));
        assert_eq!(find(&entries, &clsid, Some("SupportAnimation")), &RegistryData::DWord(1));
        assert_eq!(find(&entries, r"\InprocServer32", None), &RegistryData::String(PATH.into()));
        assert_eq!(
            find(&entries, r"\InprocServer32", Some("ThreadingModel")),
            &RegistryData::String("Both".into())
        );
        assert_eq!(find(&entries, r"\Patterns\0", Some("Length")), &RegistryData::DWord(12));
        let instance = format!(r"CLSID\{}\Instance\{clsid}", formats::CATID_WIC_BITMAP_DECODERS);
        assert_eq!(find(&entries, &instance, Some("CLSID")), &RegistryData::String(clsid.clone()));
        let formats_keys = entries.iter().filter(|entry| entry.key.contains(r"\Formats\")).count();
        assert_eq!(formats_keys, format.decoder_formats.len());
    }

    #[test]
    fn encoder_registration_has_no_patterns() {
        let format = formats::get(FormatId::Jpeg);
        let entries = encoder_entries(format, PATH);
        assert!(entries.iter().all(|entry| !entry.key.contains("Patterns")));
        assert!(
            entries.iter().any(|entry| entry.key.contains(&formats::CATID_WIC_BITMAP_ENCODERS.to_string()))
        );
    }

    #[test]
    fn every_entry_lies_under_an_owned_key() {
        for format in formats::all() {
            let owned = owned_keys(format);
            for entry in decoder_entries(format, PATH).iter().chain(&encoder_entries(format, PATH)) {
                assert!(owned.iter().any(|key| entry.key.starts_with(key.as_str())), "{}", entry.key);
            }
        }
    }

    #[test]
    fn shell_keys_only_for_formats_windows_lacks() {
        assert!(shell_handler_keys(formats::get(FormatId::Jpeg)).is_empty());
        let keys = shell_handler_keys(formats::get(FormatId::JpegXl));
        assert_eq!(keys.len(), 2);
        assert!(keys[0].starts_with(r".jxl\ShellEx\"));
    }

    #[test]
    fn format_selection() {
        let default: Vec<_> = select_formats(None, true).unwrap().iter().map(|format| format.key).collect();
        assert_eq!(default, ["WebP", "JpegXl", "Jpeg2000", "Avif", "Heic"]);
        assert_eq!(select_formats(Some("  "), false).unwrap().len(), 4);
        assert_eq!(select_formats(Some("ALL"), false).unwrap().len(), 6);
        let some: Vec<_> =
            select_formats(Some("jpeg; Avif,jpeg"), true).unwrap().iter().map(|f| f.key).collect();
        assert_eq!(some, ["Jpeg", "Avif"]);
        assert_eq!(select_formats(Some("Heic"), false).unwrap_err(), "Heic");
        assert_eq!(select_formats(Some("Png"), true).unwrap_err(), "Png");
    }
}
