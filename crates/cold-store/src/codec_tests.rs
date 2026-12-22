use super::*;
use crate::cf::Family;

fn round_trip<T: Codec + std::fmt::Debug + Eq>(value: T) {
    assert_eq!(T::decode(&value.encode()).unwrap(), value);
}

#[test]
fn family_names_and_wire_pairs() {
    assert_eq!(
        Family::DATA.map(Family::name),
        [
            "cf_mid",
            "cf_art",
            "cf_loc",
            "cf_loc_by_id",
            "cf_loc_override",
            "cf_art_loc",
            "cf_seg",
            "cf_art_seg",
            "cf_unpromoted",
            "cf_stage",
        ]
    );
    let mid = RawBytes(b"<Case@Example>".to_vec());
    assert_eq!(mid.encode(), b"<Case@Example>");
    assert_ne!(mid.encode(), RawBytes(b"<case@Example>".to_vec()).encode());
    round_trip(mid);
    round_trip(u64::MAX);
    round_trip(Article {
        message_id: None,
        raw_subject: vec![0, 0xff],
        sender_id: Some(42),
        raw_sender: Some(vec![]),
        post_date_utc: Some(i64::MIN),
        post_date_raw: None,
        declared_bytes: Some(u64::MAX),
        flags: u32::MAX,
    });
    round_trip(LocationKey {
        epoch_id: 5,
        article_number: 256,
    });
    round_trip(Location {
        location_id: 1,
        article_id: 2,
        observed_at_utc: -3,
    });
    round_trip(LocationOverride {
        raw_subject: Some(vec![]),
        raw_sender: None,
        post_date_utc: None,
        post_date_raw: Some(vec![0xfe, 0]),
        declared_bytes: None,
        flags: 1,
    });
    round_trip(ArticleLocationKey {
        article_id: 7,
        location_id: 1,
    });
    round_trip(SegmentKey {
        file_id: 99,
        variant_id: 1,
        part_number: u64::MAX,
    });
    for (flag, byte) in [
        (Crc32Valid::Unknown, 0),
        (Crc32Valid::Invalid, 1),
        (Crc32Valid::Valid, 2),
    ] {
        let segment = Segment {
            segment_id: 1,
            article_id: 3,
            range_start: -1,
            range_end: i64::MAX,
            crc32_valid: flag,
        };
        assert_eq!(segment.encode().len(), 33);
        assert_eq!(segment.encode()[32], byte);
        round_trip(segment);
    }
    round_trip(ArticleSegmentKey {
        article_id: 7,
        segment_id: 3,
    });
    round_trip(Unpromoted {
        article_id: 5,
        location_id: 3,
        declared_bytes: -1,
    });
    let stage = RawBytes(vec![0, 1, 0xff, 0]);
    assert_eq!(stage.encode(), [0, 1, 0xff, 0]);
    round_trip(stage);
}

#[test]
fn fixed_width_components_compare_numerically() {
    assert_eq!(0x0102_0304_0506_0708u64.encode(), [1, 2, 3, 4, 5, 6, 7, 8]);
    let values = [0, 1, 255, 256, i64::MAX as u64, u64::MAX];
    for &a in &values {
        for &b in &values {
            let cmp = a.cmp(&b);
            let key = |n| {
                LocationKey {
                    epoch_id: 99,
                    article_number: n,
                }
                .encode()
            };
            assert_eq!(key(a).cmp(&key(b)), cmp);
            assert_eq!(key(a).len(), 16);
            let seg = |n| {
                SegmentKey {
                    file_id: 8,
                    variant_id: n,
                    part_number: 1,
                }
                .encode()
            };
            assert_eq!(seg(a).cmp(&seg(b)), cmp);
            assert_eq!(seg(a).len(), 24);
        }
    }
    assert!(
        LocationKey {
            epoch_id: 255,
            article_number: u64::MAX
        }
        .encode()
            < LocationKey {
                epoch_id: 256,
                article_number: 0
            }
            .encode()
    );
}

#[test]
fn unpromoted_sorts_epoch_newest_first_null_last_then_file() {
    let mut previous = None;
    for epoch_id in [255, 256] {
        for date in [
            Some(i64::MAX),
            Some(1),
            Some(0),
            Some(-1),
            Some(i64::MIN),
            None,
        ] {
            for file_id in [1, 256] {
                let key = UnpromotedKey {
                    epoch_id,
                    post_date_utc: date,
                    file_id,
                };
                let wire = key.encode();
                assert_eq!(wire.len(), 25);
                assert_eq!(wire[8], u8::from(date.is_none()));
                if let Some(last) = previous {
                    assert!(last < wire);
                }
                previous = Some(wire);
                round_trip(key);
            }
        }
    }
}

#[test]
fn rejects_malformed_persisted_records() {
    assert!(Vec::<u8>::decode(&u64::MAX.to_be_bytes()).is_err());
    assert!(Option::<u64>::decode(&[2]).is_err());
    assert!(Option::<u64>::decode(&[1, 0]).is_err());
    assert!(LocationKey::decode(&[0; 15]).is_err());
    assert!(LocationKey::decode(&[0; 17]).is_err());
    assert!(Crc32Valid::decode(&[3]).is_err());
    let mut key = [0; 25];
    key[8] = 1;
    key[16] = 1;
    assert!(UnpromotedKey::decode(&key).is_err());
}
