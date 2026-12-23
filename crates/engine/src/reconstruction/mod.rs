//! Article decoding and sparse, variant-scoped reconstruction.
mod extent;
mod legacy;
mod yenc;

pub use extent::{Extent, ExtentMap, VariantId};

/// Whether a poster's checksum for a whole file fits its actual CRC-32. Some posting
/// programs leave out the final inversion and declare the number with every bit flipped.
/// That still checks all 32 bits.
pub(crate) fn file_crc32_matches(declared: u32, actual: u32) -> bool {
    declared == actual || declared == !actual
}
pub use legacy::{
    MimeLeaf, MimePayload, UuFragment, decode_mime, decode_uu_fragment, decode_uuencode,
};
pub use yenc::{Part, YencDecoder, decode_yenc_body};

#[cfg(test)]
pub(crate) use yenc::encode_line;

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("malformed or incomplete encoding")]
    Format,
    /// The article is intact but holds only text.
    #[error("the post contains text and no file")]
    NoFile,
    /// The article is intact, but none of its attachments is clearly the wanted one.
    #[error("the post contains several files and none matches the name")]
    SeveralFiles,
    #[error("declared size or range mismatch")]
    Bounds,
    #[error("CRC32 mismatch")]
    Checksum,
    #[error("unknown extent variant")]
    Variant,
    #[error("output failed")]
    Output(#[from] std::io::Error),
}

type Result<T> = std::result::Result<T, DecodeError>;
