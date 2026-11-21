//! Pokemon Unbound save format: parse (read-only) and the one verified edit.
//!
//! Everything here was checked against a real Unbound save, the section
//! table inside the ROM, and the game's own screens (Trainer Card, party
//! menu, save prompt):
//!
//! * 128 KiB flash image: two save slots of 14 sections x 4096 bytes
//!   (slots at 0x0000 and 0xE000), then four sections the editor never
//!   touches. Sections rotate inside a slot, so each one is found by the
//!   id in its footer, not by position.
//! * Footer (last 12 bytes of a section): id u16 @0xFF4, checksum u16
//!   @0xFF6, signature u32 @0xFF8 (0x01121999 in every Unbound save seen),
//!   save counter u32 @0xFFC. The newest valid slot is the active one.
//! * Section data sizes come from the ROM's own table (3 identical copies):
//!   id0 3876, ids1-3 4080, id4 3480, ids5-12 4080, id13 1104.
//! * Checksum: sum of the section's u32 words, then high half + low half.
//! * "SaveBlock2" = section id0; "SaveBlock1" = ids 1,2,3,4 concatenated.
//!
//! Verified fields: trainer name, trainer id (TID and SID), play time,
//! money, party size, and each party member's nickname, level and HP.
//! NOT available (not at the stock FireRed offsets in Unbound, location not
//! identified): badges, Pokedex, bag, species names, moves, stats, flags.
//!
//! Nothing in `parse` writes anything. `plan_money_edit` returns new bytes
//! for the caller to write; it never touches a file.

use std::fmt::Write as _;

pub const SAVE_LEN: usize = 0x20000;
pub const SLOT_LEN: usize = 0xE000;
pub const SECTION_LEN: usize = 0x1000;
pub const SECTIONS: usize = 14;
pub const SIGNATURE: u32 = 0x0112_1999;
/// Data bytes per section id (from the ROM's section table).
pub const SECTION_SIZES: [usize; SECTIONS] =
    [3876, 4080, 4080, 4080, 3480, 4080, 4080, 4080, 4080, 4080, 4080, 4080, 4080, 1104];
/// Stock game limit; Unbound was not seen to exceed it.
pub const MAX_MONEY: u32 = 999_999;

const SB2_NAME: usize = 0x00;
const SB2_TID: usize = 0x0A;
const SB2_SID: usize = 0x0C;
const SB2_HOURS: usize = 0x0E;
const SB2_MINUTES: usize = 0x10;
const SB2_SECONDS: usize = 0x11;
const SB2_KEY: usize = 0xF20;
const SB1_PARTY_COUNT: usize = 0x34;
const SB1_PARTY: usize = 0x38;
const SB1_MONEY: usize = 0x290;
const MON_LEN: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotInfo {
    pub valid: bool,
    pub counter: u32,
    /// Why the slot is not usable, when it is not.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyMon {
    pub nickname: String,
    pub level: u8,
    pub hp: u16,
    pub max_hp: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveInfo {
    pub slots: [SlotInfo; 2],
    pub active_slot: usize,
    pub counter: u32,
    pub name: String,
    pub trainer_id: u16,
    pub secret_id: u16,
    pub hours: u16,
    pub minutes: u8,
    pub seconds: u8,
    pub money: u32,
    pub party: Vec<PartyMon>,
    /// Non-zero means money would be stored encrypted; editing refuses.
    pub encryption_key: u32,
}

/// `bytes[o..o+n]` of `slot`'s section `id`, with its byte position.
struct Located {
    /// Byte offset of the section start inside the file.
    base: usize,
}

fn rd16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for w in data.chunks_exact(4) {
        sum = sum.wrapping_add(u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
    }
    ((sum >> 16).wrapping_add(sum & 0xFFFF)) as u16
}

/// Find each section id's position in a slot and check its footer and
/// checksum. Returns the slot summary and the section start offsets by id.
fn scan_slot(bytes: &[u8], slot: usize) -> (SlotInfo, [Option<Located>; SECTIONS]) {
    let mut found: [Option<Located>; SECTIONS] = Default::default();
    let mut counter = 0;
    let bad = |m: String, c: u32| SlotInfo { valid: false, counter: c, problem: Some(m) };
    for p in 0..SECTIONS {
        let base = slot * SLOT_LEN + p * SECTION_LEN;
        let sec = &bytes[base..base + SECTION_LEN];
        let id = rd16(sec, 0xFF4) as usize;
        let ck = rd16(sec, 0xFF6);
        let sig = rd32(sec, 0xFF8);
        let cnt = rd32(sec, 0xFFC);
        if sig != SIGNATURE {
            return (bad(format!("section {p}: unrecognised signature {sig:#010x}"), counter), found);
        }
        if id >= SECTIONS {
            return (bad(format!("section {p}: bad id {id}"), counter), found);
        }
        if found[id].is_some() {
            return (bad(format!("section id {id} appears twice"), counter), found);
        }
        if checksum(&sec[..SECTION_SIZES[id]]) != ck {
            return (bad(format!("section id {id}: checksum mismatch"), counter), found);
        }
        if p == 0 {
            counter = cnt;
        } else if cnt != counter {
            return (bad(format!("section id {id}: save counter differs within the slot"), counter), found);
        }
        found[id] = Some(Located { base });
    }
    (SlotInfo { valid: true, counter, problem: None }, found)
}

/// FireRed text decoding for the characters Unbound names use; anything
/// else becomes `?` so nothing is silently dropped.
pub fn decode_text(b: &[u8]) -> String {
    let mut s = String::new();
    for &c in b {
        match c {
            0xFF => break,
            0x00 => s.push(' '),
            0xA1..=0xAA => s.push((b'0' + (c - 0xA1)) as char),
            0xBB..=0xD4 => s.push((b'A' + (c - 0xBB)) as char),
            0xD5..=0xEE => s.push((b'a' + (c - 0xD5)) as char),
            0xAB => s.push('!'),
            0xAC => s.push('?'),
            0xAD => s.push('.'),
            0xAE => s.push('-'),
            0xB8 => s.push(','),
            0xBA => s.push('/'),
            0x1B => s.push('\u{e9}'),
            _ => s.push('?'),
        }
    }
    s
}

/// SaveBlock1 field access across sections 1..=4 (each 4080 bytes, except
/// the last). Returns (file offset of the byte) for a SaveBlock1 offset.
fn sb1_pos(secs: &[Option<Located>; SECTIONS], off: usize) -> Option<usize> {
    let mut rem = off;
    for id in 1..=4 {
        let size = SECTION_SIZES[id];
        if rem < size {
            return secs[id].as_ref().map(|l| l.base + rem);
        }
        rem -= size;
    }
    None
}

fn sb1_u8(bytes: &[u8], secs: &[Option<Located>; SECTIONS], off: usize) -> Option<u8> {
    sb1_pos(secs, off).map(|p| bytes[p])
}

/// A value that must not straddle a section boundary.
fn sb1_range<'a>(bytes: &'a [u8], secs: &[Option<Located>; SECTIONS], off: usize, len: usize) -> Option<&'a [u8]> {
    let a = sb1_pos(secs, off)?;
    let b = sb1_pos(secs, off + len - 1)?;
    (b == a + len - 1).then(|| &bytes[a..a + len])
}

/// Parse a save image. Read-only: the input is never modified.
pub fn parse(bytes: &[u8]) -> Result<SaveInfo, String> {
    if bytes.len() != SAVE_LEN {
        return Err(format!(
            "not an Unbound save: expected {SAVE_LEN} bytes (128 KiB), found {}",
            bytes.len()
        ));
    }
    let (s0, sec0) = scan_slot(bytes, 0);
    let (s1, sec1) = scan_slot(bytes, 1);
    let active = match (s0.valid, s1.valid) {
        (true, true) => usize::from(s1.counter > s0.counter),
        (true, false) => 0,
        (false, true) => 1,
        (false, false) => {
            return Err(format!(
                "no valid save slot (slot 0: {}; slot 1: {})",
                s0.problem.as_deref().unwrap_or("?"),
                s1.problem.as_deref().unwrap_or("?")
            ))
        }
    };
    let secs = if active == 0 { &sec0 } else { &sec1 };
    let sb2 = secs[0].as_ref().ok_or("SaveBlock2 missing")?.base;
    let name = decode_text(&bytes[sb2 + SB2_NAME..sb2 + SB2_NAME + 8]);
    let party_count = sb1_u8(bytes, secs, SB1_PARTY_COUNT).ok_or("party count unreadable")? as usize;
    if party_count > 6 {
        return Err(format!("implausible party size {party_count}"));
    }
    let mut party = Vec::new();
    for i in 0..party_count {
        let m = sb1_range(bytes, secs, SB1_PARTY + i * MON_LEN, MON_LEN)
            .ok_or("party member straddles a section boundary")?;
        party.push(PartyMon {
            nickname: decode_text(&m[8..18]),
            level: m[0x54],
            hp: rd16(m, 0x56),
            max_hp: rd16(m, 0x58),
        });
    }
    let money = rd32(
        sb1_range(bytes, secs, SB1_MONEY, 4).ok_or("money unreadable")?,
        0,
    );
    Ok(SaveInfo {
        slots: [
            SlotInfo { valid: s0.valid, counter: s0.counter, problem: s0.problem },
            SlotInfo { valid: s1.valid, counter: s1.counter, problem: s1.problem },
        ],
        active_slot: active,
        counter: if active == 0 { s0.counter } else { s1.counter },
        name,
        trainer_id: rd16(bytes, sb2 + SB2_TID),
        secret_id: rd16(bytes, sb2 + SB2_SID),
        hours: rd16(bytes, sb2 + SB2_HOURS),
        minutes: bytes[sb2 + SB2_MINUTES],
        seconds: bytes[sb2 + SB2_SECONDS],
        money,
        party,
        encryption_key: rd32(bytes, sb2 + SB2_KEY),
    })
}

// ------------------------------------------------------------------ edit

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub label: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditPlan {
    pub new_bytes: Vec<u8>,
    pub changes: Vec<Change>,
    /// Byte ranges (start, len) that differ from the original.
    pub changed_ranges: Vec<(usize, usize)>,
}

/// Thousands separators: 12345 -> "12,345".
pub fn group(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Build the edited image for a new money value. Pure: returns bytes, the
/// caller owns backup, atomic write and verification.
pub fn plan_money_edit(bytes: &[u8], new_money: u32) -> Result<EditPlan, String> {
    if new_money > MAX_MONEY {
        return Err(format!("money must be between 0 and {}", group(MAX_MONEY)));
    }
    let info = parse(bytes)?;
    if info.encryption_key != 0 {
        return Err("this save uses a non-zero encryption key; money editing is not verified for it".into());
    }
    let slot = info.active_slot;
    let (_, secs) = scan_slot(bytes, slot);
    let sec1 = secs[1].as_ref().ok_or("section 1 missing")?;
    let money_at = sb1_pos(&secs, SB1_MONEY).ok_or("money location unavailable")?;
    debug_assert!(money_at >= sec1.base && money_at + 4 <= sec1.base + SECTION_SIZES[1]);
    let mut out = bytes.to_vec();
    out[money_at..money_at + 4].copy_from_slice(&new_money.to_le_bytes());
    let ck_at = sec1.base + 0xFF6;
    let old_ck = rd16(bytes, ck_at);
    let new_ck = checksum(&out[sec1.base..sec1.base + SECTION_SIZES[1]]);
    out[ck_at..ck_at + 2].copy_from_slice(&new_ck.to_le_bytes());
    let mut changes = vec![Change {
        label: "Money".into(),
        from: group(info.money),
        to: group(new_money),
    }];
    let mut detail = String::new();
    let _ = write!(detail, "slot {slot} (the active one), section 1");
    changes.push(Change {
        label: "Section checksum".into(),
        from: format!("{old_ck:#06x}"),
        to: format!("{new_ck:#06x}"),
    });
    changes.push(Change { label: "Where".into(), from: detail, to: "the other slot is left unchanged".into() });
    let changed_ranges = diff_ranges(bytes, &out);
    Ok(EditPlan { new_bytes: out, changes, changed_ranges })
}

pub fn diff_ranges(a: &[u8], b: &[u8]) -> Vec<(usize, usize)> {
    let n = a.len().min(b.len());
    let mut v = Vec::new();
    let mut i = 0;
    while i < n {
        if a[i] != b[i] {
            let start = i;
            while i < n && a[i] != b[i] {
                i += 1;
            }
            v.push((start, i - start));
        } else {
            i += 1;
        }
    }
    v
}

/// After writing: re-parse the result and confirm that only the money and
/// the section checksum changed, and that every other decoded field and
/// every other byte is exactly as before.
pub fn verify_money_edit(before: &[u8], after: &[u8], expected_money: u32) -> Result<(), String> {
    let a = parse(before)?;
    let b = parse(after).map_err(|e| format!("edited save no longer parses: {e}"))?;
    if b.money != expected_money {
        return Err(format!("money reads {} after the edit, expected {expected_money}", b.money));
    }
    let mut expect = a.clone();
    expect.money = expected_money;
    if b != expect {
        return Err("another decoded field changed during the edit".into());
    }
    let ranges = diff_ranges(before, after);
    let total: usize = ranges.iter().map(|r| r.1).sum();
    if total > 6 {
        return Err(format!("{total} bytes differ; at most 4 (money) + 2 (checksum) may change"));
    }
    Ok(())
}

#[cfg(test)]
pub mod testutil {
    use super::*;

    /// Build a synthetic but structurally valid save (no game data):
    /// slot 0 and slot 1 with the given counters, sections rotated.
    pub fn synth(counter0: u32, counter1: u32, money: u32) -> Vec<u8> {
        let mut b = vec![0xFFu8; SAVE_LEN];
        for (slot, counter) in [(0usize, counter0), (1usize, counter1)] {
            let rot = if slot == 0 { 4 } else { 2 };
            let mut data: Vec<Vec<u8>> = (0..SECTIONS).map(|id| vec![0u8; SECTION_LEN.max(SECTION_SIZES[id])]).collect();
            // SaveBlock2
            let sb2 = &mut data[0];
            sb2[0..8].copy_from_slice(&[0xBB, 0xD5, 0xD5, 0xD5, 0xD5, 0xD5, 0xD5, 0xFF]); // "Aaaaaaa"
            sb2[SB2_TID..SB2_TID + 2].copy_from_slice(&39391u16.to_le_bytes());
            sb2[SB2_SID..SB2_SID + 2].copy_from_slice(&25195u16.to_le_bytes());
            sb2[SB2_HOURS..SB2_HOURS + 2].copy_from_slice(&1u16.to_le_bytes());
            sb2[SB2_MINUTES] = 11;
            sb2[SB2_SECONDS] = 20;
            // SaveBlock1: concatenate then split
            let mut sb1 = vec![0u8; 15720];
            sb1[SB1_PARTY_COUNT] = 1;
            let m = SB1_PARTY;
            sb1[m + 8..m + 18].copy_from_slice(&[0xC1, 0xD5, 0xE6, 0xE0, 0xDD, 0xE8, 0xD5, 0xE6, 0xFF, 0xFF]); // "Larvitar"-ish
            sb1[m + 0x54] = 11;
            sb1[m + 0x56..m + 0x58].copy_from_slice(&31u16.to_le_bytes());
            sb1[m + 0x58..m + 0x5A].copy_from_slice(&34u16.to_le_bytes());
            sb1[SB1_MONEY..SB1_MONEY + 4].copy_from_slice(&money.to_le_bytes());
            let mut off = 0;
            for id in 1..=4 {
                let n = SECTION_SIZES[id];
                data[id][..n].copy_from_slice(&sb1[off..off + n]);
                off += n;
            }
            for p in 0..SECTIONS {
                let id = (p + rot) % SECTIONS;
                let base = slot * SLOT_LEN + p * SECTION_LEN;
                let n = SECTION_SIZES[id];
                b[base..base + SECTION_LEN].fill(0);
                b[base..base + n].copy_from_slice(&data[id][..n]);
                let ck = checksum(&b[base..base + n]);
                b[base + 0xFF4..base + 0xFF6].copy_from_slice(&(id as u16).to_le_bytes());
                b[base + 0xFF6..base + 0xFF8].copy_from_slice(&ck.to_le_bytes());
                b[base + 0xFF8..base + 0xFFC].copy_from_slice(&SIGNATURE.to_le_bytes());
                b[base + 0xFFC..base + 0x1000].copy_from_slice(&counter.to_le_bytes());
            }
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::synth;
    use super::*;

    #[test]
    fn parses_synthetic_save_and_picks_newest_slot() {
        let b = synth(4, 5, 3848);
        let i = parse(&b).unwrap();
        assert_eq!(i.active_slot, 1);
        assert_eq!(i.counter, 5);
        assert_eq!(i.name, "Aaaaaaa");
        assert_eq!((i.trainer_id, i.secret_id), (39391, 25195));
        assert_eq!((i.hours, i.minutes, i.seconds), (1, 11, 20));
        assert_eq!(i.money, 3848);
        assert_eq!(i.party.len(), 1);
        assert_eq!((i.party[0].level, i.party[0].hp, i.party[0].max_hp), (11, 31, 34));
        let j = parse(&synth(7, 5, 1)).unwrap();
        assert_eq!(j.active_slot, 0);
    }

    #[test]
    fn rejects_wrong_size_and_corruption() {
        assert!(parse(&[0u8; 100]).is_err());
        let mut b = synth(4, 5, 10);
        // corrupt slot 1's data: the other slot becomes active
        b[SLOT_LEN + 5] ^= 0xFF;
        let i = parse(&b).unwrap();
        assert_eq!(i.active_slot, 0);
        assert!(!i.slots[1].valid);
        // corrupt both
        b[5] ^= 0xFF;
        assert!(parse(&b).is_err());
        // wrong signature
        let mut c = synth(4, 5, 10);
        c[0xFF8] ^= 1;
        assert!(!parse(&c).unwrap().slots[0].valid);
    }

    #[test]
    fn checksum_matches_reference_fold() {
        // words 1,2,0x10000: sum 0x10003 -> 1 + 3 = 4
        let mut d = vec![0u8; 12];
        d[0] = 1;
        d[4] = 2;
        d[10] = 1;
        assert_eq!(checksum(&d), 4);
    }

    #[test]
    fn money_edit_changes_only_money_and_checksum() {
        let b = synth(4, 5, 3848);
        let plan = plan_money_edit(&b, 123_456).unwrap();
        assert_eq!(parse(&plan.new_bytes).unwrap().money, 123_456);
        let total: usize = plan.changed_ranges.iter().map(|r| r.1).sum();
        assert!(total <= 6, "changed {total} bytes");
        verify_money_edit(&b, &plan.new_bytes, 123_456).unwrap();
        // the inactive slot is byte-identical
        assert_eq!(&b[..SLOT_LEN], &plan.new_bytes[..SLOT_LEN]);
        assert!(plan.changes.iter().any(|c| c.to.contains("123,456")));
    }

    #[test]
    fn money_edit_validates_limits_and_key() {
        let b = synth(4, 5, 3848);
        assert!(plan_money_edit(&b, MAX_MONEY + 1).is_err());
        assert!(plan_money_edit(&b, MAX_MONEY).is_ok());
        assert!(plan_money_edit(&b, 0).is_ok());
        assert!(plan_money_edit(&[0u8; 10], 5).is_err());
    }

    #[test]
    fn verify_catches_unrelated_damage() {
        let b = synth(4, 5, 3848);
        let mut plan = plan_money_edit(&b, 5000).unwrap();
        // flip a name byte but keep checksums consistent: still must fail
        let (_, secs) = scan_slot(&plan.new_bytes, 1);
        let base = secs[0].as_ref().unwrap().base;
        plan.new_bytes[base] = 0xBC;
        let ck = checksum(&plan.new_bytes[base..base + SECTION_SIZES[0]]);
        plan.new_bytes[base + 0xFF6..base + 0xFF8].copy_from_slice(&ck.to_le_bytes());
        assert!(verify_money_edit(&b, &plan.new_bytes, 5000).is_err());
    }

    #[test]
    fn grouping() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1,000");
        assert_eq!(group(1234567), "1,234,567");
    }

    #[test]
    fn text_decoding() {
        assert_eq!(decode_text(&[0xBB, 0xD5, 0xA1, 0xFF, 0xBB]), "Aa0");
        assert_eq!(decode_text(&[0x99]), "?");
    }

    /// Optional check against a real save: UNBOUND_SAVE_SAMPLE=<file>
    /// (never part of the repository). With UNBOUND_EDIT_OUT=<file> it also
    /// writes the money-edited copy for an in-game check.
    #[test]
    fn real_sample_if_provided() {
        let Some(p) = std::env::var_os("UNBOUND_SAVE_SAMPLE") else { return };
        let b = std::fs::read(&p).unwrap();
        let i = parse(&b).unwrap();
        eprintln!("SAMPLE {i:?}");
        if let Some(out) = std::env::var_os("UNBOUND_EDIT_OUT") {
            let m: u32 = std::env::var("UNBOUND_EDIT_MONEY").ok().and_then(|v| v.parse().ok()).unwrap_or(12345);
            let plan = plan_money_edit(&b, m).unwrap();
            verify_money_edit(&b, &plan.new_bytes, m).unwrap();
            eprintln!("changed ranges {:?}", plan.changed_ranges);
            std::fs::write(out, plan.new_bytes).unwrap();
        }
    }
}
