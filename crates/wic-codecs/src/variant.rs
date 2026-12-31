//! Option values as `VARIANT`s.

use wic_codecs_core::{OptionType, OptionValue};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_BOOL, VT_BSTR, VT_I1, VT_I2, VT_I4, VT_I8, VT_INT, VT_R4, VT_R8, VT_UI1, VT_UI2,
    VT_UI4, VT_UI8, VT_UINT,
};
use windows_core::BSTR;

/// Returns the `VARTYPE` of an option type.
pub(crate) fn vartype(option_type: OptionType) -> VARENUM {
    match option_type {
        OptionType::Bool => VT_BOOL,
        OptionType::U8 => VT_UI1,
        OptionType::I32 => VT_I4,
        OptionType::U32 => VT_UI4,
        OptionType::F32 => VT_R4,
        OptionType::Str => VT_BSTR,
    }
}

/// Makes the `VARIANT` of a value.
pub(crate) fn to_variant(value: &OptionValue) -> VARIANT {
    match value {
        OptionValue::Bool(value) => VARIANT::from(*value),
        OptionValue::U8(value) => VARIANT::from(*value),
        OptionValue::I32(value) => VARIANT::from(*value),
        OptionValue::U32(value) => VARIANT::from(*value),
        OptionValue::F32(value) => VARIANT::from(*value),
        OptionValue::Str(value) => VARIANT::from(BSTR::from(value.as_str())),
    }
}

/// Reads the value of a `VARIANT`; `None` for the types no option takes (empty, arrays, objects).
///
/// Applications are loose about the type they write, so every scalar is read here and the property bag coerces
/// it to the type of the option.
pub(crate) fn from_variant(variant: &VARIANT) -> Option<OptionValue> {
    // SAFETY: the discriminant of the union is read first, and then only the member it names.
    unsafe {
        let inner = &variant.Anonymous.Anonymous;
        let value = &inner.Anonymous;
        let integer = |number: i64| {
            i32::try_from(number)
                .map(OptionValue::I32)
                .or_else(|_| u32::try_from(number).map(OptionValue::U32))
                .ok()
        };
        match inner.vt {
            VT_BOOL => Some(OptionValue::Bool(value.boolVal.0 != 0)),
            VT_UI1 => Some(OptionValue::U8(value.bVal)),
            VT_I1 => integer(i64::from(value.cVal)),
            VT_I2 => integer(i64::from(value.iVal)),
            VT_UI2 => integer(i64::from(value.uiVal)),
            VT_I4 | VT_INT => Some(OptionValue::I32(value.lVal)),
            VT_UI4 | VT_UINT => Some(OptionValue::U32(value.ulVal)),
            VT_I8 => integer(value.llVal),
            VT_UI8 => u32::try_from(value.ullVal).map(OptionValue::U32).ok(),
            VT_R4 => Some(OptionValue::F32(value.fltVal)),
            VT_R8 => Some(OptionValue::F32(value.dblVal as f32)),
            VT_BSTR => Some(OptionValue::Str(String::from_utf16_lossy(&value.bstrVal))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_round_trip() {
        for value in [
            OptionValue::Bool(true),
            OptionValue::U8(7),
            OptionValue::I32(-5),
            OptionValue::U32(4_000_000_000),
            OptionValue::F32(0.75),
            OptionValue::Str("a=b;c=d".into()),
        ] {
            let variant = to_variant(&value);
            assert_eq!(variant.vt(), vartype(value.option_type()));
            assert_eq!(from_variant(&variant), Some(value));
        }
    }

    #[test]
    fn other_scalars_are_read() {
        assert_eq!(from_variant(&VARIANT::from(0.5f64)), Some(OptionValue::F32(0.5)));
        assert_eq!(from_variant(&VARIANT::from(3i16)), Some(OptionValue::I32(3)));
        assert_eq!(from_variant(&VARIANT::from(3u64)), Some(OptionValue::U32(3)));
        assert_eq!(from_variant(&VARIANT::default()), None);
    }
}
