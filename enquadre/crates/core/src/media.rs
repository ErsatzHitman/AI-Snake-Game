//! Bindings to the `media` package: the two sounds, their queue, and HDR tone mapping.

use crate::raw::{Sink, Trap, call, collected};
use std::{ffi::c_void, time::Duration};

unsafe extern "C" {
    fn enq_media_cue(done: bool, sink: Sink, context: *mut c_void);
    fn enq_media_wav_duration_us(wav: *const u8, len: usize) -> u64;
    fn enq_media_queue_new() -> u64;
    fn enq_media_queue_free(handle: u64) -> bool;
    fn enq_media_queue_push(handle: u64, done: bool) -> bool;
    fn enq_media_queue_next(handle: u64, now_us: u64, wait_us: *mut u64) -> i32;
    fn enq_media_queue_finish(handle: u64, done: bool, started_us: u64, now_us: u64, plays_on: bool, playing_us: u64) -> bool;
    fn enq_media_queue_is_idle(handle: u64) -> bool;
    fn enq_media_queue_flush(handle: u64, now_us: u64) -> u64;
    fn enq_media_tonemap(
        src: *const u8, src_len: usize, src_row_pitch: u64, tex_w: u32, tex_h: u32, rotation: u32, sdr_scale: f32,
        desktop_left: i32, desktop_top: i32, desktop_width: u32, desktop_height: u32,
        monitor_left: i32, monitor_top: i32, monitor_width: u32, monitor_height: u32,
        bgra: bool, dst: *mut u8, dst_len: usize,
    ) -> bool;
}

/// Bytes before the first sample of a [`Cue::wav`], for a player that takes raw PCM.
pub const WAV_HEADER: usize = 44;
pub const SAMPLE_RATE: u32 = 48_000;
/// The longest to wait at exit until the queue is idle, before [`Queue::flush`].
pub const FLUSH_LIMIT: Duration = Duration::from_millis(600);

/// Which capture cue to play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    /// Short mechanical shutter click when a capture region is confirmed.
    Shutter,
    /// Short mechanical chord when a copy or save finishes.
    Done,
}

impl Cue {
    /// The cue as a 48 kHz 16-bit stereo WAV file. It takes a while, so keep the result.
    pub fn wav(self) -> Result<Vec<u8>, Trap> {
        let ((), wav) = collected(|sink, context| unsafe { enq_media_cue(self == Cue::Done, sink, context) })?;
        Ok(wav)
    }
}

/// How long the file of [`Cue::wav`] plays.
pub fn wav_duration(wav: &[u8]) -> Result<Duration, Trap> {
    call(|| unsafe { enq_media_wav_duration_us(wav.as_ptr(), wav.len()) }).map(Duration::from_micros)
}

fn us(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

/// The order and spacing of queued cues. Every `now` is a time since any fixed moment.
pub struct Queue(u64);

impl Queue {
    pub fn new() -> Result<Self, Trap> {
        call(|| unsafe { enq_media_queue_new() }).map(Self)
    }

    /// Adds a cue, pushing out the oldest of more than four.
    pub fn push(&mut self, cue: Cue) -> Result<(), Trap> {
        call(|| unsafe { enq_media_queue_push(self.0, cue == Cue::Done) }).map(drop)
    }

    /// Takes the next cue and how long to wait before playing it.
    pub fn next(&mut self, now: Duration) -> Result<Option<(Cue, Duration)>, Trap> {
        let mut wait = 0;
        let cue = match call(|| unsafe { enq_media_queue_next(self.0, us(now), &mut wait) })? {
            1 => Cue::Shutter,
            2 => Cue::Done,
            _ => return Ok(None),
        };
        Ok(Some((cue, Duration::from_micros(wait))))
    }

    /// The player took `cue` between `started` and `now`. `playing` is how long it goes on in the
    /// background, or `None` when the player waited for the end.
    pub fn finish(&mut self, cue: Cue, started: Duration, now: Duration, playing: Option<Duration>) -> Result<(), Trap> {
        let playing_us = us(playing.unwrap_or_default());
        call(|| unsafe { enq_media_queue_finish(self.0, cue == Cue::Done, us(started), us(now), playing.is_some(), playing_us) }).map(drop)
    }

    /// Whether nothing is queued or between [`Queue::next`] and [`Queue::finish`].
    pub fn is_idle(&mut self) -> Result<bool, Trap> {
        call(|| unsafe { enq_media_queue_is_idle(self.0) })
    }

    /// How much longer to wait at exit for the last cue to end. A second call answers zero.
    pub fn flush(&mut self, now: Duration) -> Result<Duration, Trap> {
        call(|| unsafe { enq_media_queue_flush(self.0, us(now)) }).map(Duration::from_micros)
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_media_queue_free(self.0) });
    }
}

/// How DXGI reports the output's scanout orientation relative to upright desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Identity,
    Rotate90,
    Rotate180,
    Rotate270,
}

/// The byte order of the image written to. A Windows DIB is BGRA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channels {
    Rgba,
    Bgra,
}

/// Where one monitor lies on the virtual desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetRegion {
    pub desktop_left: i32,
    pub desktop_top: i32,
    pub desktop_width: u32,
    pub desktop_height: u32,
    pub monitor_left: i32,
    pub monitor_top: i32,
    pub monitor_width: u32,
    pub monitor_height: u32,
}

/// A mapped `DXGI_FORMAT_R16G16B16A16_FLOAT` texture.
#[derive(Clone, Copy, Debug)]
pub struct Texture<'a> {
    pub bytes: &'a [u8],
    /// Bytes from one row to the next.
    pub row_pitch: usize,
    pub width: u32,
    pub height: u32,
    pub rotation: Rotation,
}

/// Tone-maps an HDR monitor's texture into its rectangle of `desktop`, the image of the whole
/// virtual desktop. `sdr_scale` is the SDR white level over 80 nits. `Ok(false)` means the sizes
/// don't match and nothing was written.
pub fn tonemap_scrgb(texture: Texture, sdr_scale: f32, region: TargetRegion, channels: Channels, desktop: &mut [u8]) -> Result<bool, Trap> {
    let (src, dst) = (texture.bytes, desktop);
    call(|| unsafe {
        enq_media_tonemap(
            src.as_ptr(), src.len(), texture.row_pitch as u64, texture.width, texture.height, texture.rotation as u32, sdr_scale,
            region.desktop_left, region.desktop_top, region.desktop_width, region.desktop_height,
            region.monitor_left, region.monitor_top, region.monitor_width, region.monitor_height,
            channels == Channels::Bgra, dst.as_mut_ptr(), dst.len(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn media_cues_are_wav_files() {
        for (cue, len) in [(Cue::Shutter, 30_832), (Cue::Done, 41_456)] {
            let wav = cue.wav().unwrap();
            assert_eq!((wav.len(), &wav[..4], &wav[8..16]), (len, &b"RIFF"[..], &b"WAVEfmt "[..]));
            let frames = (len - WAV_HEADER) as u64 / 4;
            assert_eq!(wav_duration(&wav).unwrap(), Duration::from_micros(frames * 1_000_000 / u64::from(SAMPLE_RATE)));
        }
        assert_eq!(wav_duration(&[]).unwrap(), Duration::ZERO);
    }

    #[test]
    fn media_queue_spaces_cues_on_another_thread() {
        let mut queue = Queue::new().unwrap();
        assert!(queue.is_idle().unwrap());
        assert_eq!(queue.next(MS).unwrap(), None);
        queue.push(Cue::Shutter).unwrap();
        queue.push(Cue::Done).unwrap();
        std::thread::spawn(move || {
            assert_eq!(queue.next(MS).unwrap(), Some((Cue::Shutter, Duration::ZERO)));
            assert!(!queue.is_idle().unwrap());
            queue.finish(Cue::Shutter, MS, 2 * MS, Some(160 * MS)).unwrap();
            assert_eq!(queue.next(41 * MS).unwrap(), Some((Cue::Done, 60 * MS)));
            queue.finish(Cue::Done, 101 * MS, 102 * MS, Some(Duration::MAX)).unwrap();
            assert_eq!(queue.flush(102 * MS).unwrap(), FLUSH_LIMIT);
            assert_eq!(queue.flush(102 * MS).unwrap(), Duration::ZERO);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn media_tonemap_writes_the_monitor_only() {
        // One red FP16 pixel on the right of a 2x1 desktop.
        let red = [0x00, 0x3c, 0, 0, 0, 0, 0x00, 0x3c];
        let texture = Texture { bytes: &red, row_pitch: 8, width: 1, height: 1, rotation: Rotation::Rotate270 };
        let region = TargetRegion {
            desktop_left: -1, desktop_top: 0, desktop_width: 2, desktop_height: 1,
            monitor_left: 0, monitor_top: 0, monitor_width: 1, monitor_height: 1,
        };
        let mut dst = [42; 8];
        assert!(tonemap_scrgb(texture, 1., region, Channels::Bgra, &mut dst).unwrap());
        assert_eq!(dst, [42, 42, 42, 42, 0, 0, 255, 255]);
        assert!(tonemap_scrgb(texture, 1., region, Channels::Rgba, &mut dst).unwrap());
        assert_eq!(dst, [42, 42, 42, 42, 255, 0, 0, 255]);
        assert!(!tonemap_scrgb(texture, f32::NAN, region, Channels::Rgba, &mut dst).unwrap());
        assert!(!tonemap_scrgb(texture, 1., region, Channels::Rgba, &mut dst[..4]).unwrap());
        assert!(!tonemap_scrgb(texture, 1., region, Channels::Rgba, &mut []).unwrap());
        assert!(!tonemap_scrgb(Texture { bytes: &[], ..texture }, 1., region, Channels::Rgba, &mut dst).unwrap());
    }
}
