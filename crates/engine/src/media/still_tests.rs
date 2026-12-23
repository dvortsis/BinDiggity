use super::super::playback::{MediaInfo, RunningStream, StreamRecipe};
use super::*;
use std::sync::Mutex;

/// Finds a picture only for the listed requests.
struct Engine {
    duration_ms: Option<u64>,
    finds: Option<(u64, bool)>,
    asked: Mutex<Vec<(u64, bool)>>,
}

impl PlaybackEngine for Engine {
    fn describe(&self) -> &str {
        "Scripted engine"
    }
    fn inspect(&self, _: &MediaInput, _: Duration) -> Result<MediaInfo, ContractError> {
        Ok(MediaInfo {
            duration_ms: self.duration_ms,
            ..Default::default()
        })
    }
    fn keyframe_before(
        &self,
        _: &MediaInput,
        _: &MediaInfo,
        _: u64,
        _: Duration,
    ) -> Result<u64, ContractError> {
        unreachable!()
    }
    fn still(
        &self,
        _: &MediaInput,
        skip_ms: u64,
        key_pictures: bool,
        _: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        self.asked.lock().unwrap().push((skip_ms, key_pictures));
        Ok(match self.finds == Some((skip_ms, key_pictures)) {
            true => b"\xff\xd8\xff\xe0".to_vec(),
            false => Vec::new(),
        })
    }
    fn subtitles(
        &self,
        _: &MediaInput,
        _: Option<u32>,
        _: Duration,
    ) -> Result<Vec<u8>, ContractError> {
        unreachable!()
    }
    fn stream(
        &self,
        _: &MediaInput,
        _: &MediaInfo,
        _: StreamRecipe,
        _: u64,
    ) -> Result<RunningStream, ContractError> {
        unreachable!()
    }
}

#[test]
fn the_picture_comes_from_after_the_opening_when_there_is_one() {
    let input = MediaInput::Memory(Arc::default());
    for (duration_ms, complete, finds, asked) in [
        (Some(100_000), true, Some((10_000, true)), 1),
        (Some(7_200_000), true, Some((60_000, false)), 2),
        // The length says nothing about how much of it was fetched.
        (Some(7_200_000), false, Some((5_000, true)), 1),
        (None, true, Some((0, false)), 3),
        (None, false, None, 3),
    ] {
        let engine = Engine {
            duration_ms,
            finds,
            asked: Mutex::default(),
        };
        let still = make_still(&engine, &input, complete);
        assert_eq!(still.is_ok(), finds.is_some());
        assert_eq!(engine.asked.lock().unwrap().len(), asked);
    }
}

fn mp4_box(kind: &[u8; 4], len: usize) -> Vec<u8> {
    let mut data = (len as u32).to_be_bytes().to_vec();
    data.extend_from_slice(kind);
    data.resize(len, 0);
    data
}

#[test]
fn the_end_of_an_mp4_index_is_found_in_the_first_bytes() {
    let head = mp4_box(b"ftyp", 24);
    let first = [head.clone(), mp4_box(b"free", 8), mp4_box(b"moov", 500)].concat();
    assert_eq!(index_end(&first), Some(532));
    assert_eq!(index_end(&first[..100]), Some(532));

    let mut last = [head.clone(), 5_000_000u32.to_be_bytes().to_vec()].concat();
    last.extend_from_slice(b"mdat");
    assert_eq!(index_end(&last), Some(5_000_024));
    let mut long = [head.clone(), 1u32.to_be_bytes().to_vec()].concat();
    long.extend_from_slice(b"mdat");
    long.extend_from_slice(&(1u64 << 33).to_be_bytes());
    assert_eq!(index_end(&long), Some((1 << 33) + 24));
    let open = [head, vec![0; 4], b"mdat".to_vec()].concat();
    assert_eq!(index_end(&open), Some(u64::MAX));

    assert_eq!(index_end(b"\x1a\x45\xdf\xa3 matroska"), None);
    assert_eq!(index_end(b""), None);
}
