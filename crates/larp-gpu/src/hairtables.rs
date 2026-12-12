//! The two tables of the hair's colours, read when the title records their
//! copy (#3450: hair flickers grey with the frame rate capped at 30).
//!
//! The title keeps the colours of the hair on screen in two small textures,
//! a row for each, and copies both whole from a buffer every frame. A hair's
//! entry names its rows, and the rows move as characters come and go. The
//! layer read the buffer when the list was submitted, and could find the next
//! frame's rows there: a hair whose entry still named the old row then took
//! another's colour for one frame.
//!
//! The hair resolve's own descriptor table names the two textures ([`note`]);
//! a copy into either is read at its recording (`crate::list`). A released
//! texture is forgotten ([`forget`], `crate::resource`'s drop), so another
//! made later at its address is copied as any other.
//!
//! Mimesis: `LARP_HAIR_TABLES=0` turns it off ([`ON`]); no table is then
//! noted, and every copy is read at submission as before.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::descriptor::View;

/// `LARP_HAIR_TABLES`: on unless `0`, `off`, `false` or `no` (any case).
static ON: LazyLock<bool> =
    LazyLock::new(|| on_unless_off(std::env::var("LARP_HAIR_TABLES").ok().as_deref()));

fn on_unless_off(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

/// The hair resolve's programs (`CS_ResolveToGBufferTiled_0` to `_7`).
const RESOLVE: [&str; 8] = [
    "1c8165626a581de4",
    "0ccc14877cbec21e",
    "a83a0864ccef9b67",
    "738350c1a01b713a",
    "d240837d597ce9d1",
    "f7fecc64e2b98ed5",
    "0c0380d9ec648626",
    "54bcc8478432ba15",
];
/// Where the resolve's first table (root slot 0) holds their views, in bytes.
pub(crate) const VIEWS_AT: [u64; 2] = [31 * 32, 32 * 32];

/// The two textures, as the last resolve named them (0: none yet).
struct Tables([AtomicUsize; 2]);

static TABLES: Tables = Tables::new();

impl Tables {
    const fn new() -> Tables {
        Tables([const { AtomicUsize::new(0) }; 2])
    }

    fn note(&self, views: [Option<View>; 2]) {
        for (table, view) in self.0.iter().zip(views) {
            if let Some(View::Shader(resource, _)) = view {
                table.store(resource, Relaxed);
            }
        }
    }

    fn holds(&self, resource: usize) -> bool {
        resource != 0 && self.0.iter().any(|t| t.load(Relaxed) == resource)
    }

    /// A released object's address may be reused by an unrelated texture.
    fn forget(&self, resource: usize) {
        if resource == 0 {
            return;
        }
        for slot in &self.0 {
            if slot.load(Relaxed) == resource {
                // A resolve may have replaced this entry since the load.
                let _ = slot.compare_exchange(resource, 0, Relaxed, Relaxed);
            }
        }
    }
}

/// Whether the program `hash` is one of the hair resolve's.
pub(crate) fn resolves(hash: &str) -> bool {
    RESOLVE.contains(&hash)
}

/// The hair resolve runs with these views at [`VIEWS_AT`].
pub(crate) fn note(views: [Option<View>; 2]) {
    if *ON {
        TABLES.note(views);
    }
}

/// Whether the texture object `resource` is one of the two tables.
pub(crate) fn is_table(resource: usize) -> bool {
    TABLES.holds(resource)
}

/// Forget any hair colour table that still names the released object.
pub(crate) fn forget(resource: usize) {
    TABLES.forget(resource);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_textures_the_last_resolve_named_are_tables() {
        let tables = Tables::new();
        // Before the first resolve none is, the null object neither.
        assert!(!tables.holds(0) && !tables.holds(0x10));
        tables.note([Some(View::Shader(0x10, None)), Some(View::Shader(0x20, None))]);
        assert!(tables.holds(0x10) && tables.holds(0x20) && !tables.holds(0x30));
        // A view that is missing or of another kind leaves the one known.
        tables.note([None, Some(View::Constant(0x30, 256))]);
        assert!(tables.holds(0x10) && tables.holds(0x20) && !tables.holds(0x30));
        // Made again by the title: the new one, and no longer the old.
        tables.note([Some(View::Shader(0x40, None)), None]);
        assert!(tables.holds(0x40) && !tables.holds(0x10));
    }

    const A: usize = 0x10;
    const B: usize = 0x20;
    const C: usize = 0x30;

    /// Tables noting `views` in a fresh tracker.
    fn noted(views: [Option<View>; 2]) -> Tables {
        let tables = Tables::new();
        tables.note(views);
        tables
    }

    fn shader(resource: usize) -> Option<View> {
        Some(View::Shader(resource, None))
    }

    #[test]
    fn a_released_table_is_forgotten_and_its_address_is_free_for_reuse() {
        // A's object released: a later texture at its address is no table.
        let tables = noted([shader(A), shader(B)]);
        tables.forget(A);
        assert!(!tables.holds(A) && tables.holds(B));
        // Named again by a resolve, it is one again.
        tables.note([shader(A), None]);
        assert!(tables.holds(A) && tables.holds(B));

        // Forgetting B twice leaves A, and B gone both times.
        let tables = noted([shader(A), shader(B)]);
        tables.forget(B);
        assert!(tables.holds(A) && !tables.holds(B));
        tables.forget(B);
        assert!(tables.holds(A) && !tables.holds(B));
    }

    #[test]
    fn forgetting_clears_both_slots_and_nothing_else() {
        // Both slots naming one object: neither may be left.
        let tables = noted([shader(A), shader(A)]);
        tables.forget(A);
        assert!(!tables.holds(A));

        // Slot 0 replaced by C since: forgetting A leaves C and B.
        let tables = noted([shader(A), shader(B)]);
        tables.note([shader(C), None]);
        tables.forget(A);
        assert!(tables.holds(C) && tables.holds(B) && !tables.holds(A));

        // The null object and one never noted change nothing.
        let tables = noted([shader(A), shader(B)]);
        tables.forget(0);
        tables.forget(C);
        assert!(tables.holds(A) && tables.holds(B));
        assert!(!tables.holds(0) && !tables.holds(C));
    }

    #[test]
    fn a_forgotten_table_stays_absent_through_missing_or_other_views() {
        let tables = noted([shader(A), shader(B)]);
        tables.forget(A);
        tables.note([None, None]);
        tables.note([Some(View::Constant(A as u64, 256)), None]);
        assert!(!tables.holds(A) && tables.holds(B));
    }

    #[test]
    fn the_resolve_is_told_by_its_whole_hash() {
        assert!(resolves("1c8165626a581de4") && resolves("54bcc8478432ba15"));
        assert!(!resolves("1c81") && !resolves(""));
    }

    #[test]
    fn the_switch_is_on_unless_turned_off() {
        assert!(on_unless_off(None));
        assert!(on_unless_off(Some("1")));
        for off in ["0", " 0 ", "off", "OFF", "false", "No"] {
            assert!(!on_unless_off(Some(off)), "{off:?}");
        }
    }
}
