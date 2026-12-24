//! `remote.rs` on Windows: one named event for each command, in the user's own session.
use windows::{
    core::{Result, HSTRING},
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, OpenEventW, SetEvent, WaitForMultipleObjects, EVENT_MODIFY_STATE, INFINITE,
        },
    },
};

fn name(command: &str) -> HSTRING {
    format!("Local\\LagDo-{command}").into()
}
pub(super) fn send(command: &str) -> Result<()> {
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, false, &name(command))?;
        let set = SetEvent(event);
        let _ = CloseHandle(event);
        set
    }
}
pub(super) fn listen(heard: impl Fn(&'static str) + Send + 'static) -> Result<()> {
    let commands: Vec<&'static str> = crate::hotkeys::ACTIONS.into_iter().chain([super::SHOW, super::SETTINGS]).collect();
    // made here, so that a command sent right after the start is not lost
    let events: Vec<isize> = commands
        .iter()
        .map(|c| unsafe { CreateEventW(None, false, false, &name(c)) }.map(|h| h.0 as isize))
        .collect::<Result<_>>()?;
    std::thread::spawn(move || {
        let events: Vec<HANDLE> = events.into_iter().map(|h| HANDLE(h as _)).collect();
        loop {
            let which = unsafe { WaitForMultipleObjects(&events, false, INFINITE) }.0.wrapping_sub(WAIT_OBJECT_0.0);
            match commands.get(which as usize) {
                Some(command) => heard(command),
                None => return,
            }
        }
    });
    Ok(())
}
