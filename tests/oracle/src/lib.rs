//! Lead-owned independent in-memory brute-force Query Oracle (`FIC-032`, `FIC-053`).
//! Evaluates §9.7 & §9.8 semantics without touching SQL or production query code.

use bindiggity_contracts::{
    AttributeKey, ContentType, FieldPredicate, FileId, MemberExpr, QueryAst, SetGateExpr, SetId,
    TriBool,
};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub enum AttrValue {
    Known(String),
    Unknown,
    NotApplicable,
    Conflict,
}

#[derive(Clone, Debug)]
pub struct OracleFile {
    pub file_id: FileId,
    pub content_type: ContentType,
    pub sender: AttrValue,
    pub extension: AttrValue,
    pub size_bytes: Option<i64>,
    pub tags: Option<Vec<String>>, // None = unknown list; Some(vec![]) = known empty (`FIC-041`)
    pub hidden: bool,
    pub blocked: bool,
}

#[derive(Clone, Debug)]
pub struct OracleSet {
    pub set_id: SetId,
    pub content_type: ContentType,
    pub tags: Vec<String>,
    pub member_file_ids: Vec<FileId>,
}

#[derive(Clone, Debug, Default)]
pub struct OracleCatalog {
    pub files: Vec<OracleFile>,
    pub sets: Vec<OracleSet>,
}

fn eval_attr_eq(val: &AttrValue, expected: &str) -> TriBool {
    match val {
        AttrValue::Known(s) => {
            if s == expected {
                TriBool::True
            } else {
                TriBool::False
            }
        }
        AttrValue::Unknown | AttrValue::Conflict | AttrValue::NotApplicable => TriBool::Unknown,
    }
}

pub fn eval_file_predicate(f: &OracleFile, pred: &FieldPredicate) -> TriBool {
    match pred {
        FieldPredicate::Eq { field, value } => match field {
            AttributeKey::Sender => eval_attr_eq(&f.sender, value),
            AttributeKey::Extension => eval_attr_eq(&f.extension, value),
            AttributeKey::SetTag => match &f.tags {
                None => TriBool::Unknown,
                Some(list) => {
                    if list.iter().any(|t| t == value) {
                        TriBool::True
                    } else {
                        TriBool::False
                    }
                }
            },
            _ => TriBool::Unknown,
        },
        FieldPredicate::IsUnknown { field } => match field {
            AttributeKey::Sender => {
                if matches!(f.sender, AttrValue::Unknown) {
                    TriBool::True
                } else {
                    TriBool::False
                }
            }
            AttributeKey::SizeBytes => {
                if f.size_bytes.is_none() {
                    TriBool::True
                } else {
                    TriBool::False
                }
            }
            _ => TriBool::False,
        },
        FieldPredicate::NoneInCollection { field, value } => match field {
            AttributeKey::Extension => match &f.extension {
                AttrValue::Known(ext) => {
                    if ext == value {
                        TriBool::False
                    } else {
                        TriBool::True
                    }
                }
                AttrValue::Unknown | AttrValue::Conflict | AttrValue::NotApplicable => {
                    TriBool::Unknown
                }
            },
            AttributeKey::SetTag => match &f.tags {
                None => TriBool::Unknown,
                Some(list) => {
                    if list.iter().any(|t| t == value) {
                        TriBool::False
                    } else {
                        TriBool::True
                    }
                }
            },
            _ => TriBool::Unknown,
        },
        _ => TriBool::Unknown,
    }
}

pub fn eval_member_expr(f: &OracleFile, expr: &MemberExpr) -> TriBool {
    match expr {
        MemberExpr::Leaf(p) => eval_file_predicate(f, p),
        MemberExpr::And(items) => items
            .iter()
            .fold(TriBool::True, |acc, e| acc.and(eval_member_expr(f, e))),
        MemberExpr::Or(items) => items
            .iter()
            .fold(TriBool::False, |acc, e| acc.or(eval_member_expr(f, e))),
        MemberExpr::Not(inner) => eval_member_expr(f, inner).not(),
    }
}

pub fn eval_set_gate(
    eligible_members: &[&OracleFile],
    set: &OracleSet,
    gate: &SetGateExpr,
) -> TriBool {
    match gate {
        SetGateExpr::SetTagEq(tag) => {
            if set.tags.iter().any(|t| t == tag) {
                TriBool::True
            } else {
                TriBool::False
            }
        }
        SetGateExpr::AnyMember(m) => {
            let mut saw_unknown = false;
            for f in eligible_members {
                match eval_member_expr(f, m) {
                    TriBool::True => return TriBool::True,
                    TriBool::Unknown => saw_unknown = true,
                    TriBool::False => {}
                }
            }
            if saw_unknown {
                TriBool::Unknown
            } else {
                TriBool::False
            }
        }
        SetGateExpr::AllMembersNonEmpty(m) => {
            if eligible_members.is_empty() {
                return TriBool::False; // Nonempty ALL product contract (`FIC-010`, `FIC-041`)
            }
            let mut saw_unknown = false;
            for f in eligible_members {
                match eval_member_expr(f, m) {
                    TriBool::False => return TriBool::False,
                    TriBool::Unknown => saw_unknown = true,
                    TriBool::True => {}
                }
            }
            if saw_unknown {
                TriBool::Unknown
            } else {
                TriBool::True
            }
        }
        SetGateExpr::NoneMembers(m) => {
            let mut saw_unknown = false;
            for f in eligible_members {
                match eval_member_expr(f, m) {
                    TriBool::True => return TriBool::False,
                    TriBool::Unknown => saw_unknown = true,
                    TriBool::False => {}
                }
            }
            if saw_unknown {
                TriBool::Unknown
            } else {
                TriBool::True
            }
        }
        SetGateExpr::And(items) => items.iter().fold(TriBool::True, |acc, g| {
            acc.and(eval_set_gate(eligible_members, set, g))
        }),
        SetGateExpr::Or(items) => items.iter().fold(TriBool::False, |acc, g| {
            acc.or(eval_set_gate(eligible_members, set, g))
        }),
        SetGateExpr::Not(inner) => eval_set_gate(eligible_members, set, inner).not(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OracleSetMatch {
    pub set_id: SetId,
    pub total_authorized: usize,
    pub eligible_ids: Vec<FileId>,
    pub matching_ids: Vec<FileId>,
}

pub fn evaluate_sets_oracle(cat: &OracleCatalog, ast: &QueryAst) -> Vec<OracleSetMatch> {
    let mut out = Vec::new();
    for set in &cat.sets {
        if set.content_type != ast.content_type {
            continue;
        }
        let members: Vec<&OracleFile> = set
            .member_file_ids
            .iter()
            .filter_map(|fid| cat.files.iter().find(|f| f.file_id == *fid))
            .collect();
        let total_authorized = members.len();
        let eligible: Vec<&OracleFile> = members
            .into_iter()
            .filter(|f| f.content_type == ast.content_type && !f.hidden && !f.blocked)
            .collect();
        if eligible.is_empty() {
            continue;
        }
        let passes_gate = match &ast.set_gate {
            Some(g) => eval_set_gate(&eligible, set, g).is_true(),
            None => true,
        };
        if !passes_gate {
            continue;
        }
        let matching_ids: Vec<FileId> = match &ast.member_selector {
            Some(sel) => eligible
                .iter()
                .filter(|f| eval_member_expr(f, sel).is_true())
                .map(|f| f.file_id)
                .collect(),
            None => eligible.iter().map(|f| f.file_id).collect(),
        };
        out.push(OracleSetMatch {
            set_id: set.set_id,
            total_authorized,
            eligible_ids: eligible.iter().map(|f| f.file_id).collect(),
            matching_ids,
        });
    }
    out
}

pub fn union_dedup_file_ids(lists: &[Vec<FileId>]) -> Vec<FileId> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for lst in lists {
        for &fid in lst {
            if seen.insert(fid) {
                out.push(fid);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bindiggity_contracts::{CURRENT_SEMANTIC_VERSION, Projection, QueryScope};

    fn base_ast(gate: Option<SetGateExpr>, selector: Option<MemberExpr>) -> QueryAst {
        QueryAst {
            semantic_version: CURRENT_SEMANTIC_VERSION,
            content_type: ContentType::Photos,
            projection: Projection::Sets,
            scope: QueryScope::FollowedGroups,
            set_gate: gate,
            member_selector: selector,
            hierarchy_keys: vec![],
            sort_keys: vec![],
            include_singletons_in_sets: true,
            hide_known_incomplete: false,
            evaluated_at_utc_secs: 1_700_000_000,
            timezone_offset_secs: 0,
            page_size: 50,
        }
    }

    #[test]
    fn worked_reference_fixture_section_9_7_and_9_8() {
        let f1 = OracleFile {
            file_id: FileId::new(1).unwrap(),
            content_type: ContentType::Photos,
            sender: AttrValue::Known("A".into()),
            extension: AttrValue::Known("JPG".into()),
            size_bytes: Some(10),
            tags: Some(vec![]), // known empty
            hidden: false,
            blocked: false,
        };
        let f2 = OracleFile {
            file_id: FileId::new(2).unwrap(),
            content_type: ContentType::Photos,
            sender: AttrValue::Known("B".into()),
            extension: AttrValue::Known("PNG".into()),
            size_bytes: Some(20),
            tags: Some(vec!["tag1".into()]),
            hidden: false,
            blocked: false,
        };
        let f3 = OracleFile {
            file_id: FileId::new(3).unwrap(),
            content_type: ContentType::Photos,
            sender: AttrValue::Known("A".into()),
            extension: AttrValue::Known("PNG".into()),
            size_bytes: None,
            tags: None, // unknown
            hidden: true,
            blocked: false,
        };
        let f4 = OracleFile {
            file_id: FileId::new(4).unwrap(),
            content_type: ContentType::Photos,
            sender: AttrValue::Known("A".into()),
            extension: AttrValue::Known("PNG".into()),
            size_bytes: Some(30),
            tags: Some(vec![]),
            hidden: false,
            blocked: false,
        };
        let cat = OracleCatalog {
            files: vec![f1, f2, f3, f4],
            sets: vec![
                OracleSet {
                    set_id: SetId::new(1).unwrap(),
                    content_type: ContentType::Photos,
                    tags: vec![],
                    member_file_ids: vec![
                        FileId::new(1).unwrap(),
                        FileId::new(2).unwrap(),
                        FileId::new(3).unwrap(),
                    ],
                },
                OracleSet {
                    set_id: SetId::new(2).unwrap(),
                    content_type: ContentType::Photos,
                    tags: vec!["favorite".into()],
                    member_file_ids: vec![FileId::new(2).unwrap(), FileId::new(4).unwrap()],
                },
                OracleSet {
                    set_id: SetId::new(3).unwrap(),
                    content_type: ContentType::Photos,
                    tags: vec![],
                    member_file_ids: vec![FileId::new(3).unwrap()], // empty E
                },
            ],
        };

        // 1. Correlated ANY(sender=A AND ext=PNG): S1 does NOT match (f3 hidden); S2 matches with M=[f4]
        let pred = MemberExpr::And(vec![
            MemberExpr::Leaf(FieldPredicate::Eq {
                field: AttributeKey::Sender,
                value: "A".into(),
            }),
            MemberExpr::Leaf(FieldPredicate::Eq {
                field: AttributeKey::Extension,
                value: "PNG".into(),
            }),
        ]);
        let res = evaluate_sets_oracle(
            &cat,
            &base_ast(Some(SetGateExpr::AnyMember(pred.clone())), Some(pred)),
        );
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].set_id, SetId::new(2).unwrap());
        assert_eq!(res[0].total_authorized, 2);
        assert_eq!(res[0].eligible_ids.len(), 2);
        assert_eq!(res[0].matching_ids, vec![FileId::new(4).unwrap()]);

        // 2. Empty eligible set S3 with ALL(JPG) is FALSE (never vacuously TRUE)
        let all_jpg = SetGateExpr::AllMembersNonEmpty(MemberExpr::Leaf(FieldPredicate::Eq {
            field: AttributeKey::Extension,
            value: "JPG".into(),
        }));
        let res_all = evaluate_sets_oracle(&cat, &base_ast(Some(all_jpg), None));
        assert!(res_all.is_empty());

        // 3. Known empty vs unknown multivalue NONE (`FIC-041`)
        assert_eq!(
            eval_file_predicate(
                &cat.files[0],
                &FieldPredicate::NoneInCollection {
                    field: AttributeKey::SetTag,
                    value: "tag1".into(),
                }
            ),
            TriBool::True
        );
        assert_eq!(
            eval_file_predicate(
                &cat.files[2],
                &FieldPredicate::NoneInCollection {
                    field: AttributeKey::SetTag,
                    value: "tag1".into(),
                }
            ),
            TriBool::Unknown
        );
    }
}
