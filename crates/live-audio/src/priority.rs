//! Keeping the sound going while a game or an encoder has the CPU busy.

use windows::{Win32::System::Threading::AvSetMmThreadCharacteristicsW, core::w};

/// Register the calling thread with Windows' multimedia scheduler as audio work, until it ends.
pub fn prioritize_audio_thread() {
    let mut task = 0u32;
    // SAFETY: a constant task name and a valid place for the task index. The registration ends
    // with the thread, so the returned handle does not need to be kept.
    let registered = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) };
    // Without it the thread only keeps its normal priority.
    let _ = registered;
}
