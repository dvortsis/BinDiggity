use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// Macro defining a typed 64-bit signed/unsigned ID that ALWAYS serializes across
/// JSON/JavaScript boundaries as a decimal string (`FIC-001`, `FIC-037`, `NNT-009`).
macro_rules! define_decimal_id {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub struct $name(pub i64);

        impl $name {
            pub const fn new(raw: i64) -> Option<Self> {
                if raw > 0 { Some(Self(raw)) } else { None }
            }

            pub const fn get(self) -> i64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl FromStr for $name {
            type Err = std::num::ParseIntError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Ok(Self(s.parse::<i64>()?))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0.to_string())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let s = String::deserialize(deserializer)?;
                let val = s.parse::<i64>().map_err(serde::de::Error::custom)?;
                if val <= 0 {
                    return Err(serde::de::Error::custom("ID must be positive"));
                }
                Ok(Self(val))
            }
        }
    };
}

define_decimal_id!(ProviderEndpointId, "Stable provider endpoint identifier.");
define_decimal_id!(GroupId, "Stable newsgroup identifier.");
define_decimal_id!(EpochId, "Endpoint/group numbering epoch identifier.");
define_decimal_id!(ArticleId, "Stable internal article surrogate identifier.");
define_decimal_id!(FileId, "Stable logical file identifier.");
define_decimal_id!(SetId, "Stable authoritative set identifier.");
define_decimal_id!(
    MembershipId,
    "Stable set-membership relationship identifier."
);
define_decimal_id!(
    LocalCopyId,
    "Stable managed filesystem local copy identifier."
);
define_decimal_id!(JobId, "Stable durable job identifier.");
define_decimal_id!(ManifestId, "Stable immutable action manifest identifier.");
define_decimal_id!(
    PolicyRuleId,
    "Stable personal hide/block/deletion rule identifier."
);

/// Checked 64-bit NNTP article number scoped strictly to `(ProviderEndpointId, GroupId, EpochId)`.
/// Supports RFC 3977 32-bit range and nonstandard >32-bit extensions up to `u64::MAX`,
/// serialized as a decimal string across JSON/TS (`NNT-009`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ScopedArticleNumber {
    pub endpoint_id: ProviderEndpointId,
    pub group_id: GroupId,
    pub epoch_id: EpochId,
    pub article_number: u64,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct ArticleNumberWire(pub String);

impl From<u64> for ArticleNumberWire {
    fn from(v: u64) -> Self {
        Self(v.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_serialize_as_decimal_strings_above_js_safe_integer() {
        let large = FileId::new(9_007_199_254_740_993).unwrap();
        let json = serde_json::to_string(&large).unwrap();
        assert_eq!(json, "\"9007199254740993\"");
        let parsed: FileId = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, large);
    }
}
