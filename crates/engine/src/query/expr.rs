use super::*;

pub(crate) fn scalar(field: AttributeKey) -> String {
    use AttributeKey::*;
    let raw = match field {
        Sender => "f.normalized_sender",
        Subject => "f.normalized_subject",
        Filename => "f.display_filename",
        Extension => "f.extension",
        PostDateUtc => "f.post_date_utc",
        SizeBytes => "f.known_bytes",
        GroupName => "(SELECT min(value) FROM json_each(f.groups_json))",
        Completeness => "nullif(f.completeness,'unknown')",
        Availability => "nullif(f.availability,'unknown')",
        SetTag => "(SELECT min(value) FROM json_each(f.tags_json))",
        ContentType => "f.content_type",
    };
    applicable_value(field, raw)
}

fn applicable_value(field: AttributeKey, raw: &str) -> String {
    format!(
        "CASE WHEN ((f.na | f.conflict) & {})=0 THEN {raw} END",
        field_bit(field)
    )
}

fn collection(field: AttributeKey) -> Option<&'static str> {
    match field {
        AttributeKey::GroupName => Some("f.groups_json"),
        AttributeKey::SetTag => Some("f.tags_json"),
        _ => None,
    }
}

fn boolean(items: Vec<String>, and: bool) -> String {
    if items.is_empty() {
        return i32::from(and).to_string();
    }
    format!("({})", items.join(if and { " AND " } else { " OR " }))
}

impl Compiler {
    fn predicate(&mut self, p: &FieldPredicate) -> String {
        use FieldPredicate::*;
        match p {
            Eq { field, value } | NoneInCollection { field, value } | Contains { field, value } => {
                let bound = self.text(value);
                let comparison = |col: &str| {
                    if matches!(p, Contains { .. }) {
                        format!("instr({col},{bound}) > 0")
                    } else {
                        format!("{col} = {bound}")
                    }
                };
                let test = if let Some(list) = collection(*field) {
                    let list = applicable_value(*field, list);
                    format!(
                        "CASE WHEN ({list}) IS NOT NULL THEN EXISTS
                        (SELECT 1 FROM json_each({list}) WHERE {}) END",
                        comparison("value")
                    )
                } else {
                    comparison(&scalar(*field))
                };
                if matches!(p, NoneInCollection { .. }) {
                    format!("(NOT ({test}))")
                } else {
                    format!("({test})")
                }
            }
            GteI64 { field, value } | LteI64 { field, value } => {
                if !matches!(field, AttributeKey::SizeBytes | AttributeKey::PostDateUtc) {
                    return "NULL".into();
                }
                let op = if matches!(p, GteI64 { .. }) {
                    ">="
                } else {
                    "<="
                };
                format!("({} {op} {})", scalar(*field), self.integer(*value))
            }
            IsUnknown { field } => {
                let col = collection(*field)
                    .map(str::to_owned)
                    .unwrap_or_else(|| scalar(*field));
                format!(
                    "(((f.na | f.conflict) & {})=0 AND ({col}) IS NULL)",
                    field_bit(*field)
                )
            }
            IsNotApplicable { field } => format!("((f.na & {})<>0)", field_bit(*field)),
            HasConflict { field } => format!("((f.conflict & {})<>0)", field_bit(*field)),
        }
    }

    pub(super) fn member(&mut self, expr: &MemberExpr) -> String {
        match expr {
            MemberExpr::Leaf(p) => self.predicate(p),
            MemberExpr::And(v) | MemberExpr::Or(v) => boolean(
                v.iter().map(|e| self.member(e)).collect(),
                matches!(expr, MemberExpr::And(_)),
            ),
            MemberExpr::Not(inner) => format!("(NOT {})", self.member(inner)),
        }
    }

    pub(super) fn gate(&mut self, expr: &SetGateExpr) -> String {
        use SetGateExpr::*;
        match expr {
            SetTagEq(tag) => format!("(s.set_tag IS {})", self.text(tag)),
            AnyMember(m) | NoneMembers(m) | AllMembersNonEmpty(m) => {
                let predicate = self.member(m);
                // Encode FALSE < UNKNOWN < TRUE so SQLite aggregates retain NULL witnesses.
                let rank = format!("CASE ({predicate}) WHEN 1 THEN 2 WHEN 0 THEN 0 ELSE 1 END");
                if matches!(expr, AllMembersNonEmpty(_)) {
                    format!("CASE coalesce(min({rank}),0) WHEN 2 THEN 1 WHEN 0 THEN 0 END")
                } else {
                    let any =
                        format!("CASE coalesce(max({rank}),0) WHEN 2 THEN 1 WHEN 0 THEN 0 END");
                    if matches!(expr, NoneMembers(_)) {
                        format!("(NOT ({any}))")
                    } else {
                        any
                    }
                }
            }
            And(v) | Or(v) => boolean(
                v.iter().map(|g| self.gate(g)).collect(),
                matches!(expr, And(_)),
            ),
            Not(inner) => format!("(NOT ({}))", self.gate(inner)),
        }
    }
}
