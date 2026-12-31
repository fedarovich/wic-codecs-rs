//! The class factory of the codecs.

use wic_codecs_core::formats::Format;
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER};
use windows::Win32::Graphics::Imaging::{IWICBitmapDecoder, IWICBitmapEncoder};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows_core::{BOOL, ComObject, GUID, IUnknown, Interface, Ref, implement};

use crate::decoder::BitmapDecoder;
use crate::encoder::BitmapEncoder;
use crate::error::guard;

/// What a class of the DLL creates.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// The decoder of a format.
    Decoder,
    /// The encoder of a format.
    Encoder,
}

/// Creates the decoder or the encoder of one format.
#[implement(IClassFactory)]
pub(crate) struct ClassFactory {
    format: &'static Format,
    kind: Kind,
}

impl ClassFactory {
    /// Creates the factory of a class.
    pub(crate) fn new(format: &'static Format, kind: Kind) -> Self {
        Self { format, kind }
    }
}

impl IClassFactory_Impl for ClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> windows_core::Result<()> {
        guard("IClassFactory::CreateInstance", || {
            if riid.is_null() || ppvobject.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: checked to be non-null; valid for the write by the contract of the method.
            unsafe { ppvobject.write(core::ptr::null_mut()) };
            if punkouter.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let object: IUnknown = match self.kind {
                Kind::Decoder => ComObject::new(BitmapDecoder::new(self.format))
                    .into_interface::<IWICBitmapDecoder>()
                    .into(),
                Kind::Encoder => ComObject::new(BitmapEncoder::new(self.format))
                    .into_interface::<IWICBitmapEncoder>()
                    .into(),
            };
            // SAFETY: both pointers were checked and are valid by the contract of the method.
            unsafe { object.query(riid, ppvobject) }.ok()?;
            Ok(())
        })
    }

    fn LockServer(&self, _flock: BOOL) -> windows_core::Result<()> {
        // The DLL never unloads, so there is nothing to lock
        Ok(())
    }
}
