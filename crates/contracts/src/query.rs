use crate::ids::{FileId, GroupId, ManifestId, PolicyRuleId, SetId};
use serde::{Deserialize, Serialize};

pub const CURRENT_SEMANTIC_VERSION: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentType {
    Photos,
    Videos,
    Archives,
    Unidentified,
    /// NZB files, which counted as archives before.
    Nzb,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    Files,
    Sets,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presentation {
    Grid,
    Details,
    Threaded,
    Gallery,
}

/// Three-valued logic truth outcome (`FIC-009`, `FIC-041`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriBool {
    True,
    False,
    Unknown,
}

impl TriBool {
    pub const fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    pub const fn and(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    pub const fn or(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }

    pub const fn is_true(self) -> bool {
        matches!(self, Self::True)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldScope {
    LogicalFile,
    Membership,
    RealSet,
    SourceObservation,
    LocalCopy,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeKey {
    Sender,
    Subject,
    Filename,
    Extension,
    PostDateUtc,
    SizeBytes,
    GroupName,
    Completeness,
    Availability,
    SetTag,
    ContentType,
    Width,
    Height,
    PixelCount,
    DurationMs,
    /// Width divided by height, times 1000.
    AspectRatioMilli,
    VideoCodec,
    AudioCodec,
    /// Frames per second, times 1000.
    FrameRateMilli,
    /// Bits per second.
    BitRate,
    /// Samples per second.
    AudioSampleRate,
    AudioChannels,
}

impl AttributeKey {
    /// Attributes read from the bytes of a media file, not from its article headers.
    pub fn is_media(self) -> bool {
        self as u32 >= Self::Width as u32
    }

    /// Free text from the article headers, which `FieldPredicate::Matches` accepts.
    pub fn is_free_text(self) -> bool {
        matches!(
            self,
            Self::Sender | Self::Subject | Self::Filename | Self::Extension
        )
    }

    /// Attributes with an integer value, which the range predicates accept.
    pub fn is_numeric(self) -> bool {
        matches!(self, Self::PostDateUtc | Self::SizeBytes)
            || (self.is_media() && !matches!(self, Self::VideoCodec | Self::AudioCodec))
    }

    /// Whether files of this content type can never have a value for this attribute.
    pub fn never_applies_to(self, content_type: ContentType) -> bool {
        let still_image = matches!(
            self,
            Self::Width | Self::Height | Self::PixelCount | Self::AspectRatioMilli
        );
        self.is_media()
            && match content_type {
                ContentType::Archives | ContentType::Nzb => true,
                ContentType::Photos => !still_image,
                ContentType::Videos | ContentType::Unidentified => false,
            }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FieldPredicate {
    Eq {
        field: AttributeKey,
        value: String,
    },
    Contains {
        field: AttributeKey,
        value: String,
    },
    /// The text of `field` holds the pattern `value` somewhere. `*` stands for any run of
    /// characters, `?` for one character, and `\` makes the character after it literal. The case
    /// of the letters A to Z does not count. Only for sender, subject, filename and extension.
    /// Like `Contains`, it is UNKNOWN when the file has no value.
    Matches {
        field: AttributeKey,
        value: String,
    },
    GteI64 {
        field: AttributeKey,
        value: i64,
    },
    LteI64 {
        field: AttributeKey,
        value: i64,
    },
    IsUnknown {
        field: AttributeKey,
    },
    IsNotApplicable {
        field: AttributeKey,
    },
    HasConflict {
        field: AttributeKey,
    },
    /// Evaluates over multi-valued / source observation collections (`FIC-041`).
    NoneInCollection {
        field: AttributeKey,
        value: String,
    },
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "node", content = "value", rename_all = "snake_case")]
pub enum MemberExpr {
    Leaf(FieldPredicate),
    And(Vec<MemberExpr>),
    Or(Vec<MemberExpr>),
    Not(Box<MemberExpr>),
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "node", content = "value", rename_all = "snake_case")]
pub enum SetGateExpr {
    SetTagEq(String),
    AnyMember(MemberExpr),
    AllMembersNonEmpty(MemberExpr),
    NoneMembers(MemberExpr),
    And(Vec<SetGateExpr>),
    Or(Vec<SetGateExpr>),
    Not(Box<SetGateExpr>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NullOrdering {
    /// Product default: unknown/null last in either direction (`FIC-013`).
    UnknownLast,
    UnknownFirst,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SortKey {
    pub field: AttributeKey,
    pub direction: SortDirection,
    pub null_ordering: NullOrdering,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "scope", content = "value", rename_all = "snake_case")]
pub enum QueryScope {
    FollowedGroups,
    Group(GroupId),
    VirtualGroups(Vec<GroupId>),
    Set(SetId),
}

/// Versioned, immutable-semantics `QueryAst` (`semantic_version = 1`).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct QueryAst {
    pub semantic_version: u32,
    pub content_type: ContentType,
    pub projection: Projection,
    pub scope: QueryScope,
    pub set_gate: Option<SetGateExpr>,
    /// Explicit member selector `Q` (`FIC-040`). Required before matching-member actions
    /// when `set_gate` uses independent quantifiers or OR-across-scope.
    pub member_selector: Option<MemberExpr>,
    pub hierarchy_keys: Vec<AttributeKey>,
    pub sort_keys: Vec<SortKey>,
    pub include_singletons_in_sets: bool,
    pub hide_known_incomplete: bool,
    pub evaluated_at_utc_secs: i64,
    pub timezone_offset_secs: i32,
    pub page_size: u32,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct QueryPublicationMeta {
    pub semantic_version: u32,
    pub catalog_revision: i64,
    pub policy_generation: i64,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    DownloadMatching,
    DownloadEntireSet,
    RemoveFromSet,
    DeleteSetRelationship,
    DeleteLocalCopy,
    ExportNzb,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ActionManifestSummary {
    pub manifest_id: ManifestId,
    pub digest_hex: String,
    pub action: ActionKind,
    pub catalog_revision: i64,
    pub policy_generation: i64,
    pub distinct_file_ids: Vec<FileId>,
    pub known_bytes: u64,
    pub unknown_size_count: u32,
    pub excluded_blocked_count: u32,
    pub excluded_hidden_count: u32,
    pub applied_rule_ids: Vec<PolicyRuleId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_valued_truth_table_invariants() {
        assert_eq!(TriBool::Unknown.not(), TriBool::Unknown);
        assert_eq!(TriBool::True.and(TriBool::Unknown), TriBool::Unknown);
        assert_eq!(TriBool::False.and(TriBool::Unknown), TriBool::False);
        assert_eq!(TriBool::True.or(TriBool::Unknown), TriBool::True);
        assert_eq!(TriBool::False.or(TriBool::Unknown), TriBool::Unknown);
    }

    #[test]
    fn query_ast_json_round_trip_all_recursive_and_scope_variants() {
        let member = MemberExpr::And(vec![
            MemberExpr::Leaf(FieldPredicate::Eq {
                field: AttributeKey::Sender,
                value: "alice@example.test".into(),
            }),
            MemberExpr::Or(vec![MemberExpr::Not(Box::new(MemberExpr::Leaf(
                FieldPredicate::Contains {
                    field: AttributeKey::Filename,
                    value: "vacation".into(),
                },
            )))]),
            MemberExpr::Leaf(FieldPredicate::Matches {
                field: AttributeKey::Subject,
                value: r"beach*(day\?)".into(),
            }),
        ]);
        let gate = SetGateExpr::And(vec![
            SetGateExpr::SetTagEq("holiday".into()),
            SetGateExpr::AnyMember(member.clone()),
            SetGateExpr::AllMembersNonEmpty(member.clone()),
            SetGateExpr::NoneMembers(member.clone()),
            SetGateExpr::Or(vec![SetGateExpr::Not(Box::new(SetGateExpr::SetTagEq(
                "spam".into(),
            )))]),
        ]);
        let scopes = [
            QueryScope::FollowedGroups,
            QueryScope::Group(GroupId::new(10).unwrap()),
            QueryScope::VirtualGroups(vec![GroupId::new(10).unwrap(), GroupId::new(20).unwrap()]),
            QueryScope::Set(SetId(7)),
        ];
        for scope in scopes {
            let ast = QueryAst {
                semantic_version: CURRENT_SEMANTIC_VERSION,
                content_type: ContentType::Photos,
                projection: Projection::Sets,
                scope,
                set_gate: Some(gate.clone()),
                member_selector: Some(member.clone()),
                hierarchy_keys: vec![AttributeKey::Sender],
                sort_keys: vec![SortKey {
                    field: AttributeKey::PostDateUtc,
                    direction: SortDirection::Desc,
                    null_ordering: NullOrdering::UnknownLast,
                }],
                include_singletons_in_sets: true,
                hide_known_incomplete: false,
                evaluated_at_utc_secs: 1_765_627_250,
                timezone_offset_secs: -25_200,
                page_size: 25,
            };
            let json = serde_json::to_string(&ast).unwrap();
            let decoded: QueryAst = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, ast);
        }
    }
}
