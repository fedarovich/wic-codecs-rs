//! The settings every codec in a process works with.

use std::sync::OnceLock;

/// The settings of the codecs in this process.
///
/// The codec DLL reads them once, from the environment and the registry, when the first codec is created, and
/// stores them with [`Settings::init`]. Code that runs without the DLL (tests, benchmarks of a backend) gets
/// [`Settings::default`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Settings {
    /// The number of threads one image may be decoded or encoded on; at least 1.
    pub threads: u32,
    /// The largest number of bytes the codecs allocate for the pixels of one image.
    pub memory_limit: u64,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

impl Settings {
    /// The largest default number of threads: the formats gain little beyond it, and the codecs run inside
    /// programs that often open several images at a time.
    pub const MAX_DEFAULT_THREADS: u32 = 8;

    /// Returns the settings of the process.
    #[must_use]
    pub fn get() -> &'static Settings {
        SETTINGS.get_or_init(Settings::default)
    }

    /// Stores the settings of the process. The first call wins; later calls change nothing.
    pub fn init(settings: Settings) {
        let _ = SETTINGS.set(settings.sanitized());
    }

    /// Returns the default number of threads for a number of processor cores.
    #[must_use]
    pub fn default_threads(cores: u32) -> u32 {
        cores.clamp(1, Self::MAX_DEFAULT_THREADS)
    }

    /// Returns the default memory limit for an amount of physical memory: half of it, and never more than a
    /// 32-bit address space leaves room for.
    #[must_use]
    pub fn default_memory_limit(physical_memory: u64) -> u64 {
        let half = physical_memory / 2;
        if cfg!(target_pointer_width = "32") { half.min(1 << 30) } else { half }
    }

    fn sanitized(mut self) -> Self {
        self.threads = self.threads.max(1);
        self
    }
}

impl Default for Settings {
    fn default() -> Self {
        let logical = std::thread::available_parallelism().map_or(1, |count| count.get() as u32);
        Self {
            // Without knowing the cores, assume two logical processors per core
            threads: Self::default_threads(logical.div_ceil(2)),
            memory_limit: if cfg!(target_pointer_width = "32") { 1 << 30 } else { u64::MAX },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let settings = Settings::default();
        assert!((1..=Settings::MAX_DEFAULT_THREADS).contains(&settings.threads));
        assert!(settings.memory_limit >= 1 << 30);
        assert_eq!(Settings::default_threads(0), 1);
        assert_eq!(Settings::default_threads(64), 8);
        assert_eq!(Settings::default_memory_limit(16 << 30) <= 8 << 30, true);
    }

    #[test]
    fn zero_threads_become_one() {
        assert_eq!(Settings { threads: 0, memory_limit: 1 }.sanitized().threads, 1);
    }
}
