//! An instruction-sampled profile of the calling thread: every `period` user-space
//! instructions the counter (perf_event_open, as in counters.rs) overflows and a signal records
//! the interrupted instruction's address, with the word at the top of the stack (a leaf's return
//! address: memcpy's caller). scripts/profile.py maps them to source through inlining. Linux on
//! x86_64 only; `Sampler::start` returns None where the kernel refuses.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Room for 2^21 samples (two words each).
const CAPACITY: usize = 1 << 23;
static SAMPLES: [AtomicU64; CAPACITY] = [const { AtomicU64::new(0) }; CAPACITY];
static NEXT: AtomicUsize = AtomicUsize::new(0);
static FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

const SIGIO: i32 = 29;

unsafe extern "C" {
    fn syscall(number: i64, ...) -> i64;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn sigaction(signum: i32, act: *const SigAction, old: *mut SigAction) -> i32;
    fn setitimer(which: i32, new: *const [i64; 4], old: *mut [i64; 4]) -> i32;
}

#[repr(C)]
struct SigAction {
    sa_sigaction: usize,
    sa_mask: [u64; 16],
    sa_flags: i32,
    sa_restorer: usize,
}

#[repr(C)]
struct Attr {
    kind: u32,
    size: u32,
    config: u64,
    sample_period: u64,
    sample_type: u64,
    read_format: u64,
    flags: u64,
    wakeup_events: u32,
    bp_type: u32,
    config1: u64,
}

extern "C" fn on_overflow(_sig: i32, _info: *mut u8, context: *mut u8) {
    // ucontext_t: uc_flags, uc_link, uc_stack (24 bytes), then gregs; REG_RIP is 16.
    // Also the word at the top of the stack: a leaf's (memcpy's) return address.
    let rip = unsafe { *(context.add(40 + 16 * 8) as *const u64) };
    let rsp = unsafe { *(context.add(40 + 15 * 8) as *const u64) };
    let top = unsafe { *(rsp as *const u64) };
    let i = NEXT.fetch_add(2, Ordering::Relaxed);
    if i + 1 < CAPACITY {
        SAMPLES[i].store(rip, Ordering::Relaxed);
        SAMPLES[i + 1].store(top, Ordering::Relaxed);
    }
    let fd = FD.load(Ordering::Relaxed);
    // PERF_EVENT_IOC_REFRESH: one more overflow.
    unsafe { ioctl(fd, 0x2402, 1u64) };
}

extern "C" fn on_tick(_sig: i32, _info: *mut u8, context: *mut u8) {
    let rip = unsafe { *(context.add(40 + 16 * 8) as *const u64) };
    let rsp = unsafe { *(context.add(40 + 15 * 8) as *const u64) };
    let top = unsafe { *(rsp as *const u64) };
    let i = NEXT.fetch_add(2, Ordering::Relaxed);
    if i + 1 < CAPACITY {
        SAMPLES[i].store(rip, Ordering::Relaxed);
        SAMPLES[i + 1].store(top, Ordering::Relaxed);
    }
}

pub struct Sampler;

/// A CPU-time profile of the whole process, every thread: SIGPROF every 1 ms of the process's CPU time lands on whichever thread
/// is running, which records the address as [`Sampler`] does, in the same file format, so
/// scripts/profile.py reads it. Time, not instructions: it moves with load, but it sees the
/// worker threads that the instruction counter (one thread's) does not.
pub struct WholeSampler(String);

impl WholeSampler {
    pub fn start(path: String) -> WholeSampler {
        let action = SigAction {
            sa_sigaction: on_tick as *const () as usize,
            sa_mask: [0; 16],
            sa_flags: 4 | 0x1000_0000,
            sa_restorer: 0,
        };
        unsafe { sigaction(27, &action, std::ptr::null_mut()) }; // SIGPROF
        let every = [0, 1000, 0, 1000]; // interval and first: 1 ms
        unsafe { setitimer(2, &every, std::ptr::null_mut()) }; // ITIMER_PROF
        WholeSampler(path)
    }
}

impl Drop for WholeSampler {
    fn drop(&mut self) {
        unsafe { setitimer(2, &[0; 4], std::ptr::null_mut()) };
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
        std::fs::write(format!("{}.maps", self.0), &maps).expect("writable");
        let n = NEXT.load(Ordering::Relaxed).min(CAPACITY);
        let mut out = String::new();
        for pair in SAMPLES[..n].chunks(2) {
            let (ip, top) = (
                pair[0].load(Ordering::Relaxed),
                pair[1].load(Ordering::Relaxed),
            );
            out.push_str(&format!("{ip:x} {top:x}\n"));
        }
        std::fs::write(&self.0, out).expect("writable");
        eprintln!("sampler: {} samples", n / 2);
    }
}

impl Sampler {
    pub fn start(period: u64) -> Option<Sampler> {
        let action = SigAction {
            sa_sigaction: on_overflow as *const () as usize,
            sa_mask: [0; 16],
            // SA_SIGINFO | SA_RESTART
            sa_flags: 4 | 0x1000_0000,
            sa_restorer: 0,
        };
        unsafe { sigaction(SIGIO, &action, std::ptr::null_mut()) };
        let attr = Attr {
            kind: 0,
            size: std::mem::size_of::<Attr>() as u32,
            config: 1,
            sample_period: period,
            sample_type: 1, // PERF_SAMPLE_IP
            read_format: 0,
            flags: 1 | 1 << 5 | 1 << 6,
            wakeup_events: 1,
            bp_type: 0,
            config1: 0,
        };
        let fd = unsafe { syscall(298, &attr as *const Attr, 0i32, -1i32, -1i32, 8u64) } as i32;
        if fd < 0 {
            return None;
        }
        FD.store(fd, Ordering::Relaxed);
        let tid = unsafe { syscall(186) } as i32;
        let owner: [i32; 2] = [0, tid]; // F_OWNER_TID
        unsafe {
            fcntl(fd, 4, 0o20000); // F_SETFL O_ASYNC
            fcntl(fd, 10, SIGIO); // F_SETSIG
            fcntl(fd, 15, &owner as *const [i32; 2]); // F_SETOWN_EX
            ioctl(fd, 0x2403, 0u64); // reset
            ioctl(fd, 0x2402, 1u64); // refresh: enable for one overflow
        }
        Some(Sampler)
    }

    /// Stops sampling and writes the raw addresses, one per line in hex, to `path`, and the
    /// process's mappings to `path.maps`.
    pub fn stop(self, path: &str) {
        let fd = FD.load(Ordering::Relaxed);
        unsafe { ioctl(fd, 0x2401, 0u64) };
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
        std::fs::write(format!("{path}.maps"), &maps).expect("writable");
        let n = NEXT.load(Ordering::Relaxed).min(CAPACITY);
        let mut out = String::new();
        for pair in SAMPLES[..n].chunks(2) {
            let (ip, top) = (
                pair[0].load(Ordering::Relaxed),
                pair[1].load(Ordering::Relaxed),
            );
            out.push_str(&format!("{ip:x} {top:x}\n"));
        }
        std::fs::write(path, out).expect("writable");
        eprintln!("sampler: {} samples", n / 2);
    }
}
