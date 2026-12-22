//! Checksum verification and the Reed-Solomon arithmetic. Everything here blocks, and runs
//! in column stripes so that memory stays bounded whatever the block size.

use super::discover::Protected;
use super::volume::RecoveryBlocks;
use super::{Shared, persistence, resource_pressure};
use crate::storage::pio;
use bindiggity_contracts::ContractError;
use md5::{Digest, Md5};
use rust_par2::matrix::{GfMatrix, par2_input_constants};
use rust_par2::{SliceHasher, gf, gf_simd};
use std::fs::File;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

const READ_CHUNK: usize = 1024 * 1024;
/// Memory for recovery rows, results and input together.
const STRIPE_BUDGET: usize = 128 * 1024 * 1024;
const MIN_STRIPE: usize = 4096;
/// Input blocks combined into every row at once while the row is in the CPU cache.
const BATCH: usize = 32;

fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(16))
}

/// Position of a block in its file: offset and real length without padding.
fn span(file: &Protected, block: usize, block_size: u64) -> (u64, u64) {
    let offset = block as u64 * block_size;
    (offset, (file.info.size - offset).min(block_size))
}

/// Finds the blocks whose bytes on disk match the recovery set's checksums.
/// `sources` holds the file to read for each protected file, if there is one.
pub(super) fn verify_blocks(
    files: &[Protected],
    sources: &[Option<Arc<File>>],
    block_size: u64,
    total: usize,
    shared: &Shared,
) -> Result<Vec<bool>, ContractError> {
    let blocks: Vec<(usize, usize)> = files
        .iter()
        .enumerate()
        .filter(|(i, _)| sources[*i].is_some())
        .flat_map(|(i, f)| (0..f.blocks).map(move |b| (i, b)))
        .collect();
    let good: Vec<AtomicU8> = (0..total).map(|_| AtomicU8::new(0)).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..workers().min(blocks.len()) {
            scope.spawn(|| {
                let mut buf = vec![0; READ_CHUNK];
                while !shared.stopped()
                    && let Some(&(index, block)) = blocks.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let file = &files[index];
                    let source = sources[index].as_deref().expect("filtered above");
                    let (mut at, mut left) = span(file, block, block_size);
                    let mut hash = SliceHasher::new(block_size);
                    while left > 0 {
                        let n = left.min(buf.len() as u64) as usize;
                        if pio::read_exact_at(source, &mut buf[..n], at).is_err() {
                            break;
                        }
                        hash.update(&buf[..n]);
                        at += n as u64;
                        left -= n as u64;
                    }
                    if left == 0 && hash.finish() == file.info.slices[block] {
                        good[file.first_block + block].store(1, Ordering::Relaxed);
                    }
                    shared.advance(span(file, block, block_size).1);
                }
            });
        }
    });
    shared.check()?;
    Ok(good.into_iter().map(|b| b.into_inner() == 1).collect())
}

/// Chooses as many recovery blocks as there are missing ones and inverts their equations.
/// A few combinations are unsolvable by design of the format, so others are tried.
fn choose_rows(
    recovery: &RecoveryBlocks,
    constants: &[u16],
    missing: &[usize],
) -> Result<(Vec<usize>, GfMatrix), ContractError> {
    let needed = missing.len();
    let mut order: Vec<usize> = (0..recovery.exponents.len()).collect();
    order.sort_by_key(|&row| recovery.exponents[row]);
    for skip in 0..=order.len().saturating_sub(needed) {
        let rows = order.get(skip..skip + needed).unwrap_or_default();
        if rows.len() < needed {
            break;
        }
        let mut equations = GfMatrix::zeros(needed, needed);
        for (e, &row) in rows.iter().enumerate() {
            for (j, &block) in missing.iter().enumerate() {
                equations.set(e, j, gf::pow(constants[block], recovery.exponents[row]));
            }
        }
        if let Some(inverse) = equations.invert() {
            return Ok((rows.to_vec(), inverse));
        }
    }
    Err(persistence(
        "SourceAbsent: the recovery blocks found cannot be combined to repair this damage",
    ))
}

/// Applies `work` to every item, sharing them out over the CPU cores.
fn parallel<T: Send>(items: &mut [T], work: impl Fn(usize, &mut T) + Sync) {
    let share = items.len().div_ceil(workers()).max(1);
    std::thread::scope(|scope| {
        for (group, chunk) in items.chunks_mut(share).enumerate() {
            let work = &work;
            scope.spawn(move || {
                for (i, item) in chunk.iter_mut().enumerate() {
                    work(group * share + i, item);
                }
            });
        }
    });
}

pub(super) struct Rebuild<'a> {
    pub files: &'a [Protected],
    pub sources: &'a [Option<Arc<File>>],
    /// Where to write rebuilt blocks, for the files that are wanted.
    pub outputs: &'a [Option<Arc<File>>],
    pub good: &'a [bool],
    pub recovery: &'a RecoveryBlocks,
}

/// Computes the missing blocks of the wanted files and writes them into place.
pub(super) fn rebuild(job: &Rebuild<'_>, shared: &Shared) -> Result<(), ContractError> {
    let block_size = job.recovery.block_size;
    let constants = par2_input_constants(job.good.len());
    let missing: Vec<usize> = (0..job.good.len()).filter(|&b| !job.good[b]).collect();
    // Position of every block: file, block within the file.
    let place: Vec<(usize, usize)> = job
        .files
        .iter()
        .enumerate()
        .flat_map(|(i, f)| (0..f.blocks).map(move |b| (i, b)))
        .collect();
    let present: Vec<usize> = (0..job.good.len()).filter(|&b| job.good[b]).collect();
    let wanted: Vec<usize> = (0..missing.len())
        .filter(|&j| job.outputs[place[missing[j]].0].is_some())
        .collect();
    let (rows, inverse) = choose_rows(job.recovery, &constants, &missing)?;

    let buffers = rows.len() + wanted.len() + BATCH;
    let stripe = (STRIPE_BUDGET / buffers / 64 * 64).max(MIN_STRIPE);
    let stripe = u64::try_from(stripe).unwrap_or(u64::MAX).min(block_size);
    let mut from = 0;
    while from < block_size {
        let len = stripe.min(block_size - from) as usize;
        let mut sums: Vec<Vec<u8>> = Vec::with_capacity(rows.len());
        for &row in &rows {
            let mut sum = vec![0; len];
            pio::read_exact_at(&job.recovery.file, &mut sum, row as u64 * block_size + from)
                .map_err(persistence)?;
            sums.push(sum);
        }
        let mut input = vec![vec![0; len]; BATCH.min(present.len())];
        for batch in present.chunks(BATCH) {
            shared.check()?;
            for (buf, &block) in input.iter_mut().zip(batch) {
                let (index, local) = place[block];
                let (offset, real) = span(&job.files[index], local, block_size);
                let have = real.saturating_sub(from).min(len as u64) as usize;
                buf[have..].fill(0);
                let source = job.sources[index]
                    .as_deref()
                    .ok_or_else(|| persistence("verified block without a source"))?;
                pio::read_exact_at(source, &mut buf[..have], offset + from).map_err(persistence)?;
                shared.advance(have as u64);
            }
            let data: Vec<&[u8]> = input[..batch.len()].iter().map(Vec::as_slice).collect();
            parallel(&mut sums, |e, sum| {
                let exponent = job.recovery.exponents[rows[e]];
                let factors: Vec<u16> = batch
                    .iter()
                    .map(|&block| gf::pow(constants[block], exponent))
                    .collect();
                gf_simd::mul_add_multi(sum, &data, &factors);
            });
        }
        drop(input);
        shared.check()?;
        let sums: Vec<&[u8]> = sums.iter().map(Vec::as_slice).collect();
        let mut results = vec![vec![0; len]; wanted.len()];
        parallel(&mut results, |k, result| {
            let factors: Vec<u16> = (0..rows.len()).map(|e| inverse.get(wanted[k], e)).collect();
            gf_simd::mul_add_multi(result, &sums, &factors);
        });
        for (result, &j) in results.iter().zip(&wanted) {
            let (index, local) = place[missing[j]];
            let (offset, real) = span(&job.files[index], local, block_size);
            let have = real.saturating_sub(from).min(len as u64) as usize;
            let output = job.outputs[index].as_deref().expect("filtered above");
            pio::write_all_at(output, &result[..have], offset + from).map_err(resource_pressure)?;
        }
        from += len as u64;
    }
    Ok(())
}

pub(super) struct FileDigest {
    pub md5: [u8; 16],
    pub blake3_hex: String,
    pub crc32: u32,
}

pub(super) fn digest_file(
    file: &File,
    size: u64,
    shared: &Shared,
) -> Result<FileDigest, ContractError> {
    let (mut md5, mut blake, mut crc) =
        (Md5::new(), blake3::Hasher::new(), crc32fast::Hasher::new());
    let mut buf = vec![0; READ_CHUNK];
    let mut at = 0;
    while at < size {
        shared.check()?;
        let n = (size - at).min(buf.len() as u64) as usize;
        pio::read_exact_at(file, &mut buf[..n], at).map_err(persistence)?;
        let chunk = &buf[..n];
        md5.update(chunk);
        blake.update(chunk);
        crc.update(chunk);
        at += n as u64;
        shared.advance(n as u64);
    }
    Ok(FileDigest {
        md5: md5.finalize().into(),
        blake3_hex: blake.finalize().to_hex().to_string(),
        crc32: crc.finalize(),
    })
}

pub(super) fn copy_file(
    from: &File,
    to: &File,
    size: u64,
    shared: &Shared,
) -> Result<(), ContractError> {
    let mut buf = vec![0; READ_CHUNK];
    let size = size.min(from.metadata().map_err(persistence)?.len());
    let mut at = 0;
    while at < size {
        shared.check()?;
        let n = (size - at).min(buf.len() as u64) as usize;
        pio::read_exact_at(from, &mut buf[..n], at).map_err(persistence)?;
        pio::write_all_at(to, &buf[..n], at).map_err(resource_pressure)?;
        at += n as u64;
    }
    Ok(())
}
