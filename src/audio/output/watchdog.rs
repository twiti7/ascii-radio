use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    None,
    ReopenAudio,
    SystemWakeRecover,
}

/// Tracks audio callback liveness and wall-clock jumps to detect OS sleep/hibernation
/// or invalidated audio devices (e.g. WASAPI `AUDCLNT_E_DEVICE_INVALIDATED`).
pub struct OutputWatchdog {
    last_cb_ticks: u64,
    stalled_polls: u32,
    had_audio_device: bool,
    retry_cooldown_polls: u32,
    retry_backoff_polls: u32,
    last_wall_time: SystemTime,
}

impl OutputWatchdog {
    const STALL_THRESHOLD_POLLS: u32 = 6;
    const WAKE_JUMP_THRESHOLD: Duration = Duration::from_secs(10);
    const INITIAL_RETRY_POLLS: u32 = 4;
    const MAX_RETRY_POLLS: u32 = 12;

    pub fn new(now_wall: SystemTime, device_available: bool, initial_cb_ticks: u64) -> Self {
        Self {
            last_cb_ticks: initial_cb_ticks,
            stalled_polls: 0,
            had_audio_device: device_available,
            retry_cooldown_polls: 0,
            retry_backoff_polls: Self::INITIAL_RETRY_POLLS,
            last_wall_time: now_wall,
        }
    }

    pub fn poll(
        &mut self,
        now_wall: SystemTime,
        device_available: bool,
        stream_error: bool,
        cb_ticks: u64,
        playback_active: bool,
    ) -> RecoveryAction {
        let wake_jump = now_wall
            .duration_since(self.last_wall_time)
            .map(|d| d >= Self::WAKE_JUMP_THRESHOLD)
            .unwrap_or(false);
        self.last_wall_time = now_wall;

        if wake_jump {
            self.stalled_polls = 0;
            self.retry_cooldown_polls = 0;
            self.retry_backoff_polls = Self::INITIAL_RETRY_POLLS;
            return RecoveryAction::SystemWakeRecover;
        }

        if device_available {
            self.had_audio_device = true;
            self.retry_cooldown_polls = 0;
            self.retry_backoff_polls = Self::INITIAL_RETRY_POLLS;

            if stream_error {
                self.stalled_polls = 0;
                self.last_cb_ticks = cb_ticks;
                return RecoveryAction::ReopenAudio;
            }

            if cb_ticks != self.last_cb_ticks {
                self.last_cb_ticks = cb_ticks;
                self.stalled_polls = 0;
                return RecoveryAction::None;
            }

            self.stalled_polls += 1;
            if self.stalled_polls >= Self::STALL_THRESHOLD_POLLS {
                self.stalled_polls = 0;
                return RecoveryAction::ReopenAudio;
            }
            RecoveryAction::None
        } else {
            if !self.had_audio_device && !playback_active {
                return RecoveryAction::None;
            }
            if self.retry_cooldown_polls > 0 {
                self.retry_cooldown_polls -= 1;
                return RecoveryAction::None;
            }
            self.retry_cooldown_polls = self.retry_backoff_polls;
            self.retry_backoff_polls = (self.retry_backoff_polls * 2).min(Self::MAX_RETRY_POLLS);
            RecoveryAction::ReopenAudio
        }
    }

    pub fn record_reopen_result(&mut self, ok: bool, cb_ticks: u64) {
        self.last_cb_ticks = cb_ticks;
        self.stalled_polls = 0;
        if ok {
            self.had_audio_device = true;
            self.retry_cooldown_polls = 0;
            self.retry_backoff_polls = Self::INITIAL_RETRY_POLLS;
        } else {
            self.retry_cooldown_polls = self.retry_backoff_polls;
            self.retry_backoff_polls = (self.retry_backoff_polls * 2).min(Self::MAX_RETRY_POLLS);
        }
    }
}
