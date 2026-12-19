//! The desktop's sound, played on this computer's default output device (MS-RDPEA).
//!
//! One playback backend serves the static `RDPSND` channel (older servers, xrdp) and the
//! `AUDIO_PLAYBACK_DVC` / `AUDIO_PLAYBACK_LOSSY_DVC` dynamic channels (Windows 8 and later), as
//! IronRDP's own client does. The backend opens the device only when sound arrives; a computer
//! without one, or a device that fails, leaves the session running without sound.

use ironrdp_dvc::DrdynvcClient;
use ironrdp_rdpsnd::client::{
    Clock, DVC_CHANNEL_NAME, LOSSY_DVC_CHANNEL_NAME, Rdpsnd, RdpsndClientHandler, RdpsndDvcState,
};
use ironrdp_rdpsnd::pdu::{AudioFormat, AudioFormatFlags, PitchPdu, VolumePdu};
use ironrdp_rdpsnd_native::cpal::RdpsndBackend;
use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The backend, shared by the static and the dynamic channels (only one carries sound at a time).
#[derive(Debug, Clone)]
pub struct Playback {
    backend: Arc<Mutex<RdpsndBackend>>,
    /// The backend's own list, which never changes: `get_formats` hands out a borrow.
    formats: Arc<[AudioFormat]>,
}

impl Playback {
    pub fn new() -> Self {
        let backend = RdpsndBackend::new();
        let formats = backend.get_formats().into();
        Self { backend: Arc::new(Mutex::new(backend)), formats }
    }

    fn with<T>(&self, f: impl FnOnce(&mut RdpsndBackend) -> T) -> T {
        f(&mut self.backend.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Registers the dynamic audio channels on `dynamic`.
    pub fn dynamic(&self, dynamic: DrdynvcClient) -> DrdynvcClient {
        let state = RdpsndDvcState::new(Box::new(self.clone())).with_clock(clock());
        let lossy = state.clone();
        dynamic
            .with_dynamic_channel_factory(DVC_CHANNEL_NAME, move || state.channel())
            .with_dynamic_channel_factory(LOSSY_DVC_CHANNEL_NAME, move || lossy.lossy_channel())
    }

    /// The static `RDPSND` channel.
    pub fn channel(&self) -> Rdpsnd {
        Rdpsnd::new(Box::new(self.clone())).with_clock(clock())
    }
}

/// Time since the channel opened, so wave confirmations tell the server how long sound waited.
fn clock() -> Clock {
    let start = Instant::now();
    Box::new(move || start.elapsed())
}

impl RdpsndClientHandler for Playback {
    fn get_flags(&self) -> AudioFormatFlags {
        self.with(|b| b.get_flags())
    }

    fn get_formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    fn choose_formats(&self, server_formats: &[AudioFormat]) -> Vec<AudioFormat> {
        self.with(|b| b.choose_formats(server_formats))
    }

    fn wave(&mut self, format: &AudioFormat, ts: u32, data: Cow<'_, [u8]>) {
        self.with(|b| b.wave(format, ts, data));
    }

    fn playback_latency(&self) -> Duration {
        self.with(|b| b.playback_latency())
    }

    fn set_volume(&mut self, volume: VolumePdu) {
        self.with(|b| b.set_volume(volume));
    }

    fn set_pitch(&mut self, pitch: PitchPdu) {
        self.with(|b| b.set_pitch(pitch));
    }

    fn close(&mut self) {
        self.with(RdpsndBackend::close);
    }
}

/// The channel a desktop records this computer's default microphone through (MS-RDPEAI), with
/// IronRDP's own capture backend: it opens the microphone only when a program on the desktop
/// starts recording, and lets go of it when that stops. What it records goes to `out`, for the
/// session to send.
pub fn microphone(out: tokio::sync::mpsc::UnboundedSender<Vec<ironrdp_svc::SvcMessage>>) -> ironrdp_rdpeai::client::RdpeaiClient {
    let backend = ironrdp_rdpsnd_native::RdpeaiCaptureBackend::new();
    ironrdp_rdpeai::client::RdpeaiClient::new(
        Box::new(backend),
        Box::new(move |_channel, messages| out.send(messages).map_err(|_| ironrdp_pdu::pdu_other_err!("the session ended"))),
    )
}
