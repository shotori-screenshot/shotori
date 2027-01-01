//! GTK adopts the desktop locale. ONNX Runtime parses decimal constants
//! with strtof, which truncates "0.5" to zero under a decimal-comma locale.
//! Scope the override to the calling thread, including lazy session creation.
use std::{io, ptr};

pub(super) fn with_c_numeric<T>(run: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    struct Restore {
        previous: libc::locale_t,
        owned: libc::locale_t,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the previous locale is still valid on this thread. The
            // private guard never leaves this stack frame, even on unwind.
            unsafe {
                if !libc::uselocale(self.previous).is_null() {
                    libc::freelocale(self.owned);
                }
            }
        }
    }

    // SAFETY: newlocale creates an owned locale. On success we keep it
    // alive until the previous thread locale has been restored.
    let _restore = unsafe {
        let locale = libc::newlocale(libc::LC_NUMERIC_MASK, c"C".as_ptr(), ptr::null_mut());
        if locale.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let previous = libc::uselocale(locale);
        if previous.is_null() {
            let error = io::Error::last_os_error();
            libc::freelocale(locale);
            return Err(error.into());
        }
        Restore {
            previous,
            owned: locale,
        }
    };
    run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_thread_locale_after_nested_inference_error() {
        // SAFETY: a null argument queries the current thread's locale.
        let current = || unsafe { libc::uselocale(ptr::null_mut()) };
        let before = current();
        with_c_numeric(|| {
            let outer = current();
            assert_ne!(outer, before);
            // SAFETY: input is NUL-terminated and no end pointer is requested.
            assert_eq!(
                unsafe { libc::strtof(c"0.5".as_ptr(), ptr::null_mut()) },
                0.5
            );
            assert!(with_c_numeric::<()>(|| anyhow::bail!("test error")).is_err());
            assert_eq!(current(), outer);
            Ok(())
        })
        .unwrap();
        assert_eq!(current(), before);
    }
}
