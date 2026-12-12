//! Rain from the title's weather calendar (LarpCity #5618): the two
//! switches of [`rain`], `LARP_WEATHER_RAIN_SKY` and
//! `LARP_WEATHER_RAIN_LINEAR`.
//!
//! Upstream they sit in its `weather` module, under the `weather_fix`
//! option (`LARP_WEATHER_FIX`). Mimesis has sov87's weather fix instead
//! (`apps/larp` `weather.rs`, also `LARP_WEATHER_FIX`), so this module
//! holds only the rain and the two things it takes from upstream's parent:
//! [`install`] and `copy`. `apps/larp` calls [`install`] before sov87's
//! `weather::install`, whose detour at the weather update's entry
//! (`+0x2370f50`) the rain sky's byte check would refuse.
//!
//! Mimesis turns both on by default (`LARP_WEATHER_RAIN_SKY` as `1`, the
//! exponent 0.5): `LARP_WEATHER_RAIN_SKY=0` and `LARP_WEATHER_RAIN_LINEAR=0`
//! turn them off. Upstream they are off unless set.

mod rain;

/// A switch that is on unless set to `0`, `off`, `false` or `no` (any case).
fn on_unless_off(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

/// Places the rain switches that are on, if the image is a build with
/// their sites.
///
/// # Safety
/// `base` is the mapped title image of `size` bytes; no title thread runs
/// yet; no hook is placed yet at the weather update's entry.
pub unsafe fn install(blake3_hex: &str, base: usize, size: usize) {
    // SAFETY: the caller's promise.
    unsafe { rain::install(blake3_hex, base, size) };
}

/// Copies `out.len()` bytes at `addr` of our own process, through the
/// kernel: false, with no fault, where they are not all readable.
#[cfg(windows)]
fn copy(addr: usize, out: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if addr == 0 || out.is_empty() || addr.checked_add(out.len()).is_none() {
        return false;
    }
    let mut done = 0;
    // SAFETY: the destination is `out`; the kernel checks the source.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as _, out.as_mut_ptr().cast(), out.len(), &mut done) };
    ok != 0 && done == out.len()
}

#[cfg(not(windows))]
fn copy(_addr: usize, _out: &mut [u8]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::on_unless_off;

    #[test]
    fn the_linear_switch_is_on_unless_turned_off() {
        assert!(on_unless_off(None));
        assert!(on_unless_off(Some("1")));
        assert!(on_unless_off(Some(" 1 ")));
        for off in ["0", " 0 ", "off", "OFF", "false", "No"] {
            assert!(!on_unless_off(Some(off)), "{off:?}");
        }
    }
}
