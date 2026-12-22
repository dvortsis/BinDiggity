//! Integers are network byte order. Optional fields use a one-byte 0/1 tag.
//! Byte strings in records have a u64 length. Message-ID keys and staged values are raw bytes.
//!
//! | CF | Key | Value |
//! |---|---|---|
//! | cf_mid | RawBytes | u64 |
//! | cf_art | u64 | Article |
//! | cf_loc | LocationKey | Location |
//! | cf_loc_by_id | u64 | LocationKey |
//! | cf_loc_override | LocationKey | LocationOverride |
//! | cf_art_loc | ArticleLocationKey | LocationKey |
//! | cf_seg | SegmentKey | Segment |
//! | cf_art_seg | ArticleSegmentKey | SegmentKey |
//! | cf_unpromoted | UnpromotedKey | Unpromoted |
//! | cf_stage | u64 | RawBytes |
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
#[error("invalid cold-store encoding")]
pub struct InvalidEncoding;

type Result<T> = std::result::Result<T, InvalidEncoding>;

pub trait Codec: Sized {
    fn append(&self, out: &mut Vec<u8>);
    fn take(input: &mut &[u8]) -> Result<Self>;

    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.append(&mut bytes);
        bytes
    }

    fn decode(mut input: &[u8]) -> Result<Self> {
        let value = Self::take(&mut input)?;
        if input.is_empty() {
            Ok(value)
        } else {
            Err(InvalidEncoding)
        }
    }
}

macro_rules! integer {
    ($ty:ty) => {
        impl Codec for $ty {
            fn append(&self, out: &mut Vec<u8>) {
                out.extend(self.to_be_bytes());
            }
            fn take(input: &mut &[u8]) -> Result<Self> {
                let bytes = input
                    .split_off(..size_of::<Self>())
                    .ok_or(InvalidEncoding)?;
                Ok(Self::from_be_bytes(
                    bytes.try_into().map_err(|_| InvalidEncoding)?,
                ))
            }
        }
    };
}
integer!(u8);
integer!(u32);
integer!(u64);
integer!(i64);

/// A whole key or value with no length, encoding, or normalization applied.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RawBytes(pub Vec<u8>);

/// Fingerprint exactly the opaque Step-B input bytes stored in cf_stage.
pub fn stage_digest(payload: &[u8]) -> blake3::Hash {
    blake3::hash(payload)
}

impl Codec for RawBytes {
    fn append(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0);
    }
    fn take(input: &mut &[u8]) -> Result<Self> {
        Ok(Self(std::mem::take(input).to_vec()))
    }
}

impl Codec for Vec<u8> {
    fn append(&self, out: &mut Vec<u8>) {
        (self.len() as u64).append(out);
        out.extend_from_slice(self);
    }
    fn take(input: &mut &[u8]) -> Result<Self> {
        let n = usize::try_from(u64::take(input)?).map_err(|_| InvalidEncoding)?;
        Ok(input.split_off(..n).ok_or(InvalidEncoding)?.to_vec())
    }
}

impl<T: Codec> Codec for Option<T> {
    fn append(&self, out: &mut Vec<u8>) {
        u8::from(self.is_some()).append(out);
        if let Some(v) = self {
            v.append(out);
        }
    }
    fn take(input: &mut &[u8]) -> Result<Self> {
        match u8::take(input)? {
            0 => Ok(None),
            1 => Ok(Some(T::take(input)?)),
            _ => Err(InvalidEncoding),
        }
    }
}

impl Codec for bool {
    fn append(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }
    fn take(input: &mut &[u8]) -> Result<Self> {
        match u8::take(input)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(InvalidEncoding),
        }
    }
}

macro_rules! record {
    ($name:ident { $($field:ident: $ty:ty),+ $(,)? }) => {
        #[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
        pub struct $name { $(pub $field: $ty),+ }

        impl Codec for $name {
            fn append(&self, out: &mut Vec<u8>) { $(<$ty as Codec>::append(&self.$field, out);)+ }
            fn take(input: &mut &[u8]) -> Result<Self> {
                Ok(Self { $($field: <$ty as Codec>::take(input)?),+ })
            }
        }
    };
}

record!(Article {
    message_id: Option<Vec<u8>>, raw_subject: Vec<u8>, sender_id: Option<u64>,
    raw_sender: Option<Vec<u8>>, post_date_utc: Option<i64>, post_date_raw: Option<Vec<u8>>,
    declared_bytes: Option<u64>, flags: u32,
});
record!(LocationKey {
    epoch_id: u64,
    article_number: u64
});
record!(Location {
    location_id: u64,
    article_id: u64,
    observed_at_utc: i64
});
record!(LocationOverride {
    raw_subject: Option<Vec<u8>>, raw_sender: Option<Vec<u8>>, post_date_utc: Option<i64>,
    post_date_raw: Option<Vec<u8>>, declared_bytes: Option<u64>, flags: u32,
});
record!(ArticleLocationKey {
    article_id: u64,
    location_id: u64
});
record!(SegmentKey {
    file_id: u64,
    variant_id: u64,
    part_number: u64
});
record!(ArticleSegmentKey {
    article_id: u64,
    segment_id: u64
});
record!(Unpromoted {
    article_id: u64,
    location_id: u64,
    declared_bytes: i64
});

/// A single byte on disk: unknown = 0, invalid = 1, valid = 2.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum Crc32Valid {
    Unknown,
    Invalid,
    Valid,
}
impl Codec for Crc32Valid {
    fn append(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Self::Unknown => 0,
            Self::Invalid => 1,
            Self::Valid => 2,
        });
    }
    fn take(input: &mut &[u8]) -> Result<Self> {
        match u8::take(input)? {
            0 => Ok(Self::Unknown),
            1 => Ok(Self::Invalid),
            2 => Ok(Self::Valid),
            _ => Err(InvalidEncoding),
        }
    }
}
record!(Segment {
    segment_id: u64,
    article_id: u64,
    range_start: i64,
    range_end: i64,
    crc32_valid: Crc32Valid
});

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct UnpromotedKey {
    pub epoch_id: u64,
    pub post_date_utc: Option<i64>,
    pub file_id: u64,
}
impl Codec for UnpromotedKey {
    fn append(&self, out: &mut Vec<u8>) {
        self.epoch_id.append(out);
        self.post_date_utc.is_none().append(out);
        let rev = self
            .post_date_utc
            .map_or(0, |date| !(date as u64 ^ (1 << 63)));
        rev.append(out);
        self.file_id.append(out);
    }
    fn take(input: &mut &[u8]) -> Result<Self> {
        let epoch_id = u64::take(input)?;
        let null_date = bool::take(input)?;
        let rev = u64::take(input)?;
        if null_date && rev != 0 {
            return Err(InvalidEncoding);
        }
        Ok(Self {
            epoch_id,
            post_date_utc: (!null_date).then_some((!rev ^ (1 << 63)) as i64),
            file_id: u64::take(input)?,
        })
    }
}

#[cfg(test)]
#[path = "codec_tests.rs"]
mod tests;
