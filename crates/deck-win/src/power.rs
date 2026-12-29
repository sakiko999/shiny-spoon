//! Power and session inputs for the animated background. Displaying the
//! overlay must not bypass a pause requested by another source.
use windows::core::PWSTR;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::RemoteDesktop::{
    WTSClientProtocolType, WTSFreeMemory, WTSQuerySessionInformationW, WTS_CURRENT_SESSION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Local,
    Remote,
    Disconnected,
}

impl Connection {
    fn current() -> Self {
        // SM_REMOTESESSION can report local for a remote graphics session.
        let mut buffer = PWSTR::null();
        let mut len = 0;
        let protocol = unsafe {
            if WTSQuerySessionInformationW(
                None,
                WTS_CURRENT_SESSION,
                WTSClientProtocolType,
                &mut buffer,
                &mut len,
            )
            .is_ok()
                && !buffer.is_null()
            {
                let value = (len >= 2).then(|| buffer.0.read_unaligned());
                WTSFreeMemory(buffer.0.cast());
                value
            } else {
                None
            }
        };
        let remote = protocol.map_or_else(
            || unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 },
            |value| value != 0,
        );
        if remote {
            Self::Remote
        } else {
            Self::Local
        }
    }
}

pub struct BackgroundPolicy {
    pub connection: Connection,
    on_battery: bool,
}

impl BackgroundPolicy {
    pub fn current() -> Self {
        let mut policy = Self {
            connection: Connection::current(),
            on_battery: false,
        };
        policy.refresh_power();
        policy
    }

    pub fn refresh_power(&mut self) {
        let mut status = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut status) }.is_ok() {
            self.update_line_status(status.ACLineStatus);
        }
    }

    fn update_line_status(&mut self, ac_line: u8) {
        // Preserve the last known power source on transient unknown readings.
        match ac_line {
            0 => self.on_battery = true,
            1 => self.on_battery = false,
            _ => {}
        }
    }

    pub fn paused(&self, locked: bool, fullscreen: bool) -> bool {
        locked || fullscreen || self.on_battery || self.connection != Connection::Local
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_unlocked_foreground_on_ac_resumes_backgrounds() {
        for connection in [
            Connection::Local,
            Connection::Remote,
            Connection::Disconnected,
        ] {
            for bits in 0..8 {
                let mut policy = BackgroundPolicy {
                    connection,
                    on_battery: false,
                };
                policy.update_line_status(if bits & 1 == 0 { 1 } else { 0 });
                assert_eq!(
                    policy.paused(bits & 2 != 0, bits & 4 != 0),
                    bits != 0 || connection != Connection::Local
                );
            }
        }
    }

    #[test]
    fn unknown_ac_status_and_partial_resume_do_not_clear_other_reasons() {
        let mut policy = BackgroundPolicy {
            connection: Connection::Remote,
            on_battery: false,
        };
        policy.update_line_status(0);
        assert!(policy.paused(true, true));
        policy.connection = Connection::Disconnected;
        assert!(policy.paused(false, true));
        policy.connection = Connection::Local;
        policy.update_line_status(255);
        assert!(policy.paused(false, false));
        policy.update_line_status(1);
        assert!(policy.paused(true, false));
        assert!(policy.paused(false, true));
        assert!(!policy.paused(false, false));
        policy.update_line_status(255);
        assert!(!policy.paused(false, false));
    }
}
