//! The Windows session that this process runs in.

use std::mem::size_of;
use windows::core::PWSTR;
use windows::Win32::System::RemoteDesktop::{
    WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTSINFOEX_LEVEL1_W, WTS_CURRENT_SESSION,
};

/// What Windows says about it: whether it is locked, and when its user logged in. None, with
/// a line in the log, where Windows does not say.
pub fn info() -> Option<WTSINFOEX_LEVEL1_W> {
    let mut buffer = PWSTR::null();
    let mut size = 0;
    unsafe {
        if let Err(e) = WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut size) {
            log::warn!("session: {e}");
            return None;
        }
        let info = buffer.0 as *const WTSINFOEXW;
        let known = (size as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1).then(|| (*info).Data.WTSInfoExLevel1);
        WTSFreeMemory(buffer.0 as _);
        known
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_login_has_one_time_however_often_it_is_asked_for() {
        let asked = [(); 2].map(|()| super::info().expect("Windows says nothing about this session").LogonTime);
        assert_eq!(asked[0], asked[1]);
    }
}
