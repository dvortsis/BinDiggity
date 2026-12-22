//! Shared fixtures for `catalog` and `storage` unit tests.

use super::SqliteCatalog;
use std::path::PathBuf;

pub(crate) fn unique_temp_dir(label: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "bindiggity_b_{label}_{}_{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&base).unwrap();
    base
}

/// Seeds endpoint, group and numbering epoch 1 used by `generate_synthetic_corpus`.
pub(crate) fn seed_epoch(catalog: &SqliteCatalog) {
    catalog
        .lock()
        .unwrap()
        .conn
        .execute_batch(
            "INSERT INTO provider_endpoints(endpoint_id,name,host,port,tls_mode,role,max_connections)
             VALUES(1,'sim','127.0.0.1',563,'implicit_tls','primary',4);
             INSERT INTO newsgroups(group_id,group_name,followed) VALUES(1,'alt.binaries.test',1);
             INSERT INTO numbering_epochs(epoch_id,endpoint_id,group_id,epoch_seq,status,created_at_utc)
             VALUES(1,1,1,1,'active',1700000000);",
        )
        .unwrap();
}

pub(crate) fn count(catalog: &SqliteCatalog, sql: &str) -> i64 {
    catalog
        .lock()
        .unwrap()
        .conn
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}

pub(crate) fn open_v4_catalog(dir: &std::path::Path) -> super::ContainedCatalogHandle {
    let h = super::open_contained_catalog(dir).unwrap();
    for (version, sql) in [
        (1, include_str!("../../../../migrations/0001_init.sql")),
        (
            2,
            include_str!("../../../../migrations/0002_durable_jobs.sql"),
        ),
        (
            3,
            include_str!("../../../../migrations/0003_grouping_and_browsing.sql"),
        ),
        (
            4,
            include_str!("../../../../migrations/0004_complete_product.sql"),
        ),
    ] {
        h.conn.execute_batch(sql).unwrap();
        h.conn
            .execute(
                "INSERT INTO schema_migrations VALUES(?,'fixture',0)",
                [version],
            )
            .unwrap();
    }
    h
}

/// Adds one single-article file to the group from `seed_epoch`, posted at `1_700_000_000 + id`.
pub(crate) fn add_file(catalog: &SqliteCatalog, id: i64, content_type: &str, name: &str) {
    catalog
        .lock()
        .unwrap()
        .conn
        .execute_batch(&format!(
            "INSERT INTO articles(article_id,message_id,raw_subject) VALUES({id},'<{id}@t>','{name}');
             INSERT INTO article_locations(article_id,epoch_id,article_number,observed_at_utc)
             VALUES({id},1,{id},0);
             INSERT INTO files(file_id,content_type,display_filename,extension,normalized_sender,
                 normalized_subject,post_date_utc,known_bytes,completeness,availability,created_revision)
             VALUES({id},'{content_type}','{name}','bin','poster','{name}',1700000000+{id},1000,
                 'structurally_complete','unknown',1);
             INSERT INTO file_segments(file_id,article_id,part_number,range_start,range_end)
             VALUES({id},{id},1,0,1000);
             INSERT INTO files_fts(rowid,display_filename,normalized_subject,normalized_sender)
             VALUES({id},'{name}','{name}','poster');"
        ))
        .unwrap();
}
