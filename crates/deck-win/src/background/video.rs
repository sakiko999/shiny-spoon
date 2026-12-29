//! Keep playback on the UI thread. The decoder's event handler only marks the
//! session it belongs to, even if WinRT delivers an event after unsubscription.
use crate::win_util::file_uri;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use windows::core::{Result, HSTRING};
use windows::Foundation::{Size, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlayer, MediaPlayerFailedEventArgs, MediaPlayerSurface};
use windows::UI::Composition::{Compositor, ICompositionSurface};

#[derive(Default)]
struct FailureSignal(Arc<AtomicBool>);

impl FailureSignal {
    fn handler(&self) -> TypedEventHandler<MediaPlayer, MediaPlayerFailedEventArgs> {
        let failed = self.0.clone();
        TypedEventHandler::new(move |_, _| {
            failed.store(true, Ordering::Release);
            Ok(())
        })
    }

    fn failed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn record(&self, result: Result<()>) {
        if result.is_err() {
            self.0.store(true, Ordering::Release);
        }
    }
}

pub(super) struct VideoSession {
    player: MediaPlayer,
    surface: Option<MediaPlayerSurface>,
    signal: FailureSignal,
    token: Option<i64>,
}

impl VideoSession {
    pub(super) fn open(
        path: &str,
        muted: bool,
        size: Size,
        compositor: &Compositor,
    ) -> Result<(Self, ICompositionSurface)> {
        let uri = Uri::CreateUri(&HSTRING::from(file_uri(path)))?;
        let source = MediaSource::CreateFromUri(&uri)?;
        let mut video = Self {
            player: MediaPlayer::new()?,
            surface: None,
            signal: FailureSignal::default(),
            token: None,
        };
        let player = &video.player;
        // Subscribe before SetSource can start opening the file. The session
        // owns cleanup even if obtaining the surface or brush fails later.
        video.token = Some(player.MediaFailed(&video.signal.handler())?);
        player.SetAutoPlay(false)?;
        player.SetIsLoopingEnabled(true)?;
        player.SetIsMuted(muted)?;
        player.SetSource(&source)?;
        player.SetSurfaceSize(size)?;
        let surface = player.GetSurface(compositor)?;
        let composition_surface = surface.CompositionSurface()?;
        video.surface = Some(surface);
        Ok((video, composition_surface))
    }

    pub(super) fn failed(&self) -> bool {
        self.signal.failed()
    }

    pub(super) fn set_visible(&self, visible: bool) {
        if !self.failed() {
            self.signal.record(if visible {
                self.player.Play()
            } else {
                self.player.Pause()
            });
        }
    }
}

impl Drop for VideoSession {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            let _ = self.player.RemoveMediaFailed(token);
        }
        let _ = self.player.Pause();
        if let Some(surface) = self.surface.take() {
            let _ = surface.Close();
        }
        let _ = self.player.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_winrt_failure_callback_cannot_mark_a_replacement_video() {
        let old = FailureSignal::default();
        let delayed = old.handler();
        let current = FailureSignal::default();
        assert!(!old.failed() && !current.failed());
        delayed.Invoke(None, None).unwrap();
        assert!(old.failed());
        drop(old);
        delayed.Invoke(None, None).unwrap();
        assert!(!current.failed());
        current.handler().Invoke(None, None).unwrap();
        assert!(current.failed());
    }

    #[test]
    fn synchronous_errors_and_failed_playback_stay_failed_until_replacement() {
        let signal = FailureSignal::default();
        signal.record(Ok(()));
        assert!(!signal.failed());
        signal.record(Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_FAIL,
        )));
        assert!(signal.failed());
        signal.record(Ok(()));
        assert!(signal.failed());
        assert!(!FailureSignal::default().failed());
    }
}
