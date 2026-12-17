//! Inventory tools on the local ped. Entry points are called on the mod tick.
//! The transaction follows ACDevKit's Kerosene (MIT), with contributions by
//! ReSerendipity, Gamen0ut, realKarasu and AC-Storm-YT.
//! https://github.com/ACDevkit/Kerosene/blob/b18f3ea9ec5c04229f85cdc3e94469a6f2aa81f3/src/wallet.cpp#L728

use crate::pool;
use larp_mod_api::{Args, Guid, Mod, natives as n};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub(crate) const SNAP_GUN: u32 = 0xee91_6660;
const INVENTORY_TOOLS: &[u32] = &[SNAP_GUN];
const IMAGE_SIZE: u32 = 0x0b06_d000;
const NO_TRANSACTION: usize = 0x0ab3_cd80;
const NEW_INSTANCE: usize = 0x0abb_6900;
const REASON: u32 = 0xbc94_03c8;
const GET_GUID_FROM_ITEM_ID: u64 = 0xe7a3_7576_7792_02c1;
const GET_INVENTORY_ITEM: u64 = 0x3b54_6f76_68ff_1710;
const SLOT_SIZE: usize = 0x38;
const UNSUPPORTED: &str = "unsupported build";
const NOT_READY: &str = "inventory not ready";
const NO_SLOT: &str = "no slot";
const NOT_COMMITTED: &str = "not committed";
const NOT_CARRIED: &str = "not carried";

macro_rules! functions {
    ($($name:ident = $rva:literal => [$($byte:literal),+];)+) => {
        $(const $name: usize = $rva;)+
        const SIGNATURES: &[(usize, [u8; 12])] = &[$(($name, [$($byte),+])),+];
    };
}
functions! {
    PED_ENTITY  = 0x0526_e340 => [0x56,0x48,0x83,0xec,0x20,0xe8,0x86,0x8f,0x1c,0xfb,0x48,0x85];
    FROM_HANDLE = 0x050a_b0d0 => [0x48,0x83,0xec,0x28,0xe8,0x17,0x00,0x00,0x00,0x48,0x85,0xc0];
    READY       = 0x0012_9270 => [0x48,0x89,0xd0,0x48,0x85,0xd2,0x74,0x0a,0x89,0xca,0x48,0x89];
    NEW_TX      = 0x02ec_2410 => [0x48,0x83,0xec,0x28,0x89,0xd0,0x48,0x8d,0x54,0x24,0x27,0x44];
    FIND_SLOTS  = 0x008f_8c70 => [0x41,0x57,0x41,0x56,0x41,0x54,0x56,0x57,0x55,0x53,0x48,0x81];
    MAKE_CHANGE = 0x02eb_a520 => [0x41,0x57,0x41,0x56,0x56,0x57,0x55,0x53,0x48,0x81,0xec,0x48];
    ADD_CHANGE  = 0x015a_4f20 => [0x41,0x56,0x56,0x57,0x53,0x48,0x81,0xec,0x18,0x02,0x00,0x00];
    FREE_CHANGE = 0x00bf_e920 => [0x41,0x57,0x41,0x56,0x56,0x57,0x53,0x48,0x83,0xec,0x20,0x48];
    COMMIT      = 0x00da_aba0 => [0x56,0x57,0x53,0x48,0x83,0xec,0x20,0x48,0x89,0xd6,0x49,0x8b];
    FREE        = 0x04d9_c130 => [0xe9,0x1b,0x00,0x00,0x00,0xcc,0xcc,0xcc,0xcc,0xcc,0xcc,0xcc];
}

#[repr(C, align(16))]
struct Aligned<const N: usize>([u8; N]);

#[repr(C, align(16))]
struct PedRef([u64; 2]);

#[repr(C, align(16))]
struct SlotList {
    capacity: u32,
    count: u32,
    data: *mut u8,
    own: [u8; 4 * SLOT_SIZE],
}

type PedEntity = unsafe extern "system" fn(*const PedRef) -> usize;
type FromHandle = unsafe extern "system" fn(u32) -> usize;
type Ready = unsafe extern "system" fn(u32, u64) -> u32;
type NewTx = unsafe extern "system" fn(u64, u32, u8, u32) -> u64;
type FindSlots = unsafe extern "system" fn(u64, u32, i64, *mut SlotList, *mut u8, *mut u8) -> u8;
type MakeChange =
    unsafe extern "system" fn(*mut u8, u32, i64, *const u8, u32, u8, u32, *const u8, u64, u8);
type AddChange = unsafe extern "system" fn(u64, *mut u8, u8);
type Free = unsafe extern "system" fn(*mut u8);
type Commit = unsafe extern "system" fn(u64, *mut u32, *mut u64);
type DeleteTx = unsafe extern "system" fn(u64, u8);

pub(crate) fn tool(hash: u64) -> Option<u32> {
    let item = u32::try_from(hash).ok()?;
    INVENTORY_TOOLS.contains(&item).then_some(item)
}

fn read<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    pool::copy(address, &mut bytes).then_some(bytes)
}

fn image_matches(read: impl Fn(usize, &mut [u8]) -> bool) -> bool {
    let mut word = [0; 4];
    if !read(0, &mut word[..2]) || &word[..2] != b"MZ" || !read(0x3c, &mut word) {
        return false;
    }
    let nt = u32::from_le_bytes(word) as usize;
    (0x40..=0xfac).contains(&nt)
        && read(nt, &mut word)
        && word == *b"PE\0\0"
        && read(nt + 0x50, &mut word)
        && u32::from_le_bytes(word) == IMAGE_SIZE
        && SIGNATURES.iter().all(|(rva, want)| {
            let mut there = [0; 12];
            read(*rva, &mut there) && there == *want
        })
}

struct Engine(usize);

impl Engine {
    fn checked(m: &Mod) -> Result<Self, &'static str> {
        if let Some(base) = pool::title_at_hand()
            && image_matches(|offset, out| pool::copy(base + offset, out))
        {
            return Ok(Self(base));
        }
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Relaxed) {
            m.log("inventory tools: title size or function signature mismatch");
        }
        Err(UNSUPPORTED)
    }

    fn query(&self, ped: Guid) -> Option<u64> {
        let base = self.0;
        // SAFETY: checked entry points on this build, and the GUID is aligned.
        let entity = unsafe {
            std::mem::transmute::<usize, PedEntity>(base + PED_ENTITY)(&PedRef([ped.low, ped.high]))
        };
        let handle = u32::from_le_bytes(read(entity.checked_add(0x9c)?)?);
        if handle == 0 {
            return None;
        }
        // SAFETY: the title resolves its own inventory handle.
        let inv = unsafe { std::mem::transmute::<usize, FromHandle>(base + FROM_HANDLE)(handle) };
        let id = u32::from_le_bytes(read(inv.checked_add(0x0c)?)?);
        let storage = u64::from_le_bytes(read(inv.checked_add(0x10)?)?);
        let query = u64::from_le_bytes(read(inv.checked_add(0x198)?)?);
        if id == 0 || storage == 0 || !pool::copy(query as usize, &mut [0; 8]) {
            return None;
        }
        // SAFETY: id and storage came from this ped's live inventory.
        let ready = unsafe { std::mem::transmute::<usize, Ready>(base + READY)(id, storage) };
        (ready != 0).then_some(query)
    }

    fn slot(&self, query: u64, item: u32) -> Option<(u32, Aligned<SLOT_SIZE>)> {
        let base = self.0;
        let mut slots = SlotList {
            capacity: 4,
            count: 0,
            data: null_mut(),
            own: [0; 4 * SLOT_SIZE],
        };
        slots.data = slots.own.as_mut_ptr();
        // SAFETY: the checked slot search may replace data with a game allocation.
        let found = unsafe {
            std::mem::transmute::<usize, FindSlots>(base + FIND_SLOTS)(
                query,
                item,
                1,
                &raw mut slots,
                null_mut(),
                null_mut(),
            )
        };
        let inline = slots.data == slots.own.as_mut_ptr();
        let limit = slots.count.min(if inline { 4 } else { 8 }) as usize;
        let winner = (0..if found != 0 && !slots.data.is_null() {
            limit
        } else {
            0
        })
            .find_map(|i| {
                let entry = read::<SLOT_SIZE>((slots.data as usize).checked_add(i * SLOT_SIZE)?)?;
                let slot_id = u32::from_le_bytes(entry[0x30..0x34].try_into().unwrap());
                (slot_id != 0 && entry[..8] != [0; 8] && entry[8..16] != [0; 8])
                    .then_some((slot_id, Aligned(entry)))
            });
        if !inline && !slots.data.is_null() {
            // SAFETY: only the title's slot allocation goes back to its allocator.
            unsafe { std::mem::transmute::<usize, Free>(base + FREE)(slots.data) };
        }
        winner
    }

    fn cancel(&self, tx: u64) {
        let entry = || {
            let vtable = usize::from_le_bytes(read(tx as usize)?);
            let delete = usize::from_le_bytes(read(vtable.checked_add(3 * size_of::<usize>())?)?);
            let rva = delete.checked_sub(self.0)?;
            (rva < IMAGE_SIZE as usize && read::<1>(delete).is_some()).then_some(delete)
        };
        if let Some(delete) = entry() {
            // SAFETY: the just-created title transaction owns this virtual destructor.
            unsafe { std::mem::transmute::<usize, DeleteTx>(delete)(tx, 1) };
        }
    }

    fn add(&self, query: u64, item: u32) -> Result<(), &'static str> {
        let base = self.0;
        let none = u32::from_le_bytes(read(base + NO_TRANSACTION).ok_or(UNSUPPORTED)?);
        let instance = Aligned::<16>(read(base + NEW_INSTANCE).ok_or(UNSUPPORTED)?);
        let mut transaction = none;
        // SAFETY: these are the checked Win64 entry points, with the live query.
        let mut tx =
            unsafe { std::mem::transmute::<usize, NewTx>(base + NEW_TX)(query, REASON, 0, 0) };
        if tx == 0 {
            return Err(NOT_COMMITTED);
        }
        let Some((id, slot)) = self.slot(query, item) else {
            self.cancel(tx);
            return Err(NO_SLOT);
        };
        let mut change = Aligned([0; 0x200]);
        // SAFETY: the slot and buffers have the sizes and alignment the game expects.
        unsafe {
            std::mem::transmute::<usize, MakeChange>(base + MAKE_CHANGE)(
                change.0.as_mut_ptr(),
                item,
                1,
                slot.0.as_ptr(),
                id,
                0,
                REASON,
                instance.0.as_ptr(),
                0,
                1,
            );
            std::mem::transmute::<usize, AddChange>(base + ADD_CHANGE)(
                tx,
                change.0.as_mut_ptr(),
                0,
            );
            std::mem::transmute::<usize, Free>(base + FREE_CHANGE)(change.0.as_mut_ptr());
        }
        if read((tx as usize).saturating_add(0x16c))
            .map(u32::from_le_bytes)
            .unwrap_or(0)
            == 0
        {
            self.cancel(tx);
            return Err(NOT_COMMITTED);
        }
        // SAFETY: the title takes ownership of the transaction on commit.
        unsafe {
            std::mem::transmute::<usize, Commit>(base + COMMIT)(
                query,
                &raw mut transaction,
                &raw mut tx,
            )
        };
        (transaction != none).then_some(()).ok_or(NOT_COMMITTED)
    }
}

fn inventory_id(m: &Mod, ped: Guid) -> Option<i32> {
    m.call(
        n::_INVENTORY_GET_INVENTORY_ID_FROM_PED,
        &Args::new().guid(ped),
    )
    .map(|r| r.int())
    .filter(|&id| id != -1)
}

fn quantity(m: &Mod, id: i32, item: u32) -> Option<i32> {
    m.call(
        n::_INVENTORY_GET_INVENTORY_ITEM_COUNT_WITH_ITEMID,
        &Args::new().int(id).uint(item).bool(false),
    )
    .map(|r| r.int())
    .filter(|&n| n >= 0)
}

pub(crate) fn count(m: &Mod, ped: Guid, item: u32) -> Option<i32> {
    quantity(m, inventory_id(m, ped)?, item)
}

pub(crate) fn add_item(m: &Mod, ped: Guid, item: u32) -> Result<(), &'static str> {
    let engine = Engine::checked(m)?;
    let id = inventory_id(m, ped).ok_or(NOT_READY)?;
    if quantity(m, id, item).ok_or(NOT_READY)? >= 1 {
        return Ok(());
    }
    engine.add(engine.query(ped).ok_or(NOT_READY)?, item)?;
    (inventory_id(m, ped) == Some(id) && quantity(m, id, item).is_some_and(|after| after > 0))
        .then_some(())
        .ok_or(NOT_COMMITTED)
}

pub(crate) fn remove_item(m: &Mod, ped: Guid, item: u32) -> Result<(), &'static str> {
    let engine = Engine::checked(m)?;
    let id = inventory_id(m, ped).ok_or(NOT_READY)?;
    if quantity(m, id, item).ok_or(NOT_READY)? == 0 {
        return Err(NOT_CARRIED);
    }
    let (slot, _) = engine
        .slot(engine.query(ped).ok_or(NOT_READY)?, item)
        .ok_or(NO_SLOT)?;
    // A zero parent finds the inventory item. The owner returned by the slot search does not.
    let mut parent = Aligned([0; 32]);
    let mut guid = Aligned([0; 32]);
    let mut record = Aligned([0; 128]);
    if !m
        .call(
            GET_GUID_FROM_ITEM_ID,
            &Args::new()
                .int(id)
                .ptr(parent.0.as_mut_ptr())
                .uint(item)
                .uint(slot)
                .ptr(guid.0.as_mut_ptr()),
        )
        .is_some_and(|r| r.bool())
        || guid.0[..16] == [0; 16]
        || !m
            .call(
                GET_INVENTORY_ITEM,
                &Args::new()
                    .int(id)
                    .ptr(guid.0.as_mut_ptr())
                    .ptr(record.0.as_mut_ptr())
                    .bool(false),
            )
            .is_some_and(|r| r.bool())
        || record.0[0x10..0x14] != item.to_le_bytes()
    {
        return Err(NOT_CARRIED);
    }
    // The game drops the entry within a second, not on this tick: a count
    // read now still shows it. Success is the accepted removal of this entry.
    m.call(
        n::_REMOVE_WEAPON_FROM_PED_BY_GUID,
        &Args::new().guid(ped).ptr(guid.0.as_mut_ptr()).int(0),
    )
    .map(|_| ())
    .ok_or(NOT_COMMITTED)
}

#[test]
fn only_the_verified_tool_uses_inventory() {
    assert_eq!(tool(SNAP_GUN.into()), Some(SNAP_GUN));
    for weapon in [0x362c_337e, 0xd39b_acd9, 0x7f0a_f9fe, 0x1_ee91_6660] {
        assert_eq!(tool(weapon), None);
    }
}

#[test]
fn wrong_size_missing_bytes_or_changed_code_refuse_the_image() {
    let check = |size: u32, bad_rva: Option<usize>, missing: bool| {
        image_matches(|rva, out| {
            let size = size.to_le_bytes();
            let bytes: &[u8] = match rva {
                0 => b"MZ",
                0x3c => &[0x80, 0, 0, 0],
                0x80 => b"PE\0\0",
                0xd0 => &size,
                _ => match SIGNATURES.iter().find(|(at, _)| *at == rva) {
                    Some((_, signature)) => signature,
                    None => return false,
                },
            };
            if missing && bad_rva == Some(rva) {
                return false;
            }
            out.copy_from_slice(bytes);
            if bad_rva == Some(rva) {
                out[0] ^= 1;
            }
            true
        })
    };
    assert!(check(IMAGE_SIZE, None, false));
    assert!(!check(IMAGE_SIZE + 1, None, false));
    for (rva, _) in SIGNATURES {
        assert!(!check(IMAGE_SIZE, Some(*rva), false));
        assert!(!check(IMAGE_SIZE, Some(*rva), true));
    }
}
