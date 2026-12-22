use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
];

/// Waktu lokal tanpa tahun; cukup untuk menampilkan jadwal reset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Local {
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

impl From<SYSTEMTIME> for Local {
    fn from(t: SYSTEMTIME) -> Self {
        Local {
            month: t.wMonth,
            day: t.wDay,
            hour: t.wHour,
            minute: t.wMinute,
        }
    }
}

impl Local {
    pub fn now() -> Self {
        unsafe {
            let mut t = std::mem::zeroed();
            GetLocalTime(&mut t);
            t.into()
        }
    }

    pub fn from_epoch(secs: i64) -> Option<Self> {
        let ticks = secs.checked_add(11_644_473_600)?.checked_mul(10_000_000)?;
        let ft = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        unsafe {
            let (mut utc, mut local) = (std::mem::zeroed(), std::mem::zeroed());
            (FileTimeToSystemTime(&ft, &mut utc) != 0
                && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0)
                .then(|| local.into())
        }
    }

    pub fn clock(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// Jam saja bila hari ini, selain itu dengan tanggal.
    pub fn short(&self, now: &Local) -> String {
        if (self.month, self.day) == (now.month, now.day) {
            return self.clock();
        }
        let month = MONTHS
            .get((self.month as usize).wrapping_sub(1))
            .unwrap_or(&"?");
        format!("{} {} {}", self.day, month, self.clock())
    }
}
