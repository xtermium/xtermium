//! What Windows plays: the default output, read back (WASAPI loopback).
use super::TICK;
use std::time::Duration;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::Result;

pub struct Capture {
    outputs: IMMDeviceEnumerator,
    /// The output it listens to.
    ours: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    rate: f32,
    channels: usize,
    bits: u16,
    ticks: u32,
}

/// The default output, by the name Windows tells it apart by.
fn output(outputs: &IMMDeviceEnumerator) -> Result<(IMMDevice, String)> {
    unsafe {
        let device = outputs.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id = device.GetId()?;
        let name = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as _));
        Ok((device, name))
    }
}

impl Capture {
    pub fn open() -> std::result::Result<Capture, String> {
        Self::start().map_err(|e| e.message())
    }

    fn start() -> Result<Capture> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let outputs: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (device, ours) = output(&outputs)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let (rate, channels, bits) = ((*format).nSamplesPerSec as f32, (*format).nChannels as usize, (*format).wBitsPerSample);
            let made = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, format, None);
            CoTaskMemFree(Some(format as _));
            made?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Capture { outputs, ours, client, capture, rate, channels, bits, ticks: 0 })
        }
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }

    pub fn read(&mut self, heard: &mut Vec<f32>) -> std::result::Result<bool, String> {
        std::thread::sleep(Duration::from_secs_f32(TICK));
        self.take(heard).map_err(|e| e.message())
    }

    fn take(&mut self, heard: &mut Vec<f32>) -> Result<bool> {
        self.ticks += 1;
        if self.ticks.is_multiple_of(120) && output(&self.outputs)?.1 != self.ours {
            return Ok(false);
        }
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                // The mix is 32-bit floats on every Windows since Vista.
                if self.bits == 32 && flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                    let all = std::slice::from_raw_parts(data as *const f32, frames as usize * self.channels);
                    heard.extend(all.chunks_exact(self.channels).map(|frame| frame.iter().sum::<f32>() / self.channels as f32));
                } else {
                    heard.resize(heard.len() + frames as usize, 0.0);
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(true)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}
