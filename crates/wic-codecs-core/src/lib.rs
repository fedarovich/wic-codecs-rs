//! What the WIC codecs share.
//!
//! This crate knows nothing about COM and links no native library. It defines
//!
//! - [`PixelFormat`], the pixel layouts the codecs exchange with WIC;
//! - [`Decoder`] and [`Encoder`], the traits every format backend implements;
//! - [`OptionDescriptor`] and [`OptionSet`], the encoder options a property bag exposes;
//! - [`formats`], the table of the formats: extensions, signatures, GUIDs, pixel formats, options;
//! - [`registration`], the registry content that makes WIC find the codecs.
//!
//! The codec DLL, the installer generator and the README generator all read the same tables, so they cannot
//! drift apart.

mod codec;
mod error;
mod guid;
mod memory;
mod options;
mod pixel;
mod settings;

pub mod convert;
pub mod formats;
pub mod registration;
pub mod testing;
pub mod tiff;

pub use codec::{
    Access, AnimationInfo, ContainerInfo, DecodeRequest, Decoder, Encoder, FrameInfo, FrameParams, Metadata,
    Rect, Scaling, Sink, Source, scale_down,
};
pub use error::{Error, Result};
pub use guid::Guid;
pub use memory::{PixelBuffer, checked_image_size, try_zeroed};
pub use options::{OptionDefault, OptionDescriptor, OptionSet, OptionType, OptionValue};
pub use pixel::{Alpha, ColorModel, PixelFormat, Sample};
pub use settings::Settings;
