//! "Start with Windows": the value `Isle` under the user's `Run` key. Task Manager's startup page has
//! a switch of its own: it leaves that value alone and notes the block under `StartupApproved`.

use std::os::windows::ffi::OsStrExt;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::*;

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const APPROVED_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const VALUE: PCWSTR = w!("Isle");

pub fn enabled() -> bool {
    registered() && !blocked(approval())
}

fn registered() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, RRF_RT_REG_SZ, None, None, None) }.is_ok()
}

/// The first byte of Task Manager's note about Isle, if it has made one.
fn approval() -> Option<u8> {
    let mut note = [0u8; 64];
    let mut size = note.len() as u32;
    let to = Some(note.as_mut_ptr().cast());
    let read = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, APPROVED_KEY, VALUE, RRF_RT_REG_BINARY, None, to, Some(&mut size))
    };
    (read.is_ok() && size > 0).then_some(note[0])
}

/// The byte is odd while the entry is switched off. No note means on.
fn blocked(approval: Option<u8>) -> bool {
    approval.is_some_and(|byte| byte & 1 != 0)
}

/// On: this executable, quoted, becomes the `Isle` value, and a block set in Task Manager is
/// lifted. Off: the value is removed.
pub fn set(on: bool) -> Result<()> {
    if !on {
        let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) };
        return if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { result.ok() };
    }
    let exe = std::env::current_exe()?;
    let quote = Some(b'"' as u16);
    let command: Vec<u16> =
        quote.into_iter().chain(exe.as_os_str().encode_wide()).chain(quote).chain(Some(0)).collect();
    let bytes = (command.len() * 2) as u32;
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, REG_SZ.0, Some(command.as_ptr().cast()), bytes) }.ok()?;
    if blocked(approval()) {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED_KEY, VALUE) }.ok()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_in_task_manager_is_an_odd_first_byte() {
        for (note, off) in [(None, false), (Some(2), false), (Some(6), false), (Some(3), true), (Some(7), true)] {
            assert_eq!(blocked(note), off, "{note:?}");
        }
    }

    /// Writes the real value, reads it back and removes it again. Skipped when the value
    /// already exists, so it can never undo a choice the user made.
    #[test]
    fn set_read_back_remove() {
        if registered() || approval().is_some() {
            eprintln!("skipped: an Isle autostart entry already exists on this machine");
            return;
        }
        set(true).unwrap();
        let on = enabled();
        let mut text = [0u16; 1024];
        let mut bytes = std::mem::size_of_val(&text) as u32;
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE,
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        set(false).unwrap();
        assert!(on, "the value exists after set(true)");
        assert!(read.is_ok());
        let exe = std::env::current_exe().unwrap();
        assert_eq!(crate::util::strings::from_wide(&text), format!("\"{}\"", exe.display()));
        assert!(!enabled(), "the value is gone after set(false)");
        set(false).unwrap(); // removing what is not there is fine
    }
}
