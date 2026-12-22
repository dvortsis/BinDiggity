//! Repair of incomplete downloads with PAR2 data fetched from a provider.

mod support;

use bindiggity_contracts::{ContractError, FileId};
use bindiggity_engine::catalog::SqliteCatalog;
use bindiggity_engine::downloads::download_and_publish;
use bindiggity_engine::media::MediaCoordinator;
use bindiggity_engine::repair::{ProtectedState, RepairVerdict, plan_repair, repair_and_publish};
use bindiggity_engine::storage::{DestinationRoot, PrivateRootManager};
use md5::{Digest, Md5};
use rust_par2::{SliceHasher, gf, gf_simd, matrix::par2_input_constants};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use support::{Posted, Server, temp_root};

const BLOCK: usize = 40_000;

fn noise(len: usize, mut seed: u64) -> Vec<u8> {
    (0..len)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 24) as u8
        })
        .collect()
}

fn packet(set: &[u8; 16], kind: &[u8; 16], body: &[u8]) -> Vec<u8> {
    let mut rest = [set.as_slice(), kind, body].concat();
    rest.resize(rest.len().next_multiple_of(4), 0);
    let mut out = b"PAR2\0PKT".to_vec();
    out.extend_from_slice(&(32 + rest.len() as u64).to_le_bytes());
    out.extend_from_slice(&Md5::digest(&rest));
    out.extend_from_slice(&rest);
    out
}

/// Writes PAR2 files as the format describes them: an index, and one volume for each
/// number of recovery blocks in `volumes`.
fn par2(base: &str, files: &[&Posted], volumes: &[u32]) -> Vec<Posted> {
    let mut described: Vec<([u8; 16], Vec<u8>, &Posted)> = files
        .iter()
        .map(|file| {
            let head: [u8; 16] = Md5::digest(&file.data[..file.data.len().min(16_384)]).into();
            let mut identity = head.to_vec();
            identity.extend_from_slice(&(file.data.len() as u64).to_le_bytes());
            identity.extend_from_slice(file.name.as_bytes());
            let id: [u8; 16] = Md5::digest(&identity).into();
            let mut body = id.to_vec();
            body.extend_from_slice(&Md5::digest(&file.data));
            body.extend_from_slice(&identity);
            (id, body, *file)
        })
        .collect();
    described.sort_by_key(|(id, ..)| *id);
    let mut main = (BLOCK as u64).to_le_bytes().to_vec();
    main.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (id, ..) in &described {
        main.extend_from_slice(id);
    }
    let set: [u8; 16] = Md5::digest(&main).into();
    let mut index = packet(&set, b"PAR 2.0\0Main\0\0\0\0", &main);
    let mut blocks = Vec::new();
    for (id, body, file) in &described {
        index.extend(packet(&set, b"PAR 2.0\0FileDesc", body));
        let mut sums = id.to_vec();
        for data in file.data.chunks(BLOCK) {
            let sum = SliceHasher::checksum(data, BLOCK as u64);
            sums.extend_from_slice(&sum.md5);
            sums.extend_from_slice(&sum.crc32.to_le_bytes());
            let mut block = data.to_vec();
            block.resize(BLOCK, 0);
            blocks.push(block);
        }
        index.extend(packet(&set, b"PAR 2.0\0IFSC\0\0\0\0", &sums));
    }
    let constants = par2_input_constants(blocks.len());
    let inputs: Vec<&[u8]> = blocks.iter().map(Vec::as_slice).collect();
    let mut out = vec![Posted::new(&format!("{base}.par2"), index.clone(), 30_000)];
    let mut first = 0;
    for &count in volumes {
        let mut data = Vec::new();
        for exponent in first..first + count {
            let factors: Vec<u16> = constants.iter().map(|&c| gf::pow(c, exponent)).collect();
            let mut block = vec![0; BLOCK];
            gf_simd::mul_add_multi(&mut block, &inputs, &factors);
            let body = [exponent.to_le_bytes().as_slice(), &block].concat();
            data.extend(packet(&set, b"PAR 2.0\0RecvSlic", &body));
        }
        data.extend_from_slice(&index);
        let name = format!("{base}.vol{first:02}+{count:02}.par2");
        out.push(Posted::new(&name, data, 30_000));
        first += count;
    }
    out
}

struct Fixture {
    root: Arc<PrivateRootManager>,
    catalog: Arc<SqliteCatalog>,
    media: Arc<MediaCoordinator>,
    server: Server,
    files: Vec<Posted>,
}

impl Fixture {
    /// Registers `files` with IDs from 1 up and serves all of their articles except `lost`.
    async fn new(label: &str, files: Vec<Posted>, lost: &[String]) -> Self {
        let root = Arc::new(PrivateRootManager::open(&temp_root(label)).unwrap());
        let catalog = Arc::new(SqliteCatalog::open(&root.path().join("catalog")).unwrap());
        let mut articles = HashMap::new();
        for (i, file) in files.iter().enumerate() {
            file.register(root.path(), i as i64 + 1);
            articles.extend(file.articles());
        }
        for id in lost {
            assert!(articles.remove(id).is_some(), "{id}");
        }
        let server = Server::start(
            Duration::ZERO,
            Arc::new(move |id| articles.get(id).cloned()),
        )
        .await;
        let media = MediaCoordinator::new(catalog.clone(), 64 << 20, 1 << 20);
        media.attach_storage_and_pools(root.clone(), vec![Arc::new(server.pool(1, 4))]);
        Self {
            root,
            catalog,
            media,
            server,
            files,
        }
    }

    async fn download(&self, file: usize) -> Result<(), ContractError> {
        let pools = self.media.pools();
        download_and_publish(
            &self.root,
            &self.catalog,
            &[&pools[0]],
            FileId(file as i64 + 1),
            DestinationRoot::Downloads,
            &self.files[file].name,
        )
        .await
        .map(drop)
    }

    async fn repair(&self, file: usize) -> Result<(), ContractError> {
        repair_and_publish(
            &self.media,
            FileId(file as i64 + 1),
            &self.files[file].name,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .await
        .map(drop)
    }

    fn assert_published(&self, file: usize, name: &str) {
        let path = self.root.path().join("downloads").join(name);
        assert!(
            std::fs::read(path).unwrap() == self.files[file].data,
            "{name}"
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.root.path());
    }
}

fn release(volumes: &[u32]) -> Vec<Posted> {
    let mut files = vec![
        Posted::new("show.part1.rar", noise(410_123, 7), 50_000),
        Posted::new("show.part2.rar", noise(300_001, 8), 50_000),
    ];
    files.extend(par2("show", &files.iter().collect::<Vec<_>>(), volumes));
    files
}

#[tokio::test]
async fn rebuilds_missing_articles_with_the_fewest_recovery_blocks() {
    // One lost article of 50,000 bytes touches at most three blocks of 40,000.
    let files = release(&[1, 2, 4, 8]);
    let lost = [files[0].id(3), files[0].id(8)];
    let f = Fixture::new("repair", files, &lost).await;
    f.download(1).await.unwrap();
    assert!(f.download(0).await.is_err());

    let plan = plan_repair(&f.media, FileId(1)).await.unwrap();
    assert_eq!(plan.verdict, RepairVerdict::Possible);
    assert_eq!(plan.recovery_blocks, 15);
    assert_eq!(plan.files.len(), 2);
    let states: HashMap<_, _> = plan
        .files
        .iter()
        .map(|p| (p.file_id.unwrap(), (p.state, p.missing_blocks)))
        .collect();
    assert_eq!(states[&FileId(2)], (ProtectedState::Downloaded, 0));
    let missing = plan.missing_blocks;
    assert_eq!(
        states[&FileId(1)],
        (ProtectedState::PartlyDownloaded, missing)
    );
    assert!((2..=4).contains(&missing), "{missing}");

    f.repair(0).await.unwrap();
    f.assert_published(0, "show.part1.rar");
    let requested = f.server.requested();
    assert!(requested.contains(&f.files[5].id(1)));
    assert!(!requested.contains(&f.files[6].id(1)), "fetched too much");
    let left = std::fs::read_dir(f.root.path().join("downloads/.inflight")).unwrap();
    assert_eq!(left.count(), 0);

    // A finished copy that matches is left alone.
    assert!(matches!(
        f.repair(0).await,
        Err(ContractError::InvalidQuery(_))
    ));
}

#[tokio::test]
async fn completes_every_interrupted_file_of_the_set() {
    let files = release(&[8]);
    // A damaged recovery volume still supplies its other blocks.
    let lost = [files[0].id(2), files[1].id(0), files[3].id(4)];
    let f = Fixture::new("repair_set", files, &lost).await;
    assert!(f.download(0).await.is_err());
    assert!(f.download(1).await.is_err());
    f.repair(1).await.unwrap();
    f.assert_published(0, "show.part1.rar");
    f.assert_published(1, "show.part2.rar");
}

#[tokio::test]
async fn says_what_is_missing_when_repair_is_impossible() {
    let files = release(&[3]);
    let lost = [files[0].id(3)];
    let f = Fixture::new("repair_short", files, &lost).await;
    assert!(f.download(0).await.is_err());
    let plan = plan_repair(&f.media, FileId(1)).await.unwrap();
    assert_eq!(plan.verdict, RepairVerdict::NeedsDownloads);
    let error = f.repair(0).await.unwrap_err().to_string();
    assert!(
        error.contains("SourceAbsent") && error.contains("show.part2.rar"),
        "{error}"
    );
    // The parts that were downloaded are kept for the next attempt.
    f.download(1).await.unwrap();
    f.repair(0).await.unwrap();
    f.assert_published(0, "show.part1.rar");
}

#[tokio::test]
async fn keeps_a_damaged_finished_copy_and_publishes_a_repaired_one() {
    let files = release(&[3]);
    let f = Fixture::new("repair_copy", files, &[]).await;
    f.download(0).await.unwrap();
    f.download(1).await.unwrap();
    let path = f.root.path().join("downloads/show.part1.rar");
    let mut damaged = std::fs::read(&path).unwrap();
    damaged[100_000] ^= 1;
    std::fs::write(&path, &damaged).unwrap();
    f.repair(0).await.unwrap();
    assert!(std::fs::read(&path).unwrap() == damaged);
    f.assert_published(0, "show.part1.repaired.rar");
}

/// Writes a set for the reference tool to check: `par2 verify` in the printed folder.
#[test]
#[ignore = "manual interoperability check"]
fn write_sample_set() {
    let dir = std::path::PathBuf::from(std::env::var("BINDIGGITY_PAR2_OUT").unwrap());
    for file in release(&[2, 4]) {
        std::fs::write(dir.join(&file.name), &file.data).unwrap();
    }
}
