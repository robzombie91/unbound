//! C ABI for recompiled code (docs/architecture.md: "runtime library
//! (Rust, C ABI)").
//!
//! Generated C calls back into the runtime through a function-pointer
//! table (`RtApi`) — no dynamic symbol resolution needed in either
//! direction. The machine is passed as an opaque pointer.
//!
//! v0 contract: `interp_one` executes exactly one guest instruction at
//! the current PC (with BIOS HLE and cycle accounting) and returns the
//! next fetch address with the Thumb bit folded into bit 0 — the same
//! key format the block lookup table uses. Interrupt delivery and the
//! IRQ-return stub stay in the host loop at block boundaries.

use crate::exec;
use crate::machine::Machine;

/// Function table handed to generated code.
///
/// Layout contract with generated C: `Machine` and `Cpu` are `repr(C)`
/// with `cpu` first and `regs[16]` / `cpsr` as the leading CPU fields, so
/// `(uint32_t*)m` points at r0..r15 and `((uint32_t*)m)[16]` is CPSR.
#[repr(C)]
pub struct RtApi {
    pub interp_one: extern "C" fn(*mut core::ffi::c_void) -> u32,
    pub read8: extern "C" fn(*mut core::ffi::c_void, u32) -> u32,
    pub read16: extern "C" fn(*mut core::ffi::c_void, u32) -> u32,
    pub read32: extern "C" fn(*mut core::ffi::c_void, u32) -> u32,
    pub write8: extern "C" fn(*mut core::ffi::c_void, u32, u32),
    pub write16: extern "C" fn(*mut core::ffi::c_void, u32, u32),
    pub write32: extern "C" fn(*mut core::ffi::c_void, u32, u32),
    pub tick: extern "C" fn(*mut core::ffi::c_void, u32),
    /// Content guard for RAM-translated blocks: returns 1 iff the FNV-1a
    /// hash of `len` guest bytes at `addr` equals `expect`. One call per
    /// block entry; hashes the IWRAM slice directly on the fast path.
    pub guard: extern "C" fn(*mut core::ffi::c_void, u32, u32, u64) -> u32,
    /// Chain gate: returns 1 when chained native code must return to
    /// the dispatch loop — a frame completed, the CPU halted, or an
    /// interrupt became deliverable. Checked on chained back-edges so
    /// native loops cannot starve IRQ delivery or frame pacing.
    pub chain_gate: extern "C" fn(*mut core::ffi::c_void) -> u32,
}

const _: () = {
    assert!(std::mem::offset_of!(Machine, cpu) == 0);
    assert!(std::mem::offset_of!(crate::cpu::Cpu, regs) == 0);
    assert!(std::mem::offset_of!(crate::cpu::Cpu, cpsr) == 64);
};

macro_rules! mach {
    ($m:ident) => {
        unsafe { &mut *($m as *mut Machine) }
    };
}

extern "C" fn rt_chain_gate(m: *mut core::ffi::c_void) -> u32 {
    let mach = mach!(m);
    (mach.bus.frame_ready
        || mach.bus.halted
        || (mach.bus.irq_pending() && mach.cpu.cpsr & crate::cpu::FLAG_I == 0)) as u32
}

/// Native loads store their own address in `c[15]` before reading; a read of
/// unmapped memory (open bus) needs it to derive the executing code's prefetch.
#[inline(always)]
fn open_bus_pc(mach: &mut crate::Machine, a: u32) {
    let region = a >> 24;
    if region >= 0x10 || (region == 0 && a >= 0x4000) {
        mach.bus.fetch_key = mach.cpu.regs[15] | ((mach.cpu.cpsr >> 5) & 1);
    }
}
extern "C" fn rt_read8(m: *mut core::ffi::c_void, a: u32) -> u32 {
    let mach = mach!(m);
    open_bus_pc(mach, a);
    crate::Bus::read8(&mut mach.bus, a) as u32
}
extern "C" fn rt_read16(m: *mut core::ffi::c_void, a: u32) -> u32 {
    let mach = mach!(m);
    open_bus_pc(mach, a);
    crate::Bus::read16(&mut mach.bus, a) as u32
}
extern "C" fn rt_read32(m: *mut core::ffi::c_void, a: u32) -> u32 {
    let mach = mach!(m);
    open_bus_pc(mach, a);
    crate::Bus::read32(&mut mach.bus, a)
}
extern "C" fn rt_write8(m: *mut core::ffi::c_void, a: u32, v: u32) {
    crate::Bus::write8(&mut mach!(m).bus, a, v as u8)
}
extern "C" fn rt_write16(m: *mut core::ffi::c_void, a: u32, v: u32) {
    crate::Bus::write16(&mut mach!(m).bus, a, v as u16)
}
extern "C" fn rt_write32(m: *mut core::ffi::c_void, a: u32, v: u32) {
    crate::Bus::write32(&mut mach!(m).bus, a, v)
}
extern "C" fn rt_tick(m: *mut core::ffi::c_void, cycles: u32) {
    mach!(m).bus.tick(cycles as u64)
}

/// Content hash for RAM-resident block guards, shared by the emitter
/// (expected value baked into the generated code) and `rt_guard`.
/// Word-at-a-time: one dependent multiply per 8 bytes instead of per byte
/// (the byte-wise FNV chain was ~52% of a native run). Every step is a
/// bijection of the running hash for a fixed word and of the word for a
/// fixed hash, so a change confined to one 8-byte word is always seen; the
/// xor-shift keeps a flipped top bit from cancelling in the next word.
/// The length is mixed in and the 0..7 tail bytes are zero-padded.
#[inline]
pub fn guard_hash(bytes: &[u8]) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ bytes.len() as u64;
    let mut it = bytes.chunks_exact(8);
    for c in &mut it {
        let w = u64::from_le_bytes(c.try_into().unwrap());
        h = (h ^ w).wrapping_mul(K);
        h ^= h >> 29;
    }
    let t = it.remainder();
    if !t.is_empty() {
        let mut w = 0u64;
        for (i, &b) in t.iter().enumerate() {
            w |= (b as u64) << (8 * i);
        }
        h = (h ^ w).wrapping_mul(K);
        h ^= h >> 29;
    }
    h
}

extern "C" fn rt_guard(m: *mut core::ffi::c_void, addr: u32, len: u32, expect: u64) -> u32 {
    let bus = &mut mach!(m).bus;
    let off = (addr & 0x7FFF) as usize;
    let eoff = (addr & 0x3_FFFF) as usize;
    let h = if addr >> 24 == 3 && off + len as usize <= bus.iwram.len() {
        guard_hash(&bus.iwram[off..off + len as usize])
    } else if addr >> 24 == 2 && eoff + len as usize <= bus.ewram.len() {
        guard_hash(&bus.ewram[eoff..eoff + len as usize])
    } else {
        let v: Vec<u8> = (0..len)
            .map(|i| crate::Bus::read8(bus, addr.wrapping_add(i)))
            .collect();
        guard_hash(&v)
    };
    (h == expect) as u32
}

/// A translated block: `key` is the guest address with bit 0 = Thumb.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RcgBlock {
    pub key: u32,
    pub func: extern "C" fn(*const RtApi, *mut core::ffi::c_void) -> u32,
}

pub extern "C" fn rt_interp_one(m: *mut core::ffi::c_void) -> u32 {
    let m = unsafe { &mut *(m as *mut Machine) };
    let region = (m.cpu.regs[15] >> 24) as usize & 0xF;
    let instr = if m.bus.real_bios {
        exec::step_cached(&mut m.cpu, &mut m.bus, &mut m.decode_cache)
    } else {
        exec::step_hle_cached(&mut m.cpu, &mut m.bus, &mut m.decode_cache)
    };
    m.bus.tick(crate::machine::instr_cost(region, &instr));
    m.cpu.regs[15] | m.cpu.thumb() as u32
}

pub const RT_API: RtApi = RtApi {
    interp_one: rt_interp_one,
    read8: rt_read8,
    read16: rt_read16,
    read32: rt_read32,
    write8: rt_write8,
    write16: rt_write16,
    write32: rt_write32,
    tick: rt_tick,
    guard: rt_guard,
    chain_gate: rt_chain_gate,
};

#[cfg(test)]
mod guard_tests {
    use super::guard_hash;

    #[test]
    fn detects_every_single_bit_flip_and_adjacent_top_bits() {
        let base: Vec<u8> = (0..61u32).map(|i| (i * 37 + 11) as u8).collect();
        let h0 = guard_hash(&base);
        for i in 0..base.len() {
            for bit in 0..8 {
                let mut v = base.clone();
                v[i] ^= 1 << bit;
                assert_ne!(guard_hash(&v), h0, "byte {i} bit {bit}");
            }
        }
        // top bit of two consecutive words (cancelled in plain word-FNV)
        let mut v = base.clone();
        v[7] ^= 0x80;
        v[15] ^= 0x80;
        assert_ne!(guard_hash(&v), h0);
        // length matters
        assert_ne!(guard_hash(&base[..60]), guard_hash(&base[..61]));
        assert_ne!(guard_hash(&[0u8; 8]), guard_hash(&[0u8; 16]));
    }

    #[test]
    fn rt_guard_invalidates_on_code_change_in_iwram_and_ewram() {
        use super::rt_guard;
        use crate::{Bus, Machine};
        let mut m = Machine::new(vec![0u8; 0x200]);
        let mp = &mut m as *mut Machine as *mut core::ffi::c_void;
        for (base, len) in [(0x0300_0100u32, 38u32), (0x0200_0200u32, 30u32)] {
            for i in 0..len {
                m.bus.write8(base + i, (i * 13 + 5) as u8);
            }
            let bytes: Vec<u8> = (0..len).map(|i| m.bus.read8(base + i)).collect();
            let h = guard_hash(&bytes);
            assert_eq!(rt_guard(mp, base, len, h), 1);
            // each write width (byte, halfword, word), first/middle/last byte
            for (a, w) in [(0, 8), (len / 2, 16), (len - 4, 32), (len - 1, 8)] {
                let before: Vec<u8> = (0..4).map(|i| m.bus.read8(base + a + i)).collect();
                match w {
                    8 => m.bus.write8(base + a, bytes[a as usize] ^ 0x40),
                    16 => m.bus.write16(base + a, 0xBEEF),
                    _ => m.bus.write32(base + a, 0xDEAD_BEEF),
                }
                assert_eq!(rt_guard(mp, base, len, h), 0, "base {base:x} off {a} w {w}");
                for (i, b) in before.iter().enumerate() {
                    m.bus.write8(base + a + i as u32, *b);
                }
                assert_eq!(rt_guard(mp, base, len, h), 1);
            }
        }
    }
}
