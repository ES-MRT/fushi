//! Video frames and HEIF pictures with the decoders Malaysia's wallpaper ships: ferricast's demuxers (MP4, MOV,
//! Matroska, WebM) and software decoders (H.264 through OpenH264, HEVC, VP8, VP9, AV1), and libheif. They parse
//! untrusted files, so they run only as Fushi's hidden `--media` subcommand inside BK's thumbnail sandbox
//! (docs/linux-integration.md §4), under its memory cap and timeout.

use std::fs;
use std::io::Write;
use std::path::Path;

use ferricast_core::{
    BackendId, BackendSelection, CapturedFrame, Codec, CodecResult, DecoderConfig, EncodedFrame,
    FrameMemory, GpuPreference, PixelFormat, RawFrame, RuntimeFallback, VideoDecoder, YuvColour,
    YuvMatrix,
};
use ferricast_decoder::{Av1Decoder, H264Decoder, H265Decoder, Vp8Decoder, Vp9Decoder};
use ferricast_demuxer::{Demuxer, VideoStream};
use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};

use super::frames::{self, Frame, Layout};

// As the picture path's: past this a header of 40000×40000 would need gigabytes.
const MAX_PIXELS: u64 = 64 << 20;
// A hostile file that asks for gigabytes fails in the sandbox, not in the app.
const MEMORY: libc::rlim_t = 2 << 30;
// shortcut: Finder's movie thumbnail is a frame from early on; this takes the first at one second, or a tenth of a
// shorter movie, past a black fade-in. Read the movie's poster time when one carries it.
const FRAME_AT_US: u64 = 1_000_000;

/// The sandboxed side of `platform::MEDIA`, given the arguments after it: its exit code.
pub fn run(arguments: &[String]) -> i32 {
    let limit = libc::rlimit {
        rlim_cur: MEMORY,
        rlim_max: MEMORY,
    };
    // SAFETY: `limit` is a valid rlimit that outlives the call.
    let _ = unsafe { libc::setrlimit(libc::RLIMIT_AS, &limit) };
    let done = match arguments {
        [kind, input, pixels, out] if kind == "frame" || kind == "heif" => {
            let Ok(pixels) = pixels.parse() else {
                return 2;
            };
            let picture = match kind.as_str() {
                "frame" => video_frame(Path::new(input), pixels),
                _ => heif(Path::new(input), pixels),
            };
            picture.and_then(|png| fs::write(out, png).ok()).is_some()
        }
        [kind, input, pixels, start] if kind == "play" => {
            let (Ok(pixels), Ok(start)) = (pixels.parse(), start.parse()) else {
                return 2;
            };
            play(Path::new(input), pixels, start).is_some()
        }
        _ => return 2,
    };
    if done { 0 } else { 1 }
}

// The frame at FRAME_AT_US, or a tenth into a shorter movie, as a PNG.
fn video_frame(input: &Path, pixels: u32) -> Option<Vec<u8>> {
    let mut video = Video::open(input)?;
    let at = video
        .stream
        .duration_us
        .map_or(0, |duration| FRAME_AT_US.min(duration / 10));
    let mut found = None;
    video.frames_from(at, |frame, matrix| {
        found = picture(&frame, matrix, pixels);
        false
    });
    let (width, height, rgba) = found?;
    Some(frames::png(width, height, &rgba))
}

// Frames from `start` at about `pixels` wide, each a 16-byte header (width, height, its time in microseconds, all
// little-endian) and its RGBA, until the movie ends or the reader goes.
fn play(input: &Path, pixels: u32, start: u64) -> Option<()> {
    let mut video = Video::open(input)?;
    let mut out = std::io::stdout().lock();
    // The movie's length leads, so the scrubber knows it before the first frame.
    out.write_all(&video.stream.duration_us.unwrap_or(0).to_le_bytes())
        .ok()?;
    video.frames_from(start, |frame, matrix| {
        let Some((width, height, rgba)) = picture(&frame, matrix, pixels) else {
            return false;
        };
        let mut header = [0; 16];
        header[..4].copy_from_slice(&width.to_le_bytes());
        header[4..8].copy_from_slice(&height.to_le_bytes());
        header[8..].copy_from_slice(&frame.timestamp_us.to_le_bytes());
        out.write_all(&header).is_ok() && out.write_all(&rgba).is_ok()
    });
    Some(())
}

fn picture(frame: &RawFrame, matrix: &[[f32; 4]; 3], pixels: u32) -> Option<(u32, u32, Vec<u8>)> {
    let layout = match frame.format {
        PixelFormat::Nv12 => Layout::Nv12,
        PixelFormat::P010 => Layout::P010,
        PixelFormat::I420 => Layout::I420,
        PixelFormat::Rgba => Layout::Rgba,
        PixelFormat::Bgra => Layout::Bgra,
    };
    let size = frames::fit((frame.width, frame.height), pixels);
    let source = Frame {
        layout,
        data: &frame.data,
        width: frame.width,
        height: frame.height,
        stride: frame.stride,
    };
    Some((size.0, size.1, frames::rgba(&source, matrix, size)?))
}

// HEIF's primary image (an iPhone's HEIC) as a PNG.
fn heif(input: &Path, pixels: u32) -> Option<Vec<u8>> {
    let context = HeifContext::read_from_file(input.to_str()?).ok()?;
    let handle = context.primary_image_handle().ok()?;
    if u64::from(handle.width()) * u64::from(handle.height()) > MAX_PIXELS {
        return None;
    }
    let image = LibHeif::new()
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None)
        .ok()?;
    let plane = image.planes().interleaved?;
    let source = Frame {
        layout: Layout::Rgba,
        data: plane.data,
        width: plane.width,
        height: plane.height,
        stride: plane.stride as u32,
    };
    let size = frames::fit((plane.width, plane.height), pixels);
    let rgba = frames::rgba(&source, &frames::matrix((0.0, 0.0), true), size)?;
    Some(frames::png(size.0, size.1, &rgba))
}

struct Video {
    demuxer: Demuxer,
    stream: VideoStream,
    decoder: Decoder,
}

impl Video {
    fn open(input: &Path) -> Option<Self> {
        let demuxer = Demuxer::open(input).ok()?;
        let stream = demuxer.video()?.clone();
        if u64::from(stream.width) * u64::from(stream.height) > MAX_PIXELS {
            return None;
        }
        let decoder = Decoder::open(&stream).ok()?;
        Some(Self {
            demuxer,
            stream,
            decoder,
        })
    }

    // Decodes from the keyframe at or before `start` and hands `each` every frame from `start` on, until it returns
    // false or the movie ends.
    fn frames_from(&mut self, start: u64, mut each: impl FnMut(RawFrame, &[[f32; 4]; 3]) -> bool) {
        if start > 0 && self.demuxer.seek(start).is_err() {
            return;
        }
        let height = self.stream.height as usize;
        let colour = self
            .stream
            .colour
            .map_or_else(|| YuvColour::guess(height), |colour| colour.yuv(height));
        let weights = match colour.matrix {
            YuvMatrix::Bt601 => (0.299, 0.114),
            YuvMatrix::Bt709 => (0.2126, 0.0722),
            YuvMatrix::Bt2020 => (0.2627, 0.0593),
        };
        let matrix = frames::matrix(weights, colour.range.is_full());
        let mut hand = |frame: CapturedFrame| {
            let Ok(frame) = frame.into_cpu() else {
                return true;
            };
            frame.timestamp_us < start || each(frame, &matrix)
        };
        loop {
            let Ok(Some(packet)) = self.demuxer.next_frame() else {
                for frame in self.decoder.flush().unwrap_or_default() {
                    if !hand(frame) {
                        return;
                    }
                }
                return;
            };
            match self.decoder.decode(packet) {
                Ok(Some(frame)) => {
                    if !hand(frame) {
                        return;
                    }
                }
                Ok(None) => {}
                Err(_) => return,
            }
        }
    }
}

// ferricast's software decoders, as its player opens them for local files.
enum Decoder {
    H264(H264Decoder),
    H265(H265Decoder),
    Vp8(Box<Vp8Decoder>),
    Vp9(Box<Vp9Decoder>),
    Av1(Av1Decoder),
}

impl Decoder {
    fn open(stream: &VideoStream) -> CodecResult<Self> {
        let backend = match stream.codec {
            Codec::H264 => BackendId::OpenH264,
            Codec::H265 => BackendId::RustHevc,
            Codec::Vp8 => BackendId::RustVp8,
            Codec::Vp9 => BackendId::RustVp9,
            Codec::Av1 => BackendId::Rav1d,
        };
        let config = DecoderConfig {
            gpu: GpuPreference::Auto,
            hdr: stream.hdr,
            memory: FrameMemory::Cpu,
            codec: stream.codec,
            width: stream.width,
            height: stream.height,
            pixel_format: PixelFormat::P010,
            low_latency: false,
            colour: stream.colour,
            backend: BackendSelection::Ordered {
                backends: vec![backend],
                runtime_fallback: RuntimeFallback::Disabled,
            },
        };
        Ok(match stream.codec {
            Codec::H264 => Self::H264(configured(&config)?),
            Codec::H265 => Self::H265(configured(&config)?),
            Codec::Vp8 => Self::Vp8(Box::new(configured(&config)?)),
            Codec::Vp9 => Self::Vp9(Box::new(configured(&config)?)),
            Codec::Av1 => Self::Av1(configured(&config)?),
        })
    }

    fn decode(&mut self, packet: EncodedFrame) -> CodecResult<Option<CapturedFrame>> {
        match self {
            Self::H264(decoder) => decoder.decode(packet),
            Self::H265(decoder) => decoder.decode(packet),
            Self::Vp8(decoder) => decoder.decode(packet),
            Self::Vp9(decoder) => decoder.decode(packet),
            Self::Av1(decoder) => decoder.decode(packet),
        }
    }

    fn flush(&mut self) -> CodecResult<Vec<CapturedFrame>> {
        match self {
            Self::H264(decoder) => decoder.flush(),
            Self::H265(decoder) => decoder.flush(),
            Self::Vp8(decoder) => decoder.flush(),
            Self::Vp9(decoder) => decoder.flush(),
            Self::Av1(decoder) => decoder.flush(),
        }
    }
}

fn configured<D: VideoDecoder + Default>(config: &DecoderConfig) -> CodecResult<D> {
    let mut decoder = D::default();
    decoder.configure(config)?;
    Ok(decoder)
}
