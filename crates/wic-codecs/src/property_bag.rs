//! The property bag an encoder hands out with a frame: the options of the format, with their defaults.

use std::sync::Mutex;

use wic_codecs_core::{OptionDescriptor, OptionSet, OptionValue};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, S_OK};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, IPropertyBag2_Impl, PROPBAG2};
use windows::Win32::System::Com::{CoTaskMemAlloc, IErrorLog};
use windows::Win32::System::Variant::VARIANT;
use windows_core::{HRESULT, IUnknown, PCWSTR, PWSTR, Ref, implement};

use crate::error::{ComResult, Failure, PROPERTY_NOT_SUPPORTED, PROPERTY_UNEXPECTED_TYPE, guard, lock};
use crate::variant::{from_variant, to_variant, vartype};

/// `PROPBAG2_TYPE_DATA`: the property is a plain value.
const PROPBAG2_TYPE_DATA: u32 = 1;

/// The options of one frame.
#[implement(IPropertyBag2)]
pub(crate) struct PropertyBag {
    schema: &'static [OptionDescriptor],
    /// The values written; `None` where the default stands.
    values: Mutex<Vec<Option<OptionValue>>>,
}

impl PropertyBag {
    /// Creates the bag of a schema, every option at its default.
    pub(crate) fn new(schema: &'static [OptionDescriptor]) -> Self {
        Self { schema, values: Mutex::new(vec![None; schema.len()]) }
    }

    fn index_of(&self, name: PCWSTR) -> Option<usize> {
        if name.is_null() {
            return None;
        }
        // SAFETY: a property name that is not null is a terminated string, by the contract of IPropertyBag2.
        let name = unsafe { name.to_string() }.ok()?;
        self.schema.iter().position(|descriptor| descriptor.name.eq_ignore_ascii_case(&name))
    }
}

/// Reads the options of a frame out of a property bag: ours, or any other the application passes.
///
/// Only the values that differ from the default count as set, so that an encoder can tell an option the
/// application chose from one it left alone.
pub(crate) fn read_options(bag: &IPropertyBag2, schema: &'static [OptionDescriptor]) -> ComResult<OptionSet> {
    let mut options = OptionSet::new(schema);
    for descriptor in schema {
        let mut name: Vec<u16> = descriptor.name.encode_utf16().chain([0]).collect();
        let property = PROPBAG2 { pstrName: PWSTR(name.as_mut_ptr()), ..Default::default() };
        let mut variant = VARIANT::default();
        let mut status = S_OK;
        // SAFETY: one property, one value and one status are passed, all valid for the call; the name outlives it.
        let result = unsafe { bag.Read(1, &property, None, &mut variant, &mut status) };
        if result.is_err() || status.is_err() {
            // A bag that does not know the option leaves it at its default
            continue;
        }
        let Some(value) = from_variant(&variant) else { continue };
        if value.coerce(descriptor.option_type()).as_ref() != Some(&descriptor.default.value()) {
            options.set(descriptor.name, &value)?;
        }
    }
    Ok(options)
}

impl IPropertyBag2_Impl for PropertyBag_Impl {
    fn Read(
        &self,
        cproperties: u32,
        ppropbag: *const PROPBAG2,
        _perrlog: Ref<IErrorLog>,
        pvarvalue: *mut VARIANT,
        phrerror: *mut HRESULT,
    ) -> windows_core::Result<()> {
        guard("IPropertyBag2::Read", || {
            if ppropbag.is_null() || pvarvalue.is_null() {
                return Err(E_POINTER.into());
            }
            let values = lock(&self.values)?;
            let mut all = true;
            for item in 0..cproperties as usize {
                // SAFETY: the caller passes `cproperties` properties, values and, unless null, statuses.
                let (property, slot) = unsafe { (&*ppropbag.add(item), pvarvalue.add(item)) };
                let status = match self.index_of(PCWSTR(property.pstrName.0)) {
                    Some(index) => {
                        let value =
                            values[index].clone().unwrap_or_else(|| self.schema[index].default.value());
                        // SAFETY: the slot is valid for writes; what it held is the caller's to have cleared.
                        unsafe { slot.write(to_variant(&value)) };
                        S_OK
                    }
                    None => {
                        all = false;
                        PROPERTY_NOT_SUPPORTED
                    }
                };
                if !phrerror.is_null() {
                    // SAFETY: see above.
                    unsafe { phrerror.add(item).write(status) };
                }
            }
            if all { Ok(()) } else { Err(E_FAIL.into()) }
        })
    }

    fn Write(
        &self,
        cproperties: u32,
        ppropbag: *const PROPBAG2,
        pvarvalue: *const VARIANT,
    ) -> windows_core::Result<()> {
        guard("IPropertyBag2::Write", || {
            if ppropbag.is_null() || pvarvalue.is_null() {
                return Err(E_POINTER.into());
            }
            let mut values = lock(&self.values)?;
            for item in 0..cproperties as usize {
                // SAFETY: the caller passes `cproperties` properties and values.
                let (property, variant) = unsafe { (&*ppropbag.add(item), &*pvarvalue.add(item)) };
                let index =
                    self.index_of(PCWSTR(property.pstrName.0)).ok_or(Failure::Com(PROPERTY_NOT_SUPPORTED))?;
                let value = from_variant(variant)
                    .and_then(|value| value.coerce(self.schema[index].option_type()))
                    .ok_or(Failure::Com(PROPERTY_UNEXPECTED_TYPE))?;
                values[index] = Some(value);
            }
            Ok(())
        })
    }

    fn CountProperties(&self) -> windows_core::Result<u32> {
        Ok(self.schema.len() as u32)
    }

    fn GetPropertyInfo(
        &self,
        iproperty: u32,
        cproperties: u32,
        ppropbag: *mut PROPBAG2,
        pcproperties: *mut u32,
    ) -> windows_core::Result<()> {
        guard("IPropertyBag2::GetPropertyInfo", || {
            if ppropbag.is_null() || pcproperties.is_null() {
                return Err(E_POINTER.into());
            }
            let first = iproperty as usize;
            if first > self.schema.len() {
                return Err(E_INVALIDARG.into());
            }
            let count = (cproperties as usize).min(self.schema.len() - first);
            for (item, descriptor) in self.schema[first..first + count].iter().enumerate() {
                let name: Vec<u16> = descriptor.name.encode_utf16().chain([0]).collect();
                // SAFETY: the allocation is checked and holds the units copied into it; the caller frees it
                // with CoTaskMemFree, as the contract of GetPropertyInfo says.
                let copy = unsafe {
                    let copy = CoTaskMemAlloc(name.len() * size_of::<u16>()).cast::<u16>();
                    if copy.is_null() {
                        return Err(E_OUTOFMEMORY.into());
                    }
                    copy.copy_from_nonoverlapping(name.as_ptr(), name.len());
                    copy
                };
                let info = PROPBAG2 {
                    dwType: PROPBAG2_TYPE_DATA,
                    vt: vartype(descriptor.option_type()),
                    pstrName: PWSTR(copy),
                    ..Default::default()
                };
                // SAFETY: the caller passes room for `cproperties` structures.
                unsafe { ppropbag.add(item).write(info) };
            }
            // SAFETY: checked above to be non-null.
            unsafe { pcproperties.write(count as u32) };
            Ok(())
        })
    }

    fn LoadObject(
        &self,
        _pstrname: &PCWSTR,
        _dwhint: u32,
        _punkobject: Ref<IUnknown>,
        _perrlog: Ref<IErrorLog>,
    ) -> windows_core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}
