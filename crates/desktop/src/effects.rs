pub use ::platform::effects::*;
use platform::driver::Platform;

pub fn detected_builtin_compositor() -> Option<&'static str> {
    crate::backend().effects_provider()
}

/// The native driver supplies reversible operations and measured delays.
/// Keep custom hooks, ordering and scope lifetime identical for every driver.
pub fn enter(
    driver: &impl Platform,
    scope: &EffectsScope,
    config: &EffectsConfig,
) -> system::effects::EffectsGuard {
    use system::effects::EffectsGuard;
    let caps = driver.capabilities();
    let start = std::time::Instant::now();
    let guard = EffectsGuard::enter(scope, config, |scope| {
        driver
            .auto_effects(scope)
            .map_or_else(EffectsGuard::noop, EffectsGuard::active)
    });
    let mut delay = if guard.is_active() {
        caps.effects_settle
    } else {
        std::time::Duration::ZERO
    };
    if matches!(scope, EffectsScope::ScrollRegion { .. }) {
        delay = delay.max(caps.overlay_settle.saturating_sub(start.elapsed()));
    }
    if !delay.is_zero() {
        std::thread::sleep(delay);
    }
    guard
}
