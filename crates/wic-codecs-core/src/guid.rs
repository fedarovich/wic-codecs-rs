//! A GUID that needs no Windows headers.

use std::fmt;

/// A globally unique identifier, stored as the number its canonical text spells.
///
/// `Guid(0x19e4a5aa_5662_4fc5_a0c0_1758028e1057)` is `{19E4A5AA-5662-4FC5-A0C0-1758028E1057}`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct Guid(pub u128);

impl Guid {
    /// Returns the four fields of the Windows `GUID` structure.
    #[must_use]
    pub const fn fields(self) -> (u32, u16, u16, [u8; 8]) {
        let value = self.0;
        ((value >> 96) as u32, (value >> 80) as u16, (value >> 64) as u16, (value as u64).to_be_bytes())
    }

    /// Returns the sixteen bytes of the Windows `GUID` structure, as the registry stores them in binary values.
    #[must_use]
    pub const fn to_le_struct_bytes(self) -> [u8; 16] {
        let (data1, data2, data3, data4) = self.fields();
        let a = data1.to_le_bytes();
        let b = data2.to_le_bytes();
        let c = data3.to_le_bytes();
        [
            a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], data4[0], data4[1], data4[2], data4[3], data4[4],
            data4[5], data4[6], data4[7],
        ]
    }
}

/// Formats the GUID the way the registry names classes: in braces, upper case.
impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (data1, data2, data3, data4) = self.fields();
        write!(
            f,
            "{{{data1:08X}-{data2:04X}-{data3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            data4[0], data4[1], data4[2], data4[3], data4[4], data4[5], data4[6], data4[7]
        )
    }
}

impl fmt::Debug for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_matches_the_registry_form() {
        let guid = Guid(0x19e4a5aa_5662_4fc5_a0c0_1758028e1057);
        assert_eq!(guid.to_string(), "{19E4A5AA-5662-4FC5-A0C0-1758028E1057}");
    }

    #[test]
    fn fields_follow_the_guid_structure() {
        let guid = Guid(0x19e4a5aa_5662_4fc5_a0c0_1758028e1057);
        assert_eq!(
            guid.fields(),
            (0x19e4a5aa, 0x5662, 0x4fc5, [0xa0, 0xc0, 0x17, 0x58, 0x02, 0x8e, 0x10, 0x57])
        );
        assert_eq!(&guid.to_le_struct_bytes()[..4], &[0xaa, 0xa5, 0xe4, 0x19]);
    }
}
