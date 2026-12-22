//! Article decoding and sparse, variant-scoped reconstruction.
mod extent;
mod legacy;
mod yenc;

pub use extent::{Extent, ExtentMap, VariantId};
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
