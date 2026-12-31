//! Encoder options: what a property bag exposes, and the values an application wrote into it.

use crate::{Error, Result};

/// The type of an encoder option, which is the `VARTYPE` of its property.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum OptionType {
    /// `VT_BOOL`.
    Bool,
    /// `VT_UI1`.
    U8,
    /// `VT_I4`.
    I32,
    /// `VT_UI4`.
    U32,
    /// `VT_R4`.
    F32,
    /// `VT_BSTR`.
    Str,
}

impl OptionType {
    /// Returns the name of the `VARTYPE`.
    #[must_use]
    pub const fn vartype_name(self) -> &'static str {
        match self {
            OptionType::Bool => "VT_BOOL",
            OptionType::U8 => "VT_UI1",
            OptionType::I32 => "VT_I4",
            OptionType::U32 => "VT_UI4",
            OptionType::F32 => "VT_R4",
            OptionType::Str => "VT_BSTR",
        }
    }
}

/// The default of an encoder option.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum OptionDefault {
    /// A `VT_BOOL` default.
    Bool(bool),
    /// A `VT_UI1` default.
    U8(u8),
    /// A `VT_I4` default.
    I32(i32),
    /// A `VT_UI4` default.
    U32(u32),
    /// A `VT_R4` default.
    F32(f32),
    /// A `VT_BSTR` default.
    Str(&'static str),
}

impl OptionDefault {
    /// Returns the type of the option.
    #[must_use]
    pub const fn option_type(self) -> OptionType {
        match self {
            OptionDefault::Bool(_) => OptionType::Bool,
            OptionDefault::U8(_) => OptionType::U8,
            OptionDefault::I32(_) => OptionType::I32,
            OptionDefault::U32(_) => OptionType::U32,
            OptionDefault::F32(_) => OptionType::F32,
            OptionDefault::Str(_) => OptionType::Str,
        }
    }

    /// Returns the default as a value.
    #[must_use]
    pub fn value(self) -> OptionValue {
        match self {
            OptionDefault::Bool(value) => OptionValue::Bool(value),
            OptionDefault::U8(value) => OptionValue::U8(value),
            OptionDefault::I32(value) => OptionValue::I32(value),
            OptionDefault::U32(value) => OptionValue::U32(value),
            OptionDefault::F32(value) => OptionValue::F32(value),
            OptionDefault::Str(value) => OptionValue::Str(value.to_owned()),
        }
    }
}

/// The value of an encoder option.
#[derive(Clone, Debug, PartialEq)]
pub enum OptionValue {
    /// A `VT_BOOL`.
    Bool(bool),
    /// A `VT_UI1`.
    U8(u8),
    /// A `VT_I4`.
    I32(i32),
    /// A `VT_UI4`.
    U32(u32),
    /// A `VT_R4`.
    F32(f32),
    /// A `VT_BSTR`.
    Str(String),
}

impl OptionValue {
    /// Returns the type of the value.
    #[must_use]
    pub const fn option_type(&self) -> OptionType {
        match self {
            OptionValue::Bool(_) => OptionType::Bool,
            OptionValue::U8(_) => OptionType::U8,
            OptionValue::I32(_) => OptionType::I32,
            OptionValue::U32(_) => OptionType::U32,
            OptionValue::F32(_) => OptionType::F32,
            OptionValue::Str(_) => OptionType::Str,
        }
    }

    /// Converts the value to another option type where that loses nothing an application would expect to keep.
    ///
    /// Applications are loose about the `VARTYPE` they write: a quality as `VT_R8`, a flag as `VT_I4`. The property
    /// bag coerces to the declared type instead of refusing.
    #[must_use]
    pub fn coerce(&self, target: OptionType) -> Option<OptionValue> {
        if self.option_type() == target {
            return Some(self.clone());
        }
        let number = match self {
            OptionValue::Bool(value) => f64::from(u8::from(*value)),
            OptionValue::U8(value) => f64::from(*value),
            OptionValue::I32(value) => f64::from(*value),
            OptionValue::U32(value) => f64::from(*value),
            OptionValue::F32(value) => f64::from(*value),
            OptionValue::Str(text) => {
                return match target {
                    OptionType::Bool => match text.trim().to_ascii_lowercase().as_str() {
                        "true" | "1" | "yes" => Some(OptionValue::Bool(true)),
                        "false" | "0" | "no" => Some(OptionValue::Bool(false)),
                        _ => None,
                    },
                    _ => text.trim().parse::<f64>().ok().and_then(|number| from_number(number, target)),
                };
            }
        };
        from_number(number, target)
    }
}

fn from_number(number: f64, target: OptionType) -> Option<OptionValue> {
    if !number.is_finite() {
        return None;
    }
    let whole = number.fract() == 0.0;
    match target {
        OptionType::Bool => Some(OptionValue::Bool(number != 0.0)),
        OptionType::U8 => (whole && (0.0..=255.0).contains(&number)).then(|| OptionValue::U8(number as u8)),
        OptionType::I32 => (whole && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number))
            .then(|| OptionValue::I32(number as i32)),
        OptionType::U32 => {
            (whole && (0.0..=f64::from(u32::MAX)).contains(&number)).then(|| OptionValue::U32(number as u32))
        }
        OptionType::F32 => Some(OptionValue::F32(number as f32)),
        OptionType::Str => Some(OptionValue::Str(number.to_string())),
    }
}

/// One option of an encoder: a property of the bag `IWICBitmapEncoder::CreateNewFrame` returns.
#[derive(Copy, Clone, Debug)]
pub struct OptionDescriptor {
    /// The name of the property.
    pub name: &'static str,
    /// The default, which also gives the type.
    pub default: OptionDefault,
    /// What the option does, for the documentation. Enumerations list their values here.
    pub doc: &'static str,
}

impl OptionDescriptor {
    /// Declares a `VT_BOOL` option.
    #[must_use]
    pub const fn bool(name: &'static str, default: bool, doc: &'static str) -> Self {
        Self { name, default: OptionDefault::Bool(default), doc }
    }

    /// Declares a `VT_UI1` option.
    #[must_use]
    pub const fn u8(name: &'static str, default: u8, doc: &'static str) -> Self {
        Self { name, default: OptionDefault::U8(default), doc }
    }

    /// Declares a `VT_I4` option.
    #[must_use]
    pub const fn i32(name: &'static str, default: i32, doc: &'static str) -> Self {
        Self { name, default: OptionDefault::I32(default), doc }
    }

    /// Declares a `VT_UI4` option.
    #[must_use]
    pub const fn u32(name: &'static str, default: u32, doc: &'static str) -> Self {
        Self { name, default: OptionDefault::U32(default), doc }
    }

    /// Declares a `VT_R4` option.
    #[must_use]
    pub const fn f32(name: &'static str, default: f32, doc: &'static str) -> Self {
        Self { name, default: OptionDefault::F32(default), doc }
    }

    /// Declares a `VT_BSTR` option.
    #[must_use]
    pub const fn str(name: &'static str, default: &'static str, doc: &'static str) -> Self {
        Self { name, default: OptionDefault::Str(default), doc }
    }

    /// Returns the type of the option.
    #[must_use]
    pub const fn option_type(&self) -> OptionType {
        self.default.option_type()
    }
}

/// The options of one frame: the schema of the encoder and the values written so far.
///
/// A value that was never written reads as the default of its descriptor; [`OptionSet::is_set`] tells the two
/// apart, for options whose default depends on other options.
#[derive(Clone, Debug)]
pub struct OptionSet {
    schema: &'static [OptionDescriptor],
    values: Vec<Option<OptionValue>>,
}

impl OptionSet {
    /// Creates the options of a schema, every one at its default.
    #[must_use]
    pub fn new(schema: &'static [OptionDescriptor]) -> Self {
        Self { schema, values: vec![None; schema.len()] }
    }

    /// Returns the schema.
    #[must_use]
    pub fn schema(&self) -> &'static [OptionDescriptor] {
        self.schema
    }

    /// Finds an option by name; property names are compared without regard to case, as property bags do.
    #[must_use]
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.schema.iter().position(|descriptor| descriptor.name.eq_ignore_ascii_case(name))
    }

    /// Writes a value, coercing it to the type of the option.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when no option has the name or the value cannot become the type of the option.
    pub fn set(&mut self, name: &str, value: &OptionValue) -> Result<()> {
        let index = self
            .index_of(name)
            .ok_or_else(|| Error::invalid_argument(format!("there is no option {name}")))?;
        let descriptor = &self.schema[index];
        let coerced = value.coerce(descriptor.option_type()).ok_or_else(|| Error::InvalidOption {
            name: descriptor.name,
            message: format!("{value:?} is not a {}", descriptor.option_type().vartype_name()),
        })?;
        self.values[index] = Some(coerced);
        Ok(())
    }

    /// Returns the value of an option: the one written, or the default.
    ///
    /// # Panics
    ///
    /// When the schema has no option of that name: a codec only asks for options it declared.
    #[must_use]
    pub fn get(&self, name: &str) -> OptionValue {
        let index = self.index_of(name).unwrap_or_else(|| panic!("the schema has no option {name}"));
        self.values[index].clone().unwrap_or_else(|| self.schema[index].default.value())
    }

    /// Returns whether a value was written for the option.
    #[must_use]
    pub fn is_set(&self, name: &str) -> bool {
        self.index_of(name).is_some_and(|index| self.values[index].is_some())
    }

    /// Returns a `VT_BOOL` option.
    #[must_use]
    pub fn bool(&self, name: &str) -> bool {
        match self.get(name) {
            OptionValue::Bool(value) => value,
            other => panic!("option {name} is {other:?}, not a VT_BOOL"),
        }
    }

    /// Returns a `VT_UI1` option.
    #[must_use]
    pub fn u8(&self, name: &str) -> u8 {
        match self.get(name) {
            OptionValue::U8(value) => value,
            other => panic!("option {name} is {other:?}, not a VT_UI1"),
        }
    }

    /// Returns a `VT_I4` option.
    #[must_use]
    pub fn i32(&self, name: &str) -> i32 {
        match self.get(name) {
            OptionValue::I32(value) => value,
            other => panic!("option {name} is {other:?}, not a VT_I4"),
        }
    }

    /// Returns a `VT_UI4` option.
    #[must_use]
    pub fn u32(&self, name: &str) -> u32 {
        match self.get(name) {
            OptionValue::U32(value) => value,
            other => panic!("option {name} is {other:?}, not a VT_UI4"),
        }
    }

    /// Returns a `VT_R4` option.
    #[must_use]
    pub fn f32(&self, name: &str) -> f32 {
        match self.get(name) {
            OptionValue::F32(value) => value,
            other => panic!("option {name} is {other:?}, not a VT_R4"),
        }
    }

    /// Returns a `VT_BSTR` option.
    #[must_use]
    pub fn string(&self, name: &str) -> String {
        match self.get(name) {
            OptionValue::Str(value) => value,
            other => panic!("option {name} is {other:?}, not a VT_BSTR"),
        }
    }

    /// Returns a `VT_I4` option after checking that it lies in a range.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidOption`] when the value lies outside `min..=max`.
    pub fn i32_in(&self, name: &'static str, min: i32, max: i32) -> Result<i32> {
        let value = self.i32(name);
        if (min..=max).contains(&value) {
            Ok(value)
        } else {
            Err(Error::InvalidOption { name, message: format!("{value} is not between {min} and {max}") })
        }
    }

    /// Returns a `VT_UI1` option after checking that it does not exceed a maximum.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidOption`] when the value is larger than `max`.
    pub fn u8_max(&self, name: &'static str, max: u8) -> Result<u8> {
        let value = self.u8(name);
        if value <= max {
            Ok(value)
        } else {
            Err(Error::InvalidOption { name, message: format!("{value} is larger than {max}") })
        }
    }

    /// Returns a `VT_R4` option after checking that it lies in a range.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidOption`] when the value is not a number in `min..=max`.
    pub fn f32_in(&self, name: &'static str, min: f32, max: f32) -> Result<f32> {
        let value = self.f32(name);
        if value >= min && value <= max {
            Ok(value)
        } else {
            Err(Error::InvalidOption { name, message: format!("{value} is not between {min} and {max}") })
        }
    }

    /// Parses a `VT_BSTR` option of the form `key=value;key=value` into its pairs.
    ///
    /// This is how the settings of a library that are only known by name reach it.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidOption`] when an entry has no `=`.
    pub fn key_values(&self, name: &'static str) -> Result<Vec<(String, String)>> {
        let text = self.string(name);
        let mut pairs = Vec::new();
        for entry in text.split(';').map(str::trim).filter(|entry| !entry.is_empty()) {
            let (key, value) = entry.split_once('=').ok_or_else(|| Error::InvalidOption {
                name,
                message: format!("\"{entry}\" is not of the form key=value"),
            })?;
            pairs.push((key.trim().to_owned(), value.trim().to_owned()));
        }
        Ok(pairs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SCHEMA: &[OptionDescriptor] = &[
        OptionDescriptor::f32("ImageQuality", 0.9, "Quality."),
        OptionDescriptor::bool("Lossless", false, "Lossless."),
        OptionDescriptor::u8("Method", 4, "Method."),
        OptionDescriptor::i32("Threads", 0, "Threads."),
        OptionDescriptor::str("Extra", "", "Extra."),
    ];

    #[test]
    fn unset_options_read_as_their_defaults() {
        let options = OptionSet::new(SCHEMA);
        assert_eq!(options.f32("ImageQuality"), 0.9);
        assert!(!options.bool("Lossless"));
        assert!(!options.is_set("Lossless"));
        assert_eq!(options.string("Extra"), "");
    }

    #[test]
    fn values_are_coerced_to_the_declared_type() {
        let mut options = OptionSet::new(SCHEMA);
        options.set("imagequality", &OptionValue::I32(1)).unwrap();
        options.set("Lossless", &OptionValue::I32(7)).unwrap();
        options.set("Method", &OptionValue::U32(6)).unwrap();
        options.set("Threads", &OptionValue::Str(" 3 ".into())).unwrap();
        assert_eq!(options.f32("ImageQuality"), 1.0);
        assert!(options.bool("Lossless"));
        assert!(options.is_set("Lossless"));
        assert_eq!(options.u8("Method"), 6);
        assert_eq!(options.i32("Threads"), 3);
    }

    #[test]
    fn values_that_do_not_fit_are_refused() {
        let mut options = OptionSet::new(SCHEMA);
        assert!(options.set("Method", &OptionValue::I32(300)).is_err());
        assert!(options.set("Method", &OptionValue::F32(1.5)).is_err());
        assert!(options.set("Threads", &OptionValue::Str("many".into())).is_err());
        assert!(options.set("NoSuchOption", &OptionValue::Bool(true)).is_err());
    }

    #[test]
    fn ranges_are_checked() {
        let mut options = OptionSet::new(SCHEMA);
        options.set("Threads", &OptionValue::I32(99)).unwrap();
        assert!(options.i32_in("Threads", 0, 64).is_err());
        assert_eq!(options.i32_in("Threads", 0, 128).unwrap(), 99);
        assert!(options.f32_in("ImageQuality", 0.0, 0.5).is_err());
        assert!(options.u8_max("Method", 3).is_err());
    }

    #[test]
    fn key_value_lists_are_parsed() {
        let mut options = OptionSet::new(SCHEMA);
        options.set("Extra", &OptionValue::Str("a=1; b = two ;".into())).unwrap();
        assert_eq!(
            options.key_values("Extra").unwrap(),
            vec![("a".to_owned(), "1".to_owned()), ("b".to_owned(), "two".to_owned())]
        );
        options.set("Extra", &OptionValue::Str("novalue".into())).unwrap();
        assert!(options.key_values("Extra").is_err());
    }
}
