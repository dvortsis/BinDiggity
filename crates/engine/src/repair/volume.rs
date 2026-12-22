//! Copies recovery blocks out of PAR2 volumes into a scratch file, so a repair never holds
//! them all in memory.

use super::{Task, persistence, resource_pressure};
use crate::media::MediaReader;
use crate::storage::pio;
use bindiggity_contracts::ContractError;
use md5::{Digest, Md5};
use std::fs::File;
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"PAR2\0PKT";
const RECOVERY_TYPE: &[u8; 16] = b"PAR 2.0\0RecvSlic";
const HEADER: usize = 64;
const CHUNK: usize = 1024 * 1024;
/// Step over unreadable stretches, small enough to lose little beyond a missing article.
const SKIP: u64 = 64 * 1024;
/// Steps in a row that may fail before the volume is given up.
const MAX_SKIPS: usize = 64;
/// Exponents repeat after this many, and a repeated one adds nothing.
const EXPONENT_LIMIT: u32 = 65_535;

/// Recovery blocks in a scratch file, one after another.
pub(super) struct RecoveryBlocks {
    pub file: Arc<File>,
    pub block_size: u64,
    pub exponents: Vec<u32>,
}

async fn read_exact(
    reader: &MediaReader,
    mut at: u64,
    mut buf: &mut [u8],
) -> Result<(), ContractError> {
    while !buf.is_empty() {
        let bytes = reader.read_at(at, buf.len()).await?;
        if bytes.is_empty() {
            return Err(persistence("recovery file ends early"));
        }
        let (head, rest) = buf.split_at_mut(bytes.len());
        head.copy_from_slice(&bytes);
        at += bytes.len() as u64;
        buf = rest;
    }
    Ok(())
}

impl RecoveryBlocks {
    /// Adds the blocks of one volume until `wanted` are held in total. Damaged and
    /// missing stretches of the volume are stepped over.
    pub async fn read_volume(
        &mut self,
        reader: &MediaReader,
        set_id: &[u8; 16],
        wanted: usize,
        task: &mut Task<'_>,
    ) -> Result<(), ContractError> {
        let length = reader.len();
        let mut at = 0u64;
        let mut last_error = None;
        let mut skipped = 0;
        while self.exponents.len() < wanted && at + HEADER as u64 <= length {
            task.check()?;
            let mut header = [0; HEADER];
            if let Err(err) = read_exact(reader, at, &mut header).await {
                last_error = Some(err);
                skipped += 1;
                if skipped > MAX_SKIPS {
                    break;
                }
                at += SKIP;
                continue;
            }
            skipped = 0;
            let packet = u64::from_le_bytes(header[8..16].try_into().expect("eight bytes"));
            let plausible = &header[..8] == MAGIC
                && packet >= HEADER as u64
                && packet.is_multiple_of(4)
                && at.checked_add(packet).is_some_and(|end| end <= length);
            if !plausible {
                at = next_packet(reader, at + 1).await;
                continue;
            }
            if &header[32..48] == set_id
                && &header[48..64] == RECOVERY_TYPE
                && packet == HEADER as u64 + 4 + self.block_size
            {
                match self.copy_block(reader, at, &header, task).await {
                    Ok(true) => {}
                    Ok(false) => {
                        at = next_packet(reader, at + 1).await;
                        continue;
                    }
                    Err(CopyError::Source(err)) => last_error = Some(err),
                    Err(CopyError::Fatal(err)) => return Err(err),
                }
            }
            at += packet;
        }
        match last_error {
            Some(err) if self.exponents.len() < wanted => Err(err),
            _ => Ok(()),
        }
    }

    /// Returns false when the packet's own checksum does not match.
    async fn copy_block(
        &mut self,
        reader: &MediaReader,
        packet_at: u64,
        header: &[u8; HEADER],
        task: &mut Task<'_>,
    ) -> Result<bool, CopyError> {
        let mut exponent = [0; 4];
        let mut from = packet_at + HEADER as u64;
        read_exact(reader, from, &mut exponent)
            .await
            .map_err(CopyError::Source)?;
        from += 4;
        let number = u32::from_le_bytes(exponent);
        if number >= EXPONENT_LIMIT || self.exponents.contains(&number) {
            return Ok(true);
        }
        let mut hash = Md5::new();
        hash.update(&header[32..64]);
        hash.update(exponent);
        let base = self.exponents.len() as u64 * self.block_size;
        let mut done = 0;
        while done < self.block_size {
            task.check().map_err(CopyError::Fatal)?;
            let want = (self.block_size - done).min(CHUNK as u64) as usize;
            let bytes = reader
                .read_at(from + done, want)
                .await
                .map_err(CopyError::Source)?;
            if bytes.is_empty() {
                return Err(CopyError::Source(persistence("recovery file ends early")));
            }
            hash.update(&bytes);
            pio::write_all_at(&self.file, &bytes, base + done)
                .map_err(|e| CopyError::Fatal(resource_pressure(e)))?;
            done += bytes.len() as u64;
            task.advance(bytes.len() as u64);
        }
        if hash.finalize()[..] != header[16..32] {
            return Ok(false);
        }
        self.exponents.push(number);
        Ok(true)
    }
}

enum CopyError {
    /// The volume could not be read here; others may still help.
    Source(ContractError),
    Fatal(ContractError),
}

/// Start of the next packet at or after `at`, or the end of the file.
async fn next_packet(reader: &MediaReader, mut at: u64) -> u64 {
    let finder = memchr::memmem::Finder::new(MAGIC);
    let mut window: Vec<u8> = Vec::new();
    while at < reader.len() {
        // The kept tail finds a marker that spans two reads.
        let Ok(bytes) = reader.read_at(at, CHUNK).await else {
            return at + SKIP;
        };
        if bytes.is_empty() {
            break;
        }
        let kept = window.len() as u64;
        window.extend_from_slice(&bytes);
        if let Some(found) = finder.find(&window) {
            return at - kept + found as u64;
        }
        at += bytes.len() as u64;
        window.drain(..window.len().saturating_sub(MAGIC.len() - 1));
    }
    reader.len()
}
