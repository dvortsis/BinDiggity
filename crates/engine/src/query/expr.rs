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
        ContentType::Nzb,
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

fn among(files: String) -> String {
    format!("raw.file_id IN ({files})")
}

/// The column with an index for the exact value of this field.
fn indexed_column(field: AttributeKey) -> Option<&'static str> {
    Some(match field {
        AttributeKey::Sender => "normalized_sender",
        AttributeKey::Subject => "normalized_subject",
        AttributeKey::Filename => "display_filename",
        AttributeKey::Extension => "extension",
        _ => return None,
    })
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
            Eq {
                field: AttributeKey::Sender,
                value,
            } => {
                let bound = self.text(&crate::catalog::senders::key(value));
                format!(
                    "(sender_key({}) = {bound})",
                    text_scalar(AttributeKey::Sender)
                )
            }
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
        let (each, operator) = match expr {
            MemberExpr::Leaf(FieldPredicate::Eq { field, value }) => {
                return Some(self.equal(indexed_column(*field)?, &[value]));
            }
            MemberExpr::And(all) => (
                self.parts(all, false, Self::listed, |files| files)?,
                " INTERSECT ",
            ),
            MemberExpr::Or(any) => (
                self.parts(any, true, Self::listed, |files| files)?,
                " UNION ",
            ),
            _ => return None,
        };
        if let [one] = &each[..] {
            return Some(one.clone());
        }
        let each = each.iter().map(|s| format!("SELECT file_id FROM ({s})"));
        Some(each.collect::<Vec<_>>().join(operator))
    }

    /// A condition on `raw` that every file matching `expr` meets, and that indexes answer
    /// without reading the whole catalog. `None` if there is none.
    pub(super) fn indexed(&mut self, expr: &MemberExpr) -> Option<String> {
        if let Some(files) = self.listed(expr) {
            return Some(among(files));
        }
        match expr {
            MemberExpr::And(all) => all.iter().find_map(|e| self.indexed(e)),
            MemberExpr::Or(any) => {
                let each = self.parts(any, true, Self::indexed, among)?;
                Some(format!("({})", each.join(" OR ")))
            }
            _ => None,
        }
    }

    /// The files that have one of these values.
    fn equal(&mut self, column: &str, values: &[&String]) -> String {
        if column == "normalized_sender" {
            // Policy predicates also cover files without a crawl or NZB sender record.
            // Seek to the next distinct spelling in each covering index range.
            let keys = values
                .iter()
                .map(|v| self.text(&crate::catalog::senders::key(v)))
                .collect::<Vec<_>>()
                .join(",");
            return format!("SELECT file_id FROM files WHERE content_type<>'unidentified'
                AND (content_type,normalized_sender) IN (
                    WITH RECURSIVE names(kind,name) AS (
                        VALUES ('photos',''),('videos',''),('archives',''),('nzb','')
                        UNION ALL
                        SELECT kind,(SELECT normalized_sender FROM files INDEXED BY idx_files_browse_sender
                          WHERE content_type<>'unidentified' AND content_type=names.kind
                          AND normalized_sender>names.name ORDER BY normalized_sender LIMIT 1)
                        FROM names WHERE name IS NOT NULL)
                    SELECT kind,name FROM names WHERE sender_key(name) IN ({keys}))
                UNION ALL SELECT file_id FROM files WHERE content_type='unidentified'
                AND sender_key(normalized_sender) IN ({keys})");
        }
        let values: Vec<_> = values.iter().map(|value| self.text(value)).collect();
        let values = values.join(",");
        // The indexes leave the unidentified files out, so those are read one by one.
        format!(
            "SELECT file_id FROM files WHERE content_type IN ('photos','videos','archives','nzb')
               AND content_type<>'unidentified' AND {column} IN ({values})
             UNION ALL SELECT file_id FROM files
               WHERE content_type='unidentified' AND {column} IN ({values})"
        )
    }

    /// `make` for each one. With `any`, all values for one column become
    /// one part, which `from_files` makes from the statement that lists their files. `None` when
    /// `make` can't do one of them, when there are none, or when there are too many.
    fn parts(
        &mut self,
        exprs: &[MemberExpr],
        any: bool,
        make: fn(&mut Self, &MemberExpr) -> Option<String>,
        from_files: fn(String) -> String,
    ) -> Option<Vec<String>> {
        /// SQLite takes at most 500 in one compound statement.
        const MOST: usize = 50;
        let mut equal: Vec<(&str, Vec<&String>)> = Vec::new();
        let mut others = Vec::new();
        for expr in exprs {
            if any
                && let MemberExpr::Leaf(FieldPredicate::Eq { field, value }) = expr
                && let Some(column) = indexed_column(*field)
            {
                match equal.iter_mut().find(|(other, _)| *other == column) {
                    Some((_, values)) => values.push(value),
                    None => equal.push((column, vec![value])),
                }
            } else {
                others.push(expr);
            }
        }
        if !(1..=MOST).contains(&(equal.len() + others.len())) {
            return None;
        }
        let bound = self.params.len();
        let others: Option<Vec<_>> = others.into_iter().map(|e| make(self, e)).collect();
        let Some(mut parts) = others else {
            // SQLite refuses values that the statement does not use.
            self.params.truncate(bound);
            return None;
        };
        for (column, values) in equal {
            parts.push(from_files(self.equal(column, &values)));
        }
        Some(parts)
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
