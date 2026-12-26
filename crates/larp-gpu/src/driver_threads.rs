use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, LocalFree};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetThreadDescription, GetThreadTimes, THREAD_QUERY_LIMITED_INFORMATION,
};

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtGetNextThread(process: HANDLE, thread: HANDLE, access: u32, attributes: u32, flags: u32, next: *mut HANDLE) -> i32;
}

const NAME: &str = "D3D Background Thread";
const EVERY: Duration = Duration::from_secs(2);
const UNKNOWN: u64 = u64::MAX;

static LATELY_US: AtomicU64 = AtomicU64::new(UNKNOWN);

struct Thread(HANDLE);

impl Drop for Thread {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

impl Thread {
    fn after(before: Option<&Self>) -> Option<Self> {
        let mut next: HANDLE = std::ptr::null_mut();
        let from = before.map_or(std::ptr::null_mut(), |t| t.0);
        let status =
            unsafe { NtGetNextThread(GetCurrentProcess(), from, THREAD_QUERY_LIMITED_INFORMATION, 0, 0, &mut next) };
        (status >= 0 && !next.is_null()).then_some(Self(next))
    }

    fn is_the_drivers(&self) -> bool {
        let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
        unsafe {
            if GetThreadDescription(self.0, &mut text) < 0 || text.is_null() {
                return false;
            }
            let named = NAME.encode_utf16().enumerate().all(|(i, c)| *text.add(i) == c);
            LocalFree(text.cast());
            named
        }
    }

    fn worked(&self) -> Duration {
        let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
        let [made, gone, kernel, user] = &mut times;
        if unsafe { GetThreadTimes(self.0, made, gone, kernel, user) } == 0 {
            return Duration::ZERO;
        }
        let hundreds = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Duration::from_nanos((hundreds(kernel) + hundreds(user)) * 100)
    }
}

fn worked() -> Duration {
    std::iter::successors(Thread::after(None), |t| Thread::after(Some(t)))
        .filter(Thread::is_the_drivers)
        .map(|t| t.worked())
        .sum()
}

fn us_a_second(worked: Duration, passed: Duration) -> u64 {
    (worked.as_secs_f64() / passed.as_secs_f64().max(0.001) * 1e6) as u64
}

pub(crate) fn watch() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("larp-driver-look".into()).spawn(|| {
            let mut last = (Instant::now(), worked());
            loop {
                std::thread::sleep(EVERY);
                let now = (Instant::now(), worked());
                LATELY_US.store(us_a_second(now.1.saturating_sub(last.1), now.0 - last.0), Relaxed);
                last = now;
            }
        });
    });
}

pub(crate) fn lately() -> String {
    match LATELY_US.load(Relaxed) {
        UNKNOWN => "the driver's own threads were not looked at yet".to_owned(),
        us => format!("the driver's own threads worked {:.1} ms a second lately", us as f64 / 1e3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn only_the_work_of_threads_with_the_drivers_name_counts() {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadDescription};
        let busy_for = |name: &str, busy: Duration| {
            let text: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let (stop, done) = (AtomicBool::new(false), AtomicBool::new(false));
            std::thread::scope(|s| {
                s.spawn(|| {
                    unsafe { SetThreadDescription(GetCurrentThread(), text.as_ptr()) };
                    let began = Instant::now();
                    while began.elapsed() < busy {
                        std::hint::spin_loop();
                    }
                    done.store(true, Relaxed);
                    while !stop.load(Relaxed) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                });
                while !done.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let looked = Instant::now();
                let worked = worked();
                println!("one look took {:?}", looked.elapsed());
                stop.store(true, Relaxed);
                worked
            })
        };
        assert_eq!(busy_for("larp-relay", Duration::from_millis(100)), Duration::ZERO);
        assert!(busy_for("D3D Background Thread 3", Duration::from_millis(100)) >= Duration::from_millis(40));
    }

    #[test]
    fn the_work_is_told_by_the_second() {
        assert_eq!(us_a_second(Duration::from_millis(272), Duration::from_secs(2)), 136_000);
        assert_eq!(us_a_second(Duration::ZERO, Duration::ZERO), 0);
    }
}
