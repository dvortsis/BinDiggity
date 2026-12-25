use super::pattern::{MAX_PATTERNS, Pattern};
use super::*;

pub(crate) fn scalar(field: AttributeKey) -> String {
    use AttributeKey::*;
    let media = |value: &str| {
        format!("(SELECT {value} FROM file_media_facts mf WHERE mf.file_id=f.file_id)")
    };
    let raw = match field {
        Width => &media("mf.width"),
        Height => &media("mf.height"),
        PixelCount => &media("mf.width*mf.height"),
        DurationMs => &media("mf.duration_ms"),
        AspectRatioMilli => &media("(mf.width*1000+mf.height/2)/mf.height"),
        VideoCodec => &media("mf.video_codec"),
        AudioCodec => &media("mf.audio_codec"),
        FrameRateMilli => &media("mf.frame_rate_milli"),
        BitRate => &media("mf.bit_rate"),
        AudioSampleRate => &media("mf.audio_sample_rate"),
        AudioChannels => &media("mf.audio_channels"),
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

/// `scalar` as text, so numeric media values compare with text operands and bucket keys.
pub(crate) fn text_scalar(field: AttributeKey) -> String {
    if field.is_media() && field.is_numeric() {
        format!("CAST({} AS TEXT)", scalar(field))
    } else {
        scalar(field)
    }
}

/// Condition that holds when `field` has no meaning for the file.
fn not_applicable(field: AttributeKey) -> String {
    let observed = format!("(f.na & {})<>0", field_bit(field));
    let types: Vec<_> = [
        ContentType::Photos,
        ContentType::Videos,
        ContentType::Archives,
        ContentType::Unidentified,
    ]
    .into_iter()
    .filter(|t| field.never_applies_to(*t))
    .map(|t| format!("'{}'", content_name(t)))
    .collect();
    if types.is_empty() {
        format!("({observed})")
    } else {
        format!("({observed} OR f.content_type IN ({}))", types.join(","))
    }
}

/// Condition that holds when sources disagree about `field`.
fn conflicting(field: AttributeKey) -> String {
    let observed = format!("(f.conflict & {})<>0", field_bit(field));
    if field == AttributeKey::DurationMs {
        format!(
            "({observed} OR EXISTS (SELECT 1 FROM file_media_facts mf
              WHERE mf.file_id=f.file_id AND mf.duration_conflict=1))"
        )
    } else {
        format!("({observed})")
    }
}

/// Condition that holds when `field` could have one agreed value.
fn applicable(field: AttributeKey) -> String {
    if field.is_media() {
        format!(
            "(NOT {} AND NOT {})",
            not_applicable(field),
            conflicting(field)
        )
    } else {
        format!("((f.na | f.conflict) & {})=0", field_bit(field))
    }
}

fn applicable_value(field: AttributeKey, raw: &str) -> String {
    format!("CASE WHEN {} THEN {raw} END", applicable(field))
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
    fn pattern(&mut self, field: AttributeKey, value: &str) -> Result<String, ContractError> {
        if !field.is_free_text() {
            return Err(ContractError::InvalidQuery(format!(
                "{field:?} has no text to match a pattern with"
            )));
        }
        self.patterns += 1;
        if self.patterns > MAX_PATTERNS {
            return Err(ContractError::InvalidQuery(format!(
                "a query can have at most {MAX_PATTERNS} filter patterns"
            )));
        }
        let like = Pattern::parse(value)?.like();
        Ok(self.text(&like))
    }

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
                    comparison(&text_scalar(*field))
                };
                if matches!(p, NoneInCollection { .. }) {
                    format!("(NOT ({test}))")
                } else {
                    format!("({test})")
                }
            }
            Matches { field, value } => match self.pattern(*field, value) {
                Ok(like) => format!("({} LIKE {like} ESCAPE '\\')", scalar(*field)),
                Err(error) => {
                    self.error.get_or_insert(error);
                    "NULL".into()
                }
            },
            GteI64 { field, value } | LteI64 { field, value } => {
                if !field.is_numeric() {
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
                format!("({} AND ({col}) IS NULL)", applicable(*field))
            }
            IsNotApplicable { field } => not_applicable(*field),
            HasConflict { field } => conflicting(*field),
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

    /// A statement that lists the files matching `expr` from indexes alone, without reading the
    /// files themselves. `None` if there is none.
    pub(super) fn listed(&mut self, expr: &MemberExpr) -> Option<String> {
        let (all, operator) = match expr {
            MemberExpr::Leaf(FieldPredicate::Eq { field, value }) => {
                let column = match field {
                    AttributeKey::Sender => "normalized_sender",
                    AttributeKey::Subject => "normalized_subject",
                    AttributeKey::Filename => "display_filename",
                    AttributeKey::Extension => "extension",
                    _ => return None,
                };
                let value = self.text(value);
                // The indexes leave the unidentified files out, so those are read one by one.
                return Some(format!(
                    "SELECT file_id FROM files WHERE content_type IN ('photos','videos','archives')
                       AND content_type<>'unidentified' AND {column}={value}
                     UNION ALL SELECT file_id FROM files
                       WHERE content_type='unidentified' AND {column}={value}"
                ));
            }
            MemberExpr::And(all) => (all, " INTERSECT "),
            MemberExpr::Or(any) => (any, " UNION "),
            _ => return None,
        };
        let each = self.each(all, Self::listed)?;
        let each = each.iter().map(|s| format!("SELECT file_id FROM ({s})"));
        Some(each.collect::<Vec<_>>().join(operator))
    }

    /// A condition on `raw` that every file matching `expr` meets, and that indexes answer
    /// without reading the whole catalog. `None` if there is none.
    pub(super) fn indexed(&mut self, expr: &MemberExpr) -> Option<String> {
        if let Some(files) = self.listed(expr) {
            return Some(format!("raw.file_id IN ({files})"));
        }
        match expr {
            MemberExpr::And(all) => all.iter().find_map(|e| self.indexed(e)),
            MemberExpr::Or(any) => {
                let each = self.each(any, Self::indexed)?;
                Some(format!("({})", each.join(" OR ")))
            }
            _ => None,
        }
    }

    /// `make` for each one, or `None` when it is `None` for any of them or there are none.
    fn each(
        &mut self,
        exprs: &[MemberExpr],
        make: fn(&mut Self, &MemberExpr) -> Option<String>,
    ) -> Option<Vec<String>> {
        let bound = self.params.len();
        let each: Option<Vec<_>> = exprs.iter().map(|e| make(self, e)).collect();
        if each.is_none() {
            // SQLite refuses values that the statement does not use.
            self.params.truncate(bound);
        }
        each.filter(|each| !each.is_empty())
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
