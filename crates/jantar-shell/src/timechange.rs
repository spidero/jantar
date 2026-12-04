//! Notice wall-clock jumps: resume from suspend, NTP steps, manual time changes.
//!
//! Widget timers run on the monotonic clock, which does not advance during suspend, so a
//! clock widget would keep showing the time from before the suspend until its old timer
//! ran out. A `CLOCK_REALTIME` timerfd armed with `TFD_TIMER_CANCEL_ON_SET` becomes
//! readable (with `ECANCELED`) whenever the kernel steps the wall clock, including on
//! resume, which is the same mechanism systemd uses. It never fires otherwise, so it
//! costs no wake-ups.

use std::io;
use std::os::fd::OwnedFd;

use rustix::io::Errno;
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime,
};

pub struct TimeChange {
    fd: OwnedFd,
}

/// Absolute expiry far in the future (year ~2255): the timer only exists to be cancelled.
const FAR_FUTURE: i64 = 1 << 33;

impl TimeChange {
    pub fn new() -> io::Result<Self> {
        let fd = timerfd_create(
            TimerfdClockId::Realtime,
            TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC,
        )?;
        let t = Self { fd };
        t.arm()?;
        Ok(t)
    }

    fn arm(&self) -> io::Result<()> {
        let zero = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let spec = Itimerspec {
            it_interval: zero,
            it_value: Timespec {
                tv_sec: FAR_FUTURE,
                tv_nsec: 0,
            },
        };
        timerfd_settime(
            &self.fd,
            TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET,
            &spec,
        )?;
        Ok(())
    }

    /// A duplicate of the descriptor, for registering in the event loop.
    pub fn fd(&self) -> io::Result<OwnedFd> {
        self.fd.try_clone()
    }

    /// Consume a pending notification; true when the wall clock jumped. Re-arms the timer.
    pub fn check(&self) -> bool {
        let mut buf = [0u8; 8];
        let jumped = match rustix::io::read(&self.fd, &mut buf) {
            Err(Errno::CANCELED) => true,
            Err(Errno::AGAIN) => return false,
            // Expired (not expected before ~2255) or another error: just re-arm.
            _ => false,
        };
        if let Err(e) = self.arm() {
            log::warn!("cannot re-arm the time change timer: {e}");
        }
        jumped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_without_clock_changes() {
        let t = TimeChange::new().expect("timerfd");
        assert!(!t.check());
    }
}
