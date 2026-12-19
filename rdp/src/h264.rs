//! H.264 decoding for the graphics pipeline, with what the system has; xtermium ships no codec.
//!
//! - Windows: Media Foundation's decoder.
//! - macOS: VideoToolbox (videotoolbox.rs).
//! - Linux: Cisco's OpenH264 as the distribution packages it (`libopenh264`), loaded if it's there.
//!
//! Without one (a Windows N edition, no `libopenh264`) the server is told so and sends RemoteFX,
//! ClearCodec and planar pictures, as before.

use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::decode::H264Decoder;

/// The graphics pipeline's events: none are needed, the session takes its picture.
struct Gfx;
impl GraphicsPipelineHandler for Gfx {}

/// The graphics pipeline's channel, with H.264 when this computer can decode it.
pub fn channel() -> GraphicsPipelineClient {
    // The first decoder says whether H.264 is offered at all; more come if the server encodes
    // several surfaces, each a stream of its own.
    // `XTERMIUM_RDP_NO_H264` leaves H.264 out, to compare a server's other codecs with it.
    let decoder = || if std::env::var_os("XTERMIUM_RDP_NO_H264").is_some() { None } else { decoder() };
    GraphicsPipelineClient::new(Box::new(Gfx), decoder())
        .with_h264_decoder_factory(Box::new(decoder))
        .with_progressive_tile_executor(Box::new(EveryCore))
}

/// A region's RemoteFX progressive tiles decoded on every core (rayon's pool, one thread per
/// core or as many as Settings › Defaults › Remote desktop › Processor threads says, kept
/// between frames): full-motion video from GNOME or Windows without H.264. A few tiles, a
/// blinking cursor's, stay on this thread: handing them over costs more than decoding them.
struct EveryCore;
impl ironrdp_graphics::progressive::TileExecutor for EveryCore {
    fn run(&self, jobs: &mut [ironrdp_graphics::progressive::TileJob<'_>]) {
        use rayon::prelude::*;
        if jobs.len() >= 8 {
            jobs.par_iter_mut().with_min_len(4).for_each(|job| job.run());
        }
    }
}

#[cfg(windows)]
fn decoder() -> Option<Box<dyn H264Decoder>> {
    use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};
    Some(Box::new(MediaFoundationH264Decoder::new(YuvMatrix::Bt709Full).ok()?))
}

#[cfg(target_os = "macos")]
fn decoder() -> Option<Box<dyn H264Decoder>> {
    Some(Box::new(crate::videotoolbox::Decoder::default()))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn decoder() -> Option<Box<dyn H264Decoder>> {
    Some(Box::new(openh264::Decoder::new()?))
}

#[cfg(not(any(windows, target_os = "macos")))]
mod openh264 {
    use ironrdp_egfx::decode::{DecodedFrame, DecoderError, DecoderResult, H264Decoder, Yuv420Frame};
    use openh264::OpenH264API;
    use openh264::formats::YUVSource;

    /// The versions the decoder's interface is the same in: 2.6 and 2.7 (Ubuntu 26.04, Debian 13,
    /// Fedora, Arch), 2.3 to 2.5 (Ubuntu 24.04, Debian 12), 2.2 (Ubuntu 22.04).
    const LIBRARIES: [&str; 3] = ["libopenh264.so.8", "libopenh264.so.7", "libopenh264.so.6"];

    pub struct Decoder {
        decoder: openh264::decoder::Decoder,
        annex_b: Vec<u8>,
    }

    impl Decoder {
        pub fn new() -> Option<Self> {
            LIBRARIES.iter().find_map(|name| {
                // SAFETY: the system's own library, under a name that stands for an interface
                // the bindings match (LIBRARIES). IronRDP's loader takes only the files Cisco
                // built, by their hash, so never a distribution's.
                let api = unsafe { OpenH264API::from_blob_path_unchecked(name) }.ok()?;
                // Fedora's stand-in for the library (noopenh264) loads, then fails here.
                let decoder = openh264::decoder::Decoder::with_api_config(api, Default::default()).ok()?;
                Some(Self { decoder, annex_b: vec![] })
            })
        }
    }

    impl H264Decoder for Decoder {
        fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
            Ok(self.decode_yuv420(data)?.to_rgba())
        }

        fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
            let mut out = Yuv420Frame::default();
            self.decode_yuv420_into(data, &mut out)?;
            Ok(out)
        }

        fn decode_yuv420_into(&mut self, data: &[u8], out: &mut Yuv420Frame) -> DecoderResult<()> {
            let annex_b = if ironrdp_egfx::pdu::is_avc_format(data) {
                ironrdp_egfx::pdu::avc_to_annex_b_into(data, &mut self.annex_b);
                &self.annex_b
            } else {
                data
            };
            let yuv = self
                .decoder
                .decode(annex_b)
                .map_err(|e| DecoderError::new("OpenH264", e))?
                .ok_or_else(|| DecoderError::msg("OpenH264 gave no picture"))?;
            let (w, h) = yuv.dimensions();
            let (y, u, v) = yuv.strides();
            let (Ok(w), Ok(h)) = (u16::try_from(w), u16::try_from(h)) else {
                return Err(DecoderError::msg("the H.264 picture is too large"));
            };
            if u != v {
                return Err(DecoderError::msg("the H.264 picture's chroma planes differ in stride"));
            }
            out.refill(w, h, yuv.y(), y, yuv.u(), yuv.v(), u)
        }

        fn supports_yuv420(&self) -> bool {
            true
        }

        fn reset(&mut self) {
            if let Some(fresh) = Self::new() {
                *self = fresh;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Three pictures of a ramp (luma 40 + x/2 + 8n, Cb 60 + x, Cr 200 - y, in the chroma planes'
    /// own pixels), once marked as limited range and once as full: this system's decoder must
    /// give the samples as they were encoded, both times. The height isn't a multiple of 16, so
    /// the picture is cropped too.
    #[test]
    fn this_system_decodes_h264() {
        let Some(mut decoder) = super::decoder() else {
            // Linux without libopenh264, a Windows N edition.
            eprintln!("no H.264 decoder on this system: nothing tested");
            return;
        };
        for stream in [&include_bytes!("../testdata/ramp-tv.h264")[..], include_bytes!("../testdata/ramp-pc.h264")] {
            decoder.reset();
            // Each picture starts with an access unit delimiter.
            let mut starts: Vec<usize> = stream.windows(5).enumerate().filter(|(_, w)| *w == [0, 0, 0, 1, 9]).map(|(i, _)| i).collect();
            assert_eq!(starts.len(), 3);
            starts.push(stream.len());
            for (n, at) in starts.windows(2).enumerate() {
                let picture = decoder.decode_yuv420(&stream[at[0]..at[1]]).expect("a picture");
                assert!(picture.width() >= 320 && picture.height() >= 180);
                for (x, y) in [(8, 8), (100, 60), (150, 85), (300, 170)] {
                    let near = |plane: &str, got: u8, want: usize| {
                        assert!(got.abs_diff(want as u8) <= 4, "picture {n}, {plane} at {x},{y}: {got}, not {want}");
                    };
                    near("luma", picture.luma_row(y).unwrap()[x], 40 + x / 2 + 8 * n);
                    let (x, y) = (x / 2, y / 2);
                    near("Cb", picture.u_row(y).unwrap()[x], 60 + x);
                    near("Cr", picture.v_row(y).unwrap()[x], 200 - y);
                }
            }
        }
    }
}
