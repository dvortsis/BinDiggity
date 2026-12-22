#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Family {
    Default,
    Mid,
    Art,
    Loc,
    LocById,
    LocOverride,
    ArtLoc,
    Seg,
    ArtSeg,
    Unpromoted,
    Stage,
}

impl Family {
    pub const DATA: [Self; 10] = [
        Self::Mid,
        Self::Art,
        Self::Loc,
        Self::LocById,
        Self::LocOverride,
        Self::ArtLoc,
        Self::Seg,
        Self::ArtSeg,
        Self::Unpromoted,
        Self::Stage,
    ];

    pub fn all() -> impl Iterator<Item = Self> {
        std::iter::once(Self::Default).chain(Self::DATA)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Mid => "cf_mid",
            Self::Art => "cf_art",
            Self::Loc => "cf_loc",
            Self::LocById => "cf_loc_by_id",
            Self::LocOverride => "cf_loc_override",
            Self::ArtLoc => "cf_art_loc",
            Self::Seg => "cf_seg",
            Self::ArtSeg => "cf_art_seg",
            Self::Unpromoted => "cf_unpromoted",
            Self::Stage => "cf_stage",
        }
    }

    pub const fn has_prefix(self) -> bool {
        matches!(
            self,
            Self::Loc
                | Self::LocOverride
                | Self::ArtLoc
                | Self::Seg
                | Self::ArtSeg
                | Self::Unpromoted
        )
    }
}

/// A 16-byte UUID, initialized atomically with the big-endian batch counter.
pub const CATALOG_UUID: &[u8] = b"meta:catalog_uuid";
pub const LAST_APPLIED_BATCH_ID: &[u8] = b"meta:last_applied_batch_id";
