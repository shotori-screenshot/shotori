pub use ::platform::effects::*;
use platform::driver::Platform;

pub fn detected_builtin_compositor() -> Option<&'static str> {
    crate::backend().effects_provider()
}
