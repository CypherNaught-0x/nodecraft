//! Taking many frames from a video in few FFmpeg runs: neighbouring times share one, and a video
//! played backwards is read a stretch between two keyframes at a time, held, and turned round.
use super::timeline::native::{POLL, closed, message, wait};
use super::video_frames::native::grab;
use nodecraft_media::video::{FramesRequest, MAX_FRAMES_REQUEST, NextFrame, VideoAsset, VideoError, VideoFrame, VideoService};
use std::ops::Range;

/// Times further apart than this are looked up on their own: finding a frame's keyframe is then
/// cheaper than decoding all there is in between.
const APART_US: u64 = 2_000_000;
/// The most memory a stretch of frames being turned round takes.
const HELD_BYTES: u64 = 128 * 1024 * 1024;

/// `times`, which are in order, in runs to decode together.
fn runs(times: &[u64]) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (n, time) in times.iter().enumerate() {
        let before = n.checked_sub(1).and_then(|n| times.get(n)).copied();
        match runs.last_mut() {
            Some(run) if run.len() < MAX_FRAMES_REQUEST && before.is_some_and(|b| time.checked_sub(b).is_some_and(|gap| gap <= APART_US)) => {
                run.end = n.saturating_add(1);
            }
            _ => runs.push(n..n.saturating_add(1)),
        }
    }
    runs
}

/// How many frames of `size` are held at once to turn a stretch round.
pub(super) fn held((width, height): (u32, u32)) -> u64 {
    let bytes = u64::from(width).saturating_mul(u64::from(height)).saturating_mul(4).max(1);
    (HELD_BYTES / bytes).clamp(1, MAX_FRAMES_REQUEST as u64)
}

/// The frames `0..count` in stretches of at most `most`, each beginning at one of `keys` (the
/// frames that decode on their own) wherever that can be: a stretch that begins between two makes
/// the decoder go over what comes before it again.
pub(super) fn stretches(count: u64, keys: &[u64], most: u64) -> Vec<Range<u64>> {
    let most = most.max(1);
    let mut stretches = Vec::new();
    let mut from = 0;
    while from < count {
        let limit = from.saturating_add(most).min(count);
        let key = keys.iter().copied().filter(|k| *k > from && *k <= limit).max();
        let to = if limit == count { count } else { key.unwrap_or(limit) };
        stretches.push(from..to);
        from = to;
    }
    stretches
}

/// The frames of `video` at `times`, in order, fitted within `size`, each given to `take` with its
/// place in the list. Whatever a shared run doesn't deliver is asked for on its own, which also
/// says what is wrong with it.
pub(super) fn each(
    service: &VideoService,
    video: &VideoAsset,
    times: &[u64],
    size: (u32, u32),
    cancelled: &dyn Fn() -> bool,
    mut take: impl FnMut(usize, VideoFrame) -> Result<(), String>,
) -> Result<(), String> {
    for run in runs(times) {
        let mut next = run.start;
        if run.len() > 1
            && let Some(request) = times.get(run.clone()).and_then(|t| FramesRequest::new(t.to_vec(), size.0, size.1).ok())
        {
            let mut stream = service.frames(video, request);
            loop {
                if cancelled() {
                    return Err(message(VideoError::Cancelled));
                }
                match stream.as_mut().map_err(|error| *error).and_then(|stream| stream.try_next()) {
                    Ok(NextFrame::Frame(frame)) if next < run.end => {
                        take(next, frame)?;
                        next = next.saturating_add(1);
                    }
                    Ok(NextFrame::Wait) => std::thread::sleep(POLL.min(std::time::Duration::from_millis(2))),
                    Ok(NextFrame::Frame(_) | NextFrame::End) => break,
                    Err(error) => {
                        closed(error);
                        break;
                    }
                }
            }
        }
        for n in next..run.end {
            let time = times.get(n).copied().ok_or("the frame times don't add up")?;
            take(n, grab(service, video, time, size, cancelled)?)?;
        }
    }
    Ok(())
}

/// The frames of `video`, numbered at `fps`, that decode on their own. None when they can't be
/// read: they only save time.
pub(super) fn keys(service: &VideoService, video: &VideoAsset, fps: (u32, u32), cancelled: &dyn Fn() -> bool) -> Vec<u64> {
    let times = service.keyframes(video).and_then(|job| wait(job, cancelled)).unwrap_or_default();
    let (n, d) = (u128::from(fps.0), (u128::from(fps.1) * 1_000_000).max(1));
    // The nearest: a file that counts milliseconds has a frame's start a little off.
    times.iter().filter_map(|t| u64::try_from((u128::from(*t) * n + d / 2) / d).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbouring_times_share_a_run_and_far_ones_dont() {
        let s = |n: u64| n * 1_000_000;
        assert_eq!(runs(&[0, s(1), s(3), s(6), s(7)]), vec![0..3, 3..5]);
        assert_eq!(runs(&[]), Vec::<Range<usize>>::new());
        assert_eq!(runs(&[5]), vec![0..1]);
        // The same time twice, and one out of order, which starts anew.
        assert_eq!(runs(&[s(1), s(1), 0]), vec![0..2, 2..3]);
        let many: Vec<u64> = (0..150).map(|n| n * 40_000).collect();
        assert_eq!(runs(&many), vec![0..64, 64..128, 128..150]);
    }

    #[test]
    fn stretches_cover_every_frame_once_and_begin_at_keyframes_when_they_can() {
        assert_eq!(stretches(10, &[0, 4, 8], 5), vec![0..4, 4..8, 8..10]);
        // Several short stretches between keyframes are read together.
        assert_eq!(stretches(10, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], 5), vec![0..5, 5..10]);
        // A long one is cut.
        assert_eq!(stretches(10, &[0], 4), vec![0..4, 4..8, 8..10]);
        assert_eq!(stretches(0, &[0], 4), Vec::<Range<u64>>::new());
        for (count, keys, most) in [(100, vec![], 0), (600, vec![0, 250, 500, 9999], 36), (7, vec![3, 3, 3], 64), (3, vec![0, 1, 2], 1)] {
            let all: Vec<u64> = stretches(count, &keys, most).into_iter().flatten().collect();
            assert_eq!(all, (0..count).collect::<Vec<_>>());
            assert!(stretches(count, &keys, most).iter().all(|r| r.end - r.start <= most.max(1)));
        }
    }

    #[test]
    fn what_is_held_is_bounded_by_memory() {
        assert_eq!(held((1280, 720)), 36);
        assert_eq!(held((2048, 2048)), 8);
        assert_eq!(held((16, 16)), 64);
        assert_eq!(held((0, 0)), 64);
        assert_eq!(held((u32::MAX, u32::MAX)), 1);
    }
}
