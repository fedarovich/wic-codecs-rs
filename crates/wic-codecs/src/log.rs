//! Logging through Event Tracing for Windows.
//!
//! The provider is `WicCodecsRs`, `{5752FF00-C462-495D-95EB-C7EB4D4158AB}`. Nothing is formatted or sent while
//! no session listens. To watch the events:
//!
//! ```text
//! tracelog -start wic -guid #5752FF00-C462-495D-95EB-C7EB4D4158AB -f wic.etl
//! tracelog -stop wic
//! ```

use std::sync::Once;

use tracelogging as tlg;

tlg::define_provider!(PROVIDER, "WicCodecsRs", id("5752FF00-C462-495D-95EB-C7EB4D4158AB"));

static REGISTER: Once = Once::new();

/// Registers the provider on the first call.
pub(crate) fn init() {
    REGISTER.call_once(|| {
        // SAFETY: the provider is never unregistered, which is sound because the DLL is never unloaded:
        // `DllCanUnloadNow` always answers `S_FALSE`.
        unsafe { PROVIDER.register() };
    });
}

/// A codec object was created.
pub(crate) fn created(format: &str, kind: &str) {
    tlg::write_event!(PROVIDER, "CodecCreated", level(Verbose), str8("Format", format), str8("Kind", kind));
}

/// A decoder was asked what it can do with a stream.
pub(crate) fn capability(format: &str, capability: u32) {
    tlg::write_event!(
        PROVIDER,
        "CapabilityQueried",
        level(Verbose),
        str8("Format", format),
        u32("Capability", &capability)
    );
}

/// A file was opened for decoding.
pub(crate) fn opened(format: &str, frames: u32) {
    tlg::write_event!(
        PROVIDER,
        "FileOpened",
        level(Informational),
        str8("Format", format),
        u32("Frames", &frames)
    );
}

/// Pixels of a frame were decoded.
pub(crate) fn decoded(
    format: &str,
    frame: u32,
    width: u32,
    height: u32,
    pixel_format: &str,
    microseconds: u64,
) {
    tlg::write_event!(
        PROVIDER,
        "FrameDecoded",
        level(Informational),
        str8("Format", format),
        u32("Frame", &frame),
        u32("Width", &width),
        u32("Height", &height),
        str8("PixelFormat", pixel_format),
        u64("Microseconds", &microseconds)
    );
}

/// A frame was encoded.
pub(crate) fn encoded(
    format: &str,
    frame: u32,
    width: u32,
    height: u32,
    pixel_format: &str,
    microseconds: u64,
) {
    tlg::write_event!(
        PROVIDER,
        "FrameEncoded",
        level(Informational),
        str8("Format", format),
        u32("Frame", &frame),
        u32("Width", &width),
        u32("Height", &height),
        str8("PixelFormat", pixel_format),
        u64("Microseconds", &microseconds)
    );
}

/// A call failed.
pub(crate) fn failed(operation: &str, hresult: i32, message: &str) {
    tlg::write_event!(
        PROVIDER,
        "Failed",
        level(Warning),
        str8("Operation", operation),
        hresult("HResult", &hresult),
        str8("Message", message)
    );
}

/// A call panicked; the panic was stopped at the COM boundary.
pub(crate) fn panicked(operation: &str, message: &str) {
    tlg::write_event!(
        PROVIDER,
        "Panicked",
        level(Error),
        str8("Operation", operation),
        str8("Message", message)
    );
}

/// The codecs were registered or unregistered.
pub(crate) fn registration(action: &str, scope: &str, formats: &str) {
    tlg::write_event!(
        PROVIDER,
        "Registration",
        level(Informational),
        str8("Action", action),
        str8("Scope", scope),
        str8("Formats", formats)
    );
}
