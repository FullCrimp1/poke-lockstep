//! Hardware event counts for the calling thread: user-space instructions, cycles and
//! branch misses through perf_event_open, which needs no perf tool and no sudo at the default
//! perf_event_paranoid of 2. Instructions retired barely move with machine load or clock speed,
//! so they compare two builds on a busy machine where wall time cannot; cycles and branch
//! misses move more (caches and predictors are shared with whatever else runs).
//!
//! Linux on x86_64 only; elsewhere, or when the kernel refuses, `Counters::start` returns None.
//! Also included by the engines' throughput examples, which read only some of the counts.
#![allow(dead_code)]

#[derive(Debug, Clone, Copy, Default)]
pub struct Counts {
    pub instructions: u64,
    pub cycles: u64,
    pub branch_misses: u64,
    /// Minor page faults and kernel time (microseconds), from getrusage: fresh memory's first
    /// touches cost kernel time the user-space counts above leave out.
    pub page_faults: u64,
    pub system_micros: u64,
}

pub struct Counters {
    fds: [i32; 3],
    /// getrusage's minor faults and system time at the start.
    usage: (u64, u64),
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod sys {
    const PERF_EVENT_OPEN: i64 = 298;
    const PERF_TYPE_HARDWARE: u32 = 0;
    pub const IOC_ENABLE: u64 = 0x2400;
    pub const IOC_DISABLE: u64 = 0x2401;
    pub const IOC_RESET: u64 = 0x2403;

    unsafe extern "C" {
        fn syscall(number: i64, ...) -> i64;
        fn ioctl(fd: i32, request: u64, ...) -> i32;
        fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
        fn close(fd: i32) -> i32;
        fn getrusage(who: i32, usage: *mut [i64; 18]) -> i32;
    }

    /// This thread's minor page faults and system time in microseconds (RUSAGE_THREAD).
    pub fn usage() -> (u64, u64) {
        // struct rusage: two timevals (utime, stime), then 14 longs, ru_minflt the third.
        let mut u = [0i64; 18];
        unsafe { getrusage(1, &mut u) };
        (u[6] as u64, (u[2] * 1_000_000 + u[3]) as u64)
    }

    /// perf_event_attr in its first (64-byte) version, which every kernel accepts.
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

    /// A disabled counter of one hardware event (perf's `config` number) for this thread, user
    /// space only.
    pub fn open(config: u64) -> Option<i32> {
        open_with(config, 0)
    }

    /// [`open`] with more of perf_event_attr's flags (`inherit`, 1 << 1: the threads this one
    /// starts later count too, added in as each ends).
    pub fn open_with(config: u64, more: u64) -> Option<i32> {
        let attr = Attr {
            kind: PERF_TYPE_HARDWARE,
            size: std::mem::size_of::<Attr>() as u32,
            config,
            sample_period: 0,
            sample_type: 0,
            read_format: 0,
            // disabled, exclude_kernel, exclude_hv
            flags: 1 | 1 << 5 | 1 << 6 | more,
            wakeup_events: 0,
            bp_type: 0,
            config1: 0,
        };
        // pid 0 (this thread), cpu -1 (any), no group, FD_CLOEXEC.
        let fd = unsafe {
            syscall(
                PERF_EVENT_OPEN,
                &attr as *const Attr,
                0i32,
                -1i32,
                -1i32,
                8u64,
            )
        };
        (fd >= 0).then_some(fd as i32)
    }

    pub fn control(fd: i32, request: u64) {
        unsafe { ioctl(fd, request, 0u64) };
    }

    pub fn value(fd: i32) -> u64 {
        let mut v = 0u64;
        let n = unsafe { read(fd, (&mut v as *mut u64).cast(), 8) };
        if n == 8 { v } else { 0 }
    }

    pub fn shut(fd: i32) {
        unsafe { close(fd) };
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl Counters {
    /// Instructions (1), cycles (0) and branch misses (5), and page faults and kernel time,
    /// counting from now.
    pub fn start() -> Option<Counters> {
        let opened: Vec<i32> = [1, 0, 5].into_iter().filter_map(sys::open).collect();
        let Ok(fds) = <[i32; 3]>::try_from(opened.as_slice()) else {
            opened.into_iter().for_each(sys::shut);
            return None;
        };
        let counters = Counters {
            fds,
            usage: sys::usage(),
        };
        for fd in counters.fds {
            sys::control(fd, sys::IOC_RESET);
            sys::control(fd, sys::IOC_ENABLE);
        }
        Some(counters)
    }

    pub fn stop(self) -> Counts {
        for fd in self.fds {
            sys::control(fd, sys::IOC_DISABLE);
        }
        let [instructions, cycles, branch_misses] = self.fds.map(sys::value);
        let (faults, system) = sys::usage();
        Counts {
            instructions,
            cycles,
            branch_misses,
            page_faults: faults - self.usage.0,
            system_micros: system - self.usage.1,
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl Drop for Counters {
    fn drop(&mut self) {
        for fd in self.fds {
            sys::shut(fd);
        }
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
impl Counters {
    pub fn start() -> Option<Counters> {
        None
    }

    pub fn stop(self) -> Counts {
        Counts::default()
    }
}

/// The whole run's user-space instructions and cycles, every thread's, printed to stderr when
/// dropped: for comparing two builds of a multi-threaded program on a busy machine. Threads count once they have ended, so drop it after joining them.
pub struct WholeCount([i32; 2]);

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl WholeCount {
    pub fn start() -> Option<WholeCount> {
        let opened: Vec<i32> = [1, 0]
            .into_iter()
            .filter_map(|config| sys::open_with(config, 1 << 1))
            .collect();
        let Ok(fds) = <[i32; 2]>::try_from(opened.as_slice()) else {
            opened.into_iter().for_each(sys::shut);
            return None;
        };
        for fd in fds {
            sys::control(fd, sys::IOC_RESET);
            sys::control(fd, sys::IOC_ENABLE);
        }
        Some(WholeCount(fds))
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
impl WholeCount {
    pub fn start() -> Option<WholeCount> {
        None
    }
}

impl Drop for WholeCount {
    fn drop(&mut self) {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let [instructions, cycles] = self.0.map(sys::value);
            self.0.into_iter().for_each(sys::shut);
            eprintln!("whole run: {instructions} instructions, {cycles} cycles");
        }
    }
}
