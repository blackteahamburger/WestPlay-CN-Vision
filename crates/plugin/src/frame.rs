//! Frames from the WestPlay app.
//!
//! The app publishes frames in a shared texture (see `westplay-shared`). We open it by name, and copy each
//! new frame into a local texture under the texture's keyed mutex. The local copy is what the screens
//! use, so a frame we could not pick up in time (contention) simply means showing the previous one.

use std::sync::atomic::Ordering;
use std::sync::atomic::AtomicU64;

use westplay_shared::{FRAME_HEIGHT, FRAME_KEY, SCREEN_WIDTH, frame_texture_name};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Device1,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIKeyedMutex};
use windows::core::{HSTRING, Interface};

use crate::{bridge, log};

/// One immutable sample for every screen bound during a game frame.
pub struct Frame<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub generation: u32,
    pub version: u64,
}

#[derive(Default)]
pub struct FrameSource {
    generation: u32,
    shared: Option<(ID3D11Texture2D, IDXGIKeyedMutex)>,
    local: Option<ID3D11Texture2D>,
    last_sequence: u64,
    sampled: Option<u64>,
    retry_after: u64,
    has_frame: bool,
}

/// The frame probe's counters (`d3d`'s present probe): frames picked up, takes that found the mutex held
/// (nothing new to show this frame), and the time the render thread spent inside [`FrameSource::update`].
static PROBE_PICKED: AtomicU64 = AtomicU64::new(0);
static PROBE_MISSED: AtomicU64 = AtomicU64::new(0);
static PROBE_NS: AtomicU64 = AtomicU64::new(0);

/// The counters since the last call, and the time inside `update`: taken by the present probe once a window.
pub fn take_probe() -> (u64, u64, u64) {
    (
        PROBE_PICKED.swap(0, Ordering::Relaxed),
        PROBE_MISSED.swap(0, Ordering::Relaxed),
        PROBE_NS.swap(0, Ordering::Relaxed),
    )
}

impl FrameSource {
    /// Picks up a new frame if the app published one. Returns the latest frame (B8G8R8A8, typeless) and a
    /// version that changes with every new frame, or `None` when the app is not running or has not
    /// delivered a frame yet.
    ///
    /// # Safety
    /// On the game's render thread, with its live device and immediate context.
    pub unsafe fn update(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        game_frame: u64,
    ) -> Option<Frame<'_>> {
        // A new app frame can arrive between two binds within one present.
        // Sample once so all mirrors draw exactly the same version.
        if self.sampled != Some(game_frame) {
            self.sampled = Some(game_frame);
            let at = std::time::Instant::now();
            // SAFETY: called on the render thread with its live device and immediate context.
            if unsafe { self.update_inner(device, context) }.is_none() {
                self.has_frame = false;
            }
            PROBE_NS.fetch_add(at.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
        if !self.has_frame {
            return None;
        }
        Some(Frame {
            texture: self.local.as_ref()?,
            generation: self.generation,
            version: self.last_sequence,
        })
    }

    /// [`Self::update`]'s body, so that the probe times it whole.
    unsafe fn update_inner(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
    ) -> Option<()> {
        unsafe {
            let host = &bridge::get()?.host;
            if !bridge::host_alive() {
                return None;
            }

            let generation = host.frame_generation.load(Ordering::Acquire);
            if generation == 0 {
                return None;
            }
            // During a capture restart the new handle can temporarily be unavailable.
            // Retry without waiting on the render thread or opening it for every mirror.
            let frame = self.sampled.unwrap_or_default();
            if self.should_open(generation, frame) {
                self.retry_after = frame.saturating_add(60);
                self.open(device, generation);
            }

            let (shared, mutex) = self.shared.as_ref()?;
            let local = self.local.as_ref()?;
            let sequence = host.frame_seq.load(Ordering::Acquire);
            if sequence != self.last_sequence {
                // Zero timeout: never stall the game's render thread. `AcquireSync` reports a timeout as a
                // success code, so compare the raw HRESULT.
                let acquired = (Interface::vtable(mutex).AcquireSync)(mutex.as_raw(), FRAME_KEY, 0);
                if acquired.0 == 0 {
                    if host.frame_generation.load(Ordering::Acquire) != generation {
                        let _ = mutex.ReleaseSync(FRAME_KEY);
                        return None;
                    }
                    context.CopyResource(local, shared);
                    let _ = mutex.ReleaseSync(FRAME_KEY);
                    self.last_sequence = sequence;
                    self.has_frame = true;
                    PROBE_PICKED.fetch_add(1, Ordering::Relaxed);
                } else {
                    // The app was mid-copy: this frame shows the previous one (the probe counts it).
                    PROBE_MISSED.fetch_add(1, Ordering::Relaxed);
                }
            }
            Some(())
        }
    }

    fn should_open(&self, generation: u32, frame: u64) -> bool {
        generation != self.generation || (self.shared.is_none() && frame >= self.retry_after)
    }

    /// # Safety
    /// As [`Self::update`]: the game's live device, on its render thread.
    unsafe fn open(&mut self, device: &ID3D11Device, generation: u32) {
        // SAFETY: the game's live device (the caller's contract).
        unsafe {
            self.generation = generation;
            self.shared = None;
            self.local = None;
            self.has_frame = false;
            self.last_sequence = 0;
            match self.try_open(device, generation) {
                Ok(()) => log!("frame: opened shared texture generation {generation}"),
                Err(e) => log!("frame: cannot open shared texture generation {generation}: {e}"),
            }
        }
    }

    /// # Safety
    /// As [`Self::update`]: the game's live device, on its render thread.
    unsafe fn try_open(&mut self, device: &ID3D11Device, generation: u32) -> windows::core::Result<()> {
        // SAFETY: the game's live device (the caller's contract); the descriptions are locals, and the shared texture
        // is refused unless it's the frame the screens are made for.
        unsafe {
            let device1: ID3D11Device1 = device.cast()?;
            let name = HSTRING::from(frame_texture_name(generation));
            let shared: ID3D11Texture2D =
                device1.OpenSharedResourceByName(&name, (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0)?;
            let mutex: IDXGIKeyedMutex = shared.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            shared.GetDesc(&mut desc);
            // The controller and cluster must exactly fill the texture.
            if let Err(problem) = frame_fits(desc.Width, desc.Height, desc.Format, desc.SampleDesc.Count) {
                return Err(windows::core::Error::new(E_INVALIDARG, format!("refused: {problem}")));
            }

            // Typeless so it can be copied into the screen texture, which the game loads as B8G8R8A8 sRGB (the
            // app's pixels are sRGB-encoded, so the game's sampling decodes them correctly).
            let local_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut local = None;
            device.CreateTexture2D(&local_desc, None, Some(&mut local))?;
            let local = local.ok_or_else(windows::core::Error::empty)?;
            self.shared = Some((shared, mutex));
            self.local = Some(local);
            Ok(())
        }
    }
}

fn frame_fits(width: u32, height: u32, format: DXGI_FORMAT, samples: u32) -> Result<(), String> {
    if (width, height) != (SCREEN_WIDTH, FRAME_HEIGHT) {
        return Err(format!("{width} x {height}, not {SCREEN_WIDTH} x {FRAME_HEIGHT}"));
    }
    if format != DXGI_FORMAT_B8G8R8A8_UNORM {
        return Err(format!("format {}, not B8G8R8A8", format.0));
    }
    if samples != 1 {
        return Err(format!("{samples} samples, not one"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

    #[test]
    fn a_failed_open_retries_without_blocking_a_new_generation() {
        let s = FrameSource { generation: 12, retry_after: 170, ..Default::default() };
        assert!(!s.should_open(12, 169));
        assert!(s.should_open(12, 170));
        assert!(s.should_open(13, 111));
    }

    #[test]
    fn takes_only_the_frames_the_screens_are_made_for() {
        let format = DXGI_FORMAT_B8G8R8A8_UNORM;
        assert_eq!(frame_fits(SCREEN_WIDTH, FRAME_HEIGHT, format, 1), Ok(()));
        // The dev host at another size: larger would overrun the screen, smaller would leave it short.
        assert!(frame_fits(1920, 1080, format, 1).is_err());
        assert!(frame_fits(800, 480, format, 1).is_err());
        // The frame before the cluster's: one page only.
        assert!(frame_fits(SCREEN_WIDTH, westplay_shared::SCREEN_HEIGHT, format, 1).is_err());
        assert!(frame_fits(SCREEN_WIDTH, FRAME_HEIGHT + 1, format, 1).is_err());
        assert!(frame_fits(SCREEN_WIDTH, FRAME_HEIGHT, DXGI_FORMAT_R8G8B8A8_UNORM, 1).is_err());
        assert!(frame_fits(SCREEN_WIDTH, FRAME_HEIGHT, format, 4).is_err());
    }
}
