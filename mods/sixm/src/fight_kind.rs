use super::Guid;
use crate::pool;
fn verified() -> bool {
    pool::matches_code(
        0x4DA10F0,
        &[
            0x89, 0xc8, 0x25, 0x00, 0x00, 0x3e, 0x00, 0x3d, 0x00, 0x00, 0x06, 0x00, 0x75, 0x3a,
            0x81, 0xe1, 0xff, 0xff, 0x01, 0x00,
        ],
    ) && pool::matches_code(
        0x52F0240,
        &[0xba, 0x8b, 0x00, 0x00, 0x00, 0xe9, 0xf6, 0xe7, 0xc4, 0xff],
    ) && pool::matches_code(
        0x4F3EA40,
        &[
            0x44, 0x8b, 0x41, 0x10, 0x41, 0x83, 0xf8, 0xff, 0x0f, 0x85, 0x12, 0x00, 0x00, 0x00,
            0x31, 0xc0, 0xc3,
        ],
    ) && pool::matches_code(
        0x4BE73C0,
        &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x85, 0xc9, 0x0f, 0x84, 0xda, 0x00,
            0x00, 0x00, 0x8b, 0x89, 0x9c, 0x00, 0x00, 0x00,
        ],
    )
}

fn bytes<const N: usize>(base: usize, offset: usize) -> Option<[u8; N]> {
    let at = base.checked_add(offset)?;
    let mut b = [0; N];
    (pool::readable(at, N) && pool::copy(at, &mut b)).then_some(b)
}

// docs/animation/04-tasks.md: selector 139, not fighting selector 137.
// Only the two read-only lookup helpers from title+4BE73C0. Resolve
// everything anew in with_item; retained integers are equality tokens only.
pub(super) fn attack(ped: Guid) -> Option<bool> {
    let base = pool::title()?;
    pool::with_item(ped, |entity| {
        if !verified() {
            return None;
        }
        let handle = u32::from_le_bytes(bytes(entity, 0x9c)?);
        if handle & 0x3e0000 != 0x60000 {
            return None;
        }
        // SAFETY: verified title entries and the current ped under the native lock.
        let component: extern "system" fn(u32) -> usize =
            unsafe { std::mem::transmute(base + 0x4DA10F0) };
        // SAFETY: guarded selector-139 lookup entry, manager checked below.
        let lookup: extern "system" fn(usize) -> usize =
            unsafe { std::mem::transmute(base + 0x52F0240) };
        let c = component(handle);
        if c == 0 {
            return None;
        }
        let manager = usize::from_le_bytes(bytes(c, 0x650)?);
        if manager == 0 || !pool::readable(manager, 0x18) {
            return None;
        }
        let task = lookup(manager);
        let record = if task == 0 {
            0
        } else {
            usize::from_le_bytes(bytes(task, 0x128)?)
        };
        if record == 0 || u32::from_le_bytes(bytes(record, 0x10)?) == 0 {
            return None;
        }
        Some(is_attack(bytes::<1>(record, 0x78 + 5)?[0]))
    })?
}
fn is_attack(flags: u8) -> bool {
    flags & 1 == 0
}
#[test]
fn reaction_bit_only() {
    for b in 0..=255 {
        assert_eq!(is_attack(b), b % 2 == 0);
    }
}
