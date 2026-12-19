//! Supported-build, read-only capture of per-item appearance keys. No raw title
//! pointers, opaque descriptors or renderer buffers are returned.
use super::{base, read, Guid, MOST};

/// The most pieces a person is drawn from that their record has room for: 43
/// blocks of three lie between its +168 and the next list's count at +2c4.
/// Not the most items a look may have: a story character in the clothes they
/// start in is drawn from 48, so one hat more and, held to that, neither
/// their colours could be read nor that anything was taken off (2026-12-13).
const DRAWN: usize = (0x2c0 - 0x168) / 8 * 3;
#[path = "outfit_hair.rs"]
pub(crate) mod hair;

const APPEARANCE: usize = 0x50a16e0;
const CONTEXT: usize = 0x2799490;
const VALID: usize = 0x3e47940;
/// The two catalogue lookups that say whether the game knows an item as a
/// wearable for a model's context, and the bytes they start with.
const CATALOG: [usize; 2] = [0x3e479a0, 0x65fb0];
const CATALOG_START: [u8; 8] = [0x0f, 0xb6, 0xc1, 0x48, 0x8d, 0x0c, 0x40, 0xc1];
const GUARDS: [(usize, [u8; 8]); 4] = [
    (APPEARANCE, [0x89,0xc8,0x25,0,0,0x3e,0,0x3d]),
    (CONTEXT, [0x56,0x48,0x83,0xec,0x20,0x31,0xd2,0x45]),
    (VALID, [0x56,0x53,0x48,0x83,0xec,0x28,0x44,0x89]),
    (0x8746b0, [0x41,0x57,0x41,0x56,0x56,0x57,0x53,0x48]),
];

struct Locked(usize);
impl Drop for Locked {
    fn drop(&mut self) {
        unsafe {
            let release: extern "system" fn(usize) = std::mem::transmute(self.0 + super::UNLOCK);
            release(self.0 + super::NATIVE_LOCK);
        }
    }
}
fn with_ped<R>(ped: Guid, f: impl FnOnce(usize, usize, u32) -> Option<R>) -> Option<R> {
    let b = base()?;
    if !GUARDS.iter().all(|(r, sig)| read::<[u8;8]>(b+r) == Some(*sig)) { return None }
    // Hold the same title lock as the wearing native for the entire read,
    // not just the lookup. No script callback, async work or logging inside.
    unsafe {
        let acquire: extern "system" fn(usize) = std::mem::transmute(b + super::LOCK);
        let lookup: extern "system" fn(*const Guid) -> usize = std::mem::transmute(b + super::PED_OBJECT);
        let context: extern "system" fn(usize) -> u32 = std::mem::transmute(b + CONTEXT);
        acquire(b + super::NATIVE_LOCK);
        let _guard = Locked(b);
        let obj = lookup(&ped);
        if obj == 0 { return None; }
        // Native wearing worker 0x3ea0432 and 0x3ea0454 uses model data
        // from this chain, passing zero if first pointer was null.
        let model = read::<usize>(obj.checked_add(0x20)?)?;
        if model == 0 { return None; }
        let data = read::<usize>(model.checked_add(0x60)?)?;
        if data == 0 { return None; }
        let ctx = context(data);
        if ctx > 1 { return None; }
        f(b, obj, ctx)
    }
}
fn valid(b: usize, ctx: u32, item: u32, variant: u32) -> bool {
    if item == 0 || variant == 0 { return false; }
    // Used by the descriptor constructor. Only accepts a named variant that
    // exists for this item in the local model context or its parent definition.
    unsafe {
        let check: extern "system" fn(u32,u32,u32)->u8 = std::mem::transmute(b+VALID);
        check(ctx,item,variant) != 0
    }
}
/// The body context of `ped`'s model (0 or 1), as the item checks read it.
pub(super) fn context_of(ped: Guid) -> Option<u32> {
    with_ped(ped, |_, _, ctx| Some(ctx))
}
/// Resolve the context locally; never accept a registry index from a peer.
pub fn variant_context(ped: Guid, item: u32, variant: u32) -> Option<u32> {
    with_ped(ped, |b, _, ctx| valid(b,ctx,item,variant).then_some(ctx))
}
/// Mirror both successful branches of _IS_PED_WEARING_CLOTHING_ITEM (+3ea03d0),
/// but distinguish unknown item/model, streaming and incomplete tables from
/// proven absence. Only previously confirmed equipment is ever queried here.
pub(super) fn checked_wearing(ped:Guid, expected_model:u64, item:u32) -> Option<bool> {
    if item==0 || expected_model==0 {return None;}
    with_ped(ped, |b,obj,ctx| {
        let model=read::<usize>(obj.checked_add(0x20)?)?;
        if model==0 || read::<u64>(model.checked_add(0x60)?)?!=expected_model {return None;}
        const A:usize=CATALOG[0];
        const B:usize=CATALOG[1];
        let sig=CATALOG_START;
        if read::<[u8;8]>(b+A)?!=sig || read::<[u8;8]>(b+B)?!=sig {return None;}
        let handle=read::<u32>(obj.checked_add(0x9c)?)?;
        let app=unsafe{
            let a:extern "system" fn(u32,u32)->usize=std::mem::transmute(b+A);
            let c:extern "system" fn(u32,u32)->usize=std::mem::transmute(b+B);
            if a(ctx,item)==0 && c(ctx,item)==0 {return None;}
            let get:extern "system" fn(u32)->usize=std::mem::transmute(b+APPEARANCE);
            get(handle)
        };
        if app==0 {return None;}
        let n=read::<u32>(app.checked_add(0x160)?)? as usize;
        let m=read::<u32>(app.checked_add(0x2c4)?)? as usize;
        if n>DRAWN || m>DRAWN {return None;}
        // Both empty is safe as evidence only when the base appearance is
        // loaded; otherwise an entity still streaming looks identical.
        if n==0 && m==0 {
            let roots=read::<u32>(app.checked_add(0x154)?)? as usize;
            let arr=read::<usize>(app.checked_add(0x158)?)?;
            if roots==0 || roots>MOST || arr==0 || read::<usize>(arr)?==0 {return None;}
        }
        for i in 0..n {
            let block=read::<usize>(app.checked_add(0x168+(i/3)*8)?)?;
            if block==0 {return None;}
            let rec=read::<usize>(block.checked_add((i%3)*40)?)?;
            if rec!=0 && read::<u32>(rec.checked_add(0x50)?)?==item {return Some(true);}
        }
        if m!=0 {
            let list=read::<usize>(app.checked_add(0x2c8)?)?;
            if list==0 {return None;}
            for i in 0..m {
                let rec=read::<usize>(list.checked_add(i*8)?)?;
                if rec!=0 && read::<u32>(rec)?==item {return Some(true);}
            }
        }
        Some(false)
    })
}

/// Whether the game knows `item` as clothing for `ped`'s model: it is in the
/// ordinary wearable catalogue, the same one `checked_wearing` and the
/// ordinary records need before they count anything as worn. None when the
/// model is not the one expected, or the lookups cannot be trusted.
pub(super) fn known_wearable(ped: Guid, expected_model: u64, item: u32) -> Option<bool> {
    if item == 0 || expected_model == 0 {
        return None;
    }
    with_ped(ped, |b, obj, ctx| {
        let model = read::<usize>(obj.checked_add(0x20)?)?;
        if model == 0 || read::<u64>(model.checked_add(0x60)?)? != expected_model {
            return None;
        }
        if CATALOG
            .iter()
            .any(|&rva| read::<[u8; 8]>(b + rva) != Some(CATALOG_START))
        {
            return None;
        }
        let known = CATALOG.iter().any(|&rva| {
            // SAFETY: the same lookups as `checked_wearing`, their first bytes just checked.
            let lookup: extern "system" fn(u32, u32) -> usize =
                unsafe { std::mem::transmute(b + rva) };
            lookup(ctx, item) != 0
        });
        Some(known)
    })
}

/// A missing entry is unknown (including the independent +2c8 branch of
/// the wearing query); it is not a default variant or a removal request.
pub fn active_variants(ped: Guid, items: &[u32]) -> Option<Vec<(u32,u32)>> {
    if items.len() > MOST || items.contains(&0) { return None; }
    render_pairs(ped,Some(items))
}

/// The clone worker (0x1AD8E10) walks this list without consulting inventory.
/// Each candidate still needs registry validation and the owner wearing query.
pub(super) fn render_pairs(ped: Guid, filter: Option<&[u32]>) -> Option<Vec<(u32,u32)>> {
    ordinary_records(ped,filter).map(|records|records.into_iter().filter_map(|(item,v)| v.map(|key|(item,key))).collect())
}

/// Only positive ordinary wearable IDs returned by the title's +160 wearing
/// lookup. A zero/unknown live variant never becomes the owner's "base".
/// The owner's separate wearing query still confirms each returned item.
pub(super) fn ordinary_render_items(ped:Guid)->Option<Vec<u32>> {
    ordinary_records(ped,None).map(|rs|rs.into_iter().map(|(item,_)|item).collect())
}

pub(super) fn classified_variant(v:u32, named:bool, base:bool)->Option<Option<u32>> {
    if v!=0 && named { Some(Some(v)) }
    else if base { Some(None) }
    else { None }
}

pub(super) fn ordinary_records(ped:Guid,filter:Option<&[u32]>)->Option<Vec<(u32,Option<u32>)>> {
    with_ped(ped, |b, obj, ctx| {
        let handle = read::<u32>(obj.checked_add(0x9c)?)?;
        let appearance = unsafe {
            let get: extern "system" fn(u32) -> usize = std::mem::transmute(b+APPEARANCE);
            get(handle)
        };
        if appearance == 0 { return None; }
        // 0x8746b0: grouped tables, three records per block, stride 40.
        // 0x4da2350 is identity; conservative cap for inline block pointers.
        let n=read::<u32>(appearance.checked_add(0x160)?)? as usize;
        if n > DRAWN { return None; }
        let mut result = Vec::new();
        for i in 0..n {
            let block=read::<usize>(appearance.checked_add(0x168+8*(i/3))?)?;
            if block==0 { return None; }
            let record=read::<usize>(block.checked_add(40*(i%3))?)?;
            if record==0 { continue; }
            let item=read::<u32>(record.checked_add(0x50)?)?;
            if item==0 || filter.is_some_and(|items| !items.contains(&item)) { continue; }
            let variant=read::<u32>(record.checked_add(0x3c)?)?;
            // +3e47940 calls +65fb0, exactly the ordinary catalog the game's
            // DESCRIBE constructor requires via +1a67880. Do not include
            // +2c8 group/parent records, unsupported effects or arbitrary IDs.
            let named=valid(b,ctx,item,variant);
            if let Some(key)=classified_variant(variant,named,!named && valid(b,ctx,item,0x44e21c90)) {
                result.push((item,key));
            }
        }
        result.sort_unstable();
        result.dedup();
        if result.windows(2).any(|w| w[0].0==w[1].0) { return None; }
        Some(result)
    })
}
/// Every piece `ped` is drawn with, as (item, category) (a piece's definition
/// keeps its category next to its item, at +54), and `f` run on them under
/// the same lock, with the title's base and the ped's object: what is read
/// can't change before `f` acts on it. Unlike [`ordinary_records`] no piece
/// is left out, so a category can be seen to hold one that wasn't read.
pub(super) fn with_drawn_categories<R>(ped: Guid, f: impl FnOnce(usize, usize, &[(u32, u32)]) -> Option<R>) -> Option<R> {
    with_ped(ped, |b, obj, _| {
        let handle = read::<u32>(obj.checked_add(0x9c)?)?;
        let appearance = unsafe {
            let get: extern "system" fn(u32) -> usize = std::mem::transmute(b+APPEARANCE);
            get(handle)
        };
        if appearance == 0 { return None; }
        let n=read::<u32>(appearance.checked_add(0x160)?)? as usize;
        if n > DRAWN { return None; }
        let mut categories = Vec::with_capacity(n);
        for i in 0..n {
            let block=read::<usize>(appearance.checked_add(0x168+8*(i/3))?)?;
            if block==0 { return None; }
            let record=read::<usize>(block.checked_add(40*(i%3))?)?;
            if record==0 { continue; }
            let item=read::<u32>(record.checked_add(0x50)?)?;
            categories.push((item, read::<u32>(record.checked_add(0x54)?)?));
        }
        f(b, obj, &categories)
    })
}
/// The name of the collection made at run time (kind 3) `ped` was made from. The
/// game writes it in the record it makes for a look (0xb46d54), which the ped
/// keeps. Seen in the game: 22 peds of 22, each with the name it was asked by.
/// `Some(None)` when every record was read and none is such a look; `None`
/// when any of it can't be read.
pub(super) fn made_from(ped: Guid) -> Option<Option<[u32; 2]>> {
    with_ped(ped, |b, obj, _| {
        let handle = read::<u32>(obj.checked_add(0x9c)?)?;
        let appearance = unsafe {
            let get: extern "system" fn(u32) -> usize = std::mem::transmute(b + APPEARANCE);
            get(handle)
        };
        if appearance == 0 { return None; }
        let n = read::<u32>(appearance.checked_add(0x154)?)? as usize;
        if n > MOST { return None; }
        let array = read::<usize>(appearance.checked_add(0x158)?)?;
        for i in 0..n {
            let record = read::<usize>(array.checked_add(i * 8)?)?;
            let d = read::<[u32; 3]>(record.checked_add(0x3e0)?)?;
            if d[2] & 15 == 3 {
                return Some(Some([d[0], d[1]]));
            }
        }
        Some(None)
    })
}
/// Positive = locally rebuilt the actual clone-selected named preset; known
/// None = selector was not a portable named preset. Outer None = unreadable.
pub(super) fn active_preset(ped: Guid) -> Option<Option<u32>> {
    const BUILD: usize = 0x27946f0;
    with_ped(ped, |b,obj,_| {
        if read::<[u8;8]>(b+BUILD)? != [0x56,0x48,0x83,0xec,0x20,0x48,0x89,0xce] { return None; }
        let handle = read::<u32>(obj.checked_add(0x9c)?)?;
        let appearance = unsafe {
            let get: extern "system" fn(u32)->usize = std::mem::transmute(b+APPEARANCE);
            get(handle)
        };
        if appearance == 0 { return None; }
        // 0xabf950 detects ANY kind 3; clone then builds process-local state.
        // Otherwise 0x1e706d6 selects the first record. Missing streaming
        // state isn't evidence that the currently selected preset was cleared.
        let n = read::<u32>(appearance.checked_add(0x154)?)? as usize;
        if n == 0 || n > MOST { return None; }
        let array = read::<usize>(appearance.checked_add(0x158)?)?;
        if array==0 { return None; }
        let mut first = [0u32;3];
        for i in 0..n {
            let record = read::<usize>(array.checked_add(i*8)?)?;
            if record==0 { return None; }
            let d=read::<[u32;3]>(record.checked_add(0x3e0)?)?;
            if d[2]&15 == 3 { return Some(None); }
            if i==0 { first=d; }
        }
        if first[0]==0 || first[2]&15!=4 || first[2] & 0x100 != 0 { return Some(None); }
        let model = read::<usize>(obj.checked_add(0x20)?)?;
        if model==0 { return None; }
        let data=read::<usize>(model.checked_add(0x60)?)?;
        if data==0 { return None; }
        let mut rebuilt=[0u32;3];
        // 0x3e98747: title-owned output buffer, ped model metadata, hash.
        // Never retain or transmit the raw descriptor. In particular, this
        // rejects indexed/child variants, not representable as the base key.
        unsafe {
            let build: extern "system" fn(*mut u32,usize,u32)->usize = std::mem::transmute(b+BUILD);
            build(rebuilt.as_mut_ptr(),data,first[0]);
        }
        if rebuilt[0] != first[0] || rebuilt[1] != first[1] || rebuilt[2] as u8 != first[2] as u8 { return Some(None); }
        Some(Some(first[0]))
    })
}


#[cfg(test)]
mod ordinary_record_tests {
    use super::classified_variant;
    #[test]
    fn base_available_preserves_membership_without_inventing_an_owner_variant() {
        assert_eq!(classified_variant(23,true,false),Some(Some(23)));
        assert_eq!(classified_variant(0,false,true),Some(None));
        assert_eq!(classified_variant(99,false,true),Some(None));
        assert_eq!(classified_variant(99,false,false),None);
        assert_eq!(classified_variant(0,true,false),None);
    }
}
