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
#[serde(tag = "node", rename_all = "snake_case")]
pub enum MemberExpr {
    Leaf(FieldPredicate),
    And(Vec<MemberExpr>),
    Or(Vec<MemberExpr>),
    Not(Box<MemberExpr>),
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "snake_case")]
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
#[serde(tag = "scope", rename_all = "snake_case")]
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
}
