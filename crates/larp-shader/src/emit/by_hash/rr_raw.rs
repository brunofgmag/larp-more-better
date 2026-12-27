use super::Feed;
use crate::ir::Reg;

pub(in crate::emit) use larp_shader_abi::emit::rr::{
    RR_RAW_ALPHA as ALPHA, RR_RAW_CULL as CULL, RR_RAW_MATERIAL as MATERIAL,
    RR_RAW_OPAQUE as OPAQUE, RR_RAW_OPAQUE_SSR as OPAQUE_SSR,
    RR_RAW_WATER as WATER, RR_RAW_WATER_SSR as WATER_SSR,
};
pub use larp_shader_abi::emit::rr::{RR_RAW, RrRaw, rr_raw};
pub(super) const RR_RAW_TAG: u64 = 0x5252_5f52_4157_0001;
pub(in crate::emit) const PROBES: u64 = 0x2dc3_64df_5d32_78b8;
pub(in crate::emit) const THIN_PROBES: u64 = 0x940c_2635_dc13_12f4;
pub(in crate::emit) const CONES: u64 = 0x1171_43a2_78e9_a631;
pub(in crate::emit) const PROBE_PLACES: u64 = 0xb538_852f_58c9_9307;
pub(in crate::emit) const EXTRA_PROBE_PLACES: u64 = 0x39f0_e9ae_b156_a61c;
pub(in crate::emit) const WALKS: u16 = 1;
pub(in crate::emit) const MEANS: u16 = 2;
pub(in crate::emit) const MIXES: u16 = 4;
pub(in crate::emit) const SETTLES: u16 = 8;
pub(in crate::emit) const TURNS: u16 = 16;
pub(in crate::emit) const LIGHT_IN_TIME: u64 = 0x34fb_51b8_a031_2e82;

#[derive(Clone, Copy)]
pub(in crate::emit) struct Reserve {
    pub compare: usize,
    pub flags: (usize, u8),
}

pub(in crate::emit) fn reserve(hash: u64) -> Option<Reserve> {
    Some(match hash {
        PROBES => Reserve {
            compare: 0x1ff4,
            flags: (0x1f98, 16),
        },
        THIN_PROBES => Reserve {
            compare: 0x2cd4,
            flags: (0x2c74, 12),
        },
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub(in crate::emit) struct Averaged {
    pub flags: (usize, u8),
    pub compare: usize,
    pub sign: usize,
    pub weight: (usize, u8),
    pub darkness: [(usize, u8); 2],
}

pub(in crate::emit) fn averaged(hash: u64) -> Option<Averaged> {
    (hash == LIGHT_IN_TIME).then_some(Averaged {
        flags: (0x11f8, 20),
        compare: 0x1200,
        sign: 0x13b0,
        weight: (0x15bc, 34),
        darkness: [(0x102c, 35), (0x1098, 24)],
    })
}

fn settles_asked() -> bool {
    #[cfg(test)]
    if let Some(asked) = SETTLES_ASKED.get() {
        return asked;
    }
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| kept_on(std::env::var("LARP_RR_SETTLE").ok().as_deref()))
}

fn mixes_asked() -> bool {
    #[cfg(test)]
    if let Some(asked) = MIXES_ASKED.get() {
        return asked;
    }
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| kept_on(std::env::var("LARP_RR_RAW_LIGHT").ok().as_deref()))
}

pub(in crate::emit) static REPEATED_DRAWS: [(u64, usize); 19] = [
    (CONES, 0x230),
    (0x1990_de5f_0da4_0d2e, 0x1078),
    (0x20b2_9129_b7ef_19a1, 0x1070),
    (0x280c_a1bc_1c66_1b09, 0x3b4),
    (PROBES, 0x3b0),
    (0x4ffb_e3ba_14ce_55f2, 0x3a4),
    (0x50d8_d611_c254_e5ed, 0x3c0),
    (0x6a6b_a6d6_4dfa_b671, 0x3c0),
    (0x6edb_bef1_8c70_bf09, 0x448),
    (0x6f21_79fb_967a_d15a, 0x3bc),
    (0x6f62_5801_5564_a908, 0xd30),
    (0x743d_2704_6a43_14fb, 0xd44),
    (THIN_PROBES, 0x1090),
    (0xc940_b98b_5601_d7a8, 0x1078),
    (0xd0e2_a82c_01b3_fdf1, 0x3a8),
    (0xd19c_3feb_e49c_9d35, 0x3c4),
    (0xdcfe_cfae_48dc_eed5, 0xd30),
    (0xfbfc_d5cf_080a_1ed0, 0xd00),
    (0xfd6b_ee80_8eca_9976, 0x210),
];

pub(in crate::emit) fn repeated_draw(hash: u64) -> Option<usize> {
    REPEATED_DRAWS.iter().find(|draw| draw.0 == hash).map(|draw| draw.1)
}

pub(in crate::emit) static LEAF_PATTERNS: [(u64, usize); 54] = [
    (0x124e_6552_2054_ae7a, 0x6a4),
    (0x12d3_eec7_a679_9464, 0x720),
    (0x15a9_fb25_edff_aa51, 0xa1c),
    (0x18ab_551e_9fb6_568d, 0xd90),
    (0x19e7_72d8_58b4_a688, 0xc70),
    (0x1b1a_663b_ba39_b53a, 0x6a4),
    (0x22c2_59d5_a0f4_897d, 0xd90),
    (0x299e_6a81_6971_632e, 0xb08),
    (0x2b8c_2800_f436_21d9, 0xd90),
    (0x2d3b_1c4e_36c5_31c8, 0x5c8),
    (0x308e_ca81_47ac_13e8, 0xc30),
    (0x35ac_0532_6ede_1019, 0xc30),
    (0x3dc9_2688_d60c_8ebd, 0xc70),
    (0x3dd3_2467_9c10_2356, 0xb80),
    (0x4357_3620_76b9_55db, 0xa28),
    (0x47ba_f2fb_bcf5_889a, 0xc70),
    (0x488b_335d_556e_f168, 0x14f0),
    (0x489d_d4da_b46b_5969, 0xfc),
    (0x4c4e_07f1_1423_456f, 0x530),
    (0x51eb_dc97_8564_eb15, 0xb08),
    (0x54dc_9548_c4be_099f, 0x7d0),
    (0x55ff_3249_33d1_9664, 0xb08),
    (0x5624_7687_72c4_3810, 0x530),
    (0x59b1_ba49_4f18_c894, 0xce0),
    (0x5a50_3d41_8a1b_63b6, 0xc70),
    (0x5e1e_b032_8d01_2f44, 0x7d0),
    (0x5e79_9366_a2ad_eccf, 0xb08),
    (0x64ea_0f34_28db_6a24, 0xc70),
    (0x6539_386a_badf_88c7, 0xc70),
    (0x659f_e9ca_e59d_bd88, 0xb78),
    (0x7115_e46a_79c7_8f98, 0x9ac),
    (0x7b3c_23f2_afa5_d9fd, 0x8e0),
    (0x85ad_487b_bb43_2c90, 0xbf0),
    (0x8656_aa60_01e1_a34e, 0x720),
    (0x8b80_bb84_637f_9118, 0x1610),
    (0x8ec6_5a49_1168_a569, 0x560),
    (0x954d_b251_8c90_1f7e, 0xfc),
    (0x9f6c_b640_bd03_4080, 0xbe4),
    (0xa7f5_165c_3ec2_e75b, 0x654),
    (0xafbd_83c8_d3eb_99c3, 0x9b8),
    (0xb281_8638_9b5b_9353, 0x560),
    (0xb8ca_32a6_899b_87fb, 0xcf4),
    (0xbe80_b557_f82d_a875, 0xc30),
    (0xbf63_784e_39c0_443b, 0x620),
    (0xc285_e7ce_0255_94ed, 0xd90),
    (0xc9a5_1377_925b_5b87, 0xd90),
    (0xcae8_e4cc_bf97_3af7, 0xc30),
    (0xd3bf_7d8d_c468_a3d7, 0x14f0),
    (0xe25e_167a_2d6b_6450, 0xd90),
    (0xee16_4cc7_cdb9_b7eb, 0x654),
    (0xf090_5e31_ccf4_0d8e, 0x1610),
    (0xf0e5_5943_500b_13be, 0x620),
    (0xf0fc_6436_f933_acaa, 0x8e0),
    (0xf1cd_7ea4_a363_7815, 0x5bc),
];

pub(in crate::emit) fn leaf_pattern(hash: u64) -> Option<usize> {
    LEAF_PATTERNS.binary_search_by_key(&hash, |leaf| leaf.0).ok().map(|at| LEAF_PATTERNS[at].1)
}

fn turns_asked() -> bool {
    #[cfg(test)]
    if let Some(asked) = TURNS_ASKED.get() {
        return asked;
    }
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| kept_on(std::env::var("LARP_LEAF_PATTERN_TURNS").ok().as_deref()))
}

#[derive(Clone, Copy)]
pub(in crate::emit) enum Frame {
    Held(usize, Reg),
    Constant { load: usize, byte: i32 },
}

#[derive(Clone, Copy)]
pub(in crate::emit) struct Walk {
    pub seed: (usize, Reg),
    pub frame: Frame,
    pub places: [(usize, Reg); 2],
}

impl Walk {
    pub const START: u32 = 0x3c6e_f35f;
    pub const ROUND: u32 = 16;
    pub const PLACES: u32 = 64;

    pub fn asked() -> bool {
        #[cfg(test)]
        if let Some(asked) = WALK_ASKED.get() {
            return asked;
        }
        static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ASKED.get_or_init(|| kept_on(std::env::var("LARP_LIGHT_WALK").ok().as_deref()))
    }
}

fn refused(asked: &str) -> bool {
    ["0", "off", "false", "no"].iter().any(|no| asked.eq_ignore_ascii_case(no))
}

fn kept_on(asked: Option<&str>) -> bool {
    !asked.map(str::trim).is_some_and(refused)
}

fn means_asked() -> bool {
    #[cfg(test)]
    if let Some(asked) = MEANS_ASKED.get() {
        return asked;
    }
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| kept_on(std::env::var("LARP_LIGHT_MEAN").ok().as_deref()))
}

pub(in crate::emit) fn walk(hash: u64) -> Option<Walk> {
    if super::gi_probes::stable_probes() {
        return None;
    }
    Some(match hash {
        PROBE_PLACES => Walk {
            seed: (0x1d0, Reg::S(45)),
            frame: Frame::Held(0xf0, Reg::S(2)),
            places: [(0x270, Reg::V(6)), (0x788, Reg::V(16))],
        },
        EXTRA_PROBE_PLACES => Walk {
            seed: (0x10a0, Reg::S(67)),
            frame: Frame::Constant { load: 0x70, byte: 0x28 },
            places: [(0x1100, Reg::S(12)), (0x2a15c, Reg::S(7))],
        },
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub(in crate::emit) struct Cones {
    pub draws: [(usize, u8); 2],
    pub sums: [(usize, u8); 4],
    pub after: [usize; 2],
    pub done: usize,
}

impl Cones {
    pub const TURNS: [[f32; 2]; 3] = [[64.0, 128.0], [128.0, 64.0], [192.0, 192.0]];
}

pub(in crate::emit) fn cones(hash: u64) -> Option<Cones> {
    (hash == CONES).then_some(Cones {
        draws: [(0x41c, 12), (0x3b4, 13)],
        sums: [(0x11bc, 15), (0x11d8, 17), (0x11e8, 12), (0x1208, 13)],
        after: [0x11f4, 0x1204],
        done: 0x1210,
    })
}

#[derive(Clone, Copy)]
pub(in crate::emit) struct Gloss {
    pub first: usize,
    pub probe: u8,
    pub light: [u8; 3],
    pub store: usize,
}

#[derive(Clone, Copy)]
pub(in crate::emit) struct Gather {
    pub probes: [(usize, u8); 4],
    pub weights: [(usize, u8); 4],
    pub gloss: [Gloss; 2],
}

pub(in crate::emit) fn gather(hash: u64) -> Option<Gather> {
    if super::gi_probes::clean_gather() {
        return None;
    }
    Some(match hash {
        PROBES => Gather {
            probes: [(0x1754, 21), (0x1908, 20), (0x1754, 19), (0x1760, 18)],
            weights: [(0x173c, 27), (0x18e8, 25), (0x18e8, 24), (0x18f4, 23)],
            gloss: [
                Gloss {
                    first: 0x2068,
                    probe: 28,
                    light: [11, 12, 13],
                    store: 0x24b0,
                },
                Gloss {
                    first: 0x24cc,
                    probe: 28,
                    light: [3, 4, 5],
                    store: 0x27f0,
                },
            ],
        },
        THIN_PROBES => Gather {
            probes: [(0x21c4, 30), (0x2370, 27), (0x21c4, 24), (0x21d0, 23)],
            weights: [(0x21ac, 51), (0x2350, 31), (0x2350, 28), (0x235c, 25)],
            gloss: [
                Gloss {
                    first: 0x2e70,
                    probe: 33,
                    light: [12, 13, 14],
                    store: 0x31b8,
                },
                Gloss {
                    first: 0x31d4,
                    probe: 33,
                    light: [3, 4, 5],
                    store: 0x34f8,
                },
            ],
        },
        _ => return None,
    })
}

#[cfg(test)]
thread_local! {
    pub(in crate::emit) static WALK_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    pub(in crate::emit) static MEANS_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    pub(in crate::emit) static MIXES_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    pub(in crate::emit) static SETTLES_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    pub(in crate::emit) static TURNS_ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn light(hash: u64) -> u16 {
    let walks = walk(hash).is_some() || repeated_draw(hash).is_some();
    let means = cones(hash).is_some() || gather(hash).is_some();
    let walks = if walks && Walk::asked() { WALKS } else { 0 };
    let means = if means && means_asked() { MEANS } else { 0 };
    let mixes = reserve(hash).is_some() || averaged(hash).is_some();
    let mixes = if mixes && mixes_asked() { MIXES } else { 0 };
    let settles = if averaged(hash).is_some() && settles_asked() { SETTLES } else { 0 };
    let turns = if leaf_pattern(hash).is_some() && turns_asked() { TURNS } else { 0 };
    walks | means | mixes | settles | turns
}

thread_local! {
    static RR_RAW_SCOPE: std::cell::Cell<Option<RrRaw>> = const { std::cell::Cell::new(None) };
}

pub(in crate::emit) fn with_rr_raw<R>(raw: RrRaw, f: impl FnOnce() -> R) -> R {
    crate::with_translation_setting(&RR_RAW_SCOPE, Some(raw), f)
}

pub(in crate::emit) fn scoped_rr_raw(hash: u64) -> Option<RrRaw> {
    let light = light(hash);
    if light != 0 {
        return Some(RrRaw { keep: light });
    }
    let raw = RR_RAW_SCOPE.get()?;
    if raw == RrRaw::HASHED {
        return RrRaw::hashed_output(hash).then_some(raw);
    }
    rr_raw(hash).then_some(RrRaw {
        keep: if hash == CULL { raw.keep & 0xfff } else { 0 },
    })
}

pub(super) fn feed_rr_raw(hash: u64, f: &mut Feed) -> bool {
    let Some(raw) = scoped_rr_raw(hash) else {
        return false;
    };
    f.u64(RR_RAW_TAG);
    if hash == CULL || raw.keep != 0 {
        f.u32(u32::from(raw.keep));
    }
    true
}

pub(in crate::emit) const DITHER: [usize; 8] = [
    0x334c, 0x3408, 0x34b8, 0x3730, 0x37dc, 0x3a68, 0x3b14, 0x3bc4,
];

#[derive(Clone, Copy)]
pub(in crate::emit) struct Prepass {
    pub frame: (usize, u8),
    pub constants: usize,
    pub table: usize,
    pub cvt: [usize; 2],
}

pub(in crate::emit) fn prepass(hash: u64) -> Option<Prepass> {
    Some(match hash {
        OPAQUE => Prepass {
            frame: (0x19dc, 56),
            constants: 0x1960,
            table: 0x1aac,
            cvt: [0x1abc, 0x1ab8],
        },
        WATER => Prepass {
            frame: (0x654, 4),
            constants: 0x5c8,
            table: 0x6dc,
            cvt: [0x6e8, 0x6ec],
        },
        WATER_SSR => Prepass {
            frame: (0x7b0, 26),
            constants: 0x74c,
            table: 0x80c,
            cvt: [0x818, 0x81c],
        },
        _ => return None,
    })
}


#[derive(Clone, Copy)]
pub(in crate::emit) struct HashedPrepass {
    pub pixels: [(usize, u8); 2],
    pub attempt: (usize, u8),
    pub frame: (usize, u8),
    pub table: usize,
    pub cvt: [usize; 2],
}

pub(in crate::emit) fn hashed_prepass(hash: u64) -> Option<HashedPrepass> {
    Some(match hash {
        OPAQUE_SSR => HashedPrepass {
            pixels: [(0x195c, 25), (0x1964, 26)],
            attempt: (0x1ac8, 29),
            frame: (0x1a3c, 64),
            table: 0x1ae8,
            cvt: [0x1af8, 0x1af4],
        },
        ALPHA => HashedPrepass {
            pixels: [(0x0858, 31), (0x0860, 30)],
            attempt: (0x09c8, 61),
            frame: (0x0944, 8),
            table: 0x09e4,
            cvt: [0x09f0, 0x09f4],
        },
        WATER => HashedPrepass {
            pixels: [(0x130, 4), (0x13c, 5)],
            attempt: (0x6c0, 25),
            frame: (0x654, 4),
            table: 0x6dc,
            cvt: [0x6e8, 0x6ec],
        },
        WATER_SSR => HashedPrepass {
            pixels: [(0x130, 4), (0x13c, 5)],
            attempt: (0x7f0, 27),
            frame: (0x7b0, 26),
            table: 0x80c,
            cvt: [0x818, 0x81c],
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyed(hash: u64) -> bool {
        feed_rr_raw(hash, &mut Feed(blake3::Hasher::new()))
    }

    #[test]
    fn the_light_edits_are_on_unless_refused() {
        for on in [None, Some(""), Some("1"), Some(" on "), Some("TRUE")] {
            assert!(kept_on(on), "{on:?}");
        }
        for off in [Some("0"), Some(" Off "), Some("false"), Some("no")] {
            assert!(!kept_on(off), "{off:?}");
        }
    }

    #[test]
    fn the_light_is_averaged_unless_refused_and_only_where_it_is_gathered() {
        for on in [None, Some(""), Some("1"), Some("mean")] {
            assert!(kept_on(on), "{on:?}");
        }
        for off in [Some("0"), Some(" Off "), Some("false"), Some("no")] {
            assert!(!kept_on(off), "{off:?}");
        }
        for hash in RR_RAW.into_iter().chain([PROBE_PLACES, EXTRA_PROBE_PLACES]).chain(REPEATED_DRAWS.map(|draw| draw.0)) {
            let gathered = [CONES, PROBES, THIN_PROBES].contains(&hash);
            let keys = [(false, false), (false, true), (true, false), (true, true)].map(|(walks, means)| {
                crate::with_translation_setting(&WALK_ASKED, Some(walks), || {
                    crate::with_translation_setting(&MEANS_ASKED, Some(means), || {
                        let keep = scoped_rr_raw(hash).map_or(0, |raw| raw.keep);
                        assert_eq!(keep & MEANS != 0, means && gathered, "{hash:016x}");
                        let mut feed = Feed(blake3::Hasher::new());
                        feed_rr_raw(hash, &mut feed).then(|| *feed.0.finalize().as_bytes())
                    })
                })
            });
            let kinds = keys.into_iter().collect::<std::collections::BTreeSet<_>>().len();
            let walked = walk(hash).is_some() || repeated_draw(hash).is_some();
            assert_eq!(kinds, (1 + usize::from(walked)) * (1 + usize::from(gathered)), "{hash:016x}");
        }
    }

    #[test]
    fn the_repeated_cones_split_the_turn_and_the_step_evenly_for_any_draw() {
        for own in 0..=255u32 {
            for draw in 0..2 {
                let mut parts: Vec<u32> = Cones::TURNS
                    .iter()
                    .map(|turn| (own + turn[draw] as u32) % 256)
                    .chain([own])
                    .collect();
                parts.sort_unstable();
                for pair in parts.windows(2) {
                    assert_eq!(pair[1] - pair[0], 64, "{own} {draw} {parts:?}");
                }
            }
        }
        for (pass, turn) in Cones::TURNS.iter().enumerate() {
            assert_eq!(turn[0], 64.0 * (pass + 1) as f32);
        }
    }

    #[test]
    fn only_the_leaves_turn_their_pattern() {
        assert!(LEAF_PATTERNS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for asked in [false, true] {
            crate::with_translation_setting(&TURNS_ASKED, Some(asked), || {
                for (hash, _) in LEAF_PATTERNS {
                    assert_eq!(scoped_rr_raw(hash), asked.then_some(RrRaw { keep: TURNS }), "{hash:016x}");
                    assert_eq!(keyed(hash), asked, "{hash:016x}");
                }
                for hash in RR_RAW.into_iter().chain([LIGHT_IN_TIME, PROBE_PLACES]).chain(REPEATED_DRAWS.map(|draw| draw.0)) {
                    assert_eq!(scoped_rr_raw(hash).map_or(0, |raw| raw.keep) & TURNS, 0, "{hash:016x}");
                }
            });
        }
    }

    #[test]
    fn only_the_reserve_light_is_mixed_and_only_its_memory_settles() {
        for hash in RR_RAW.into_iter().chain([LIGHT_IN_TIME, PROBE_PLACES]).chain(REPEATED_DRAWS.map(|draw| draw.0)) {
            for (mixes, settles) in [(false, false), (false, true), (true, false), (true, true)] {
                crate::with_translation_setting(&MIXES_ASKED, Some(mixes), || {
                    crate::with_translation_setting(&SETTLES_ASKED, Some(settles), || {
                        let keep = scoped_rr_raw(hash).map_or(0, |raw| raw.keep);
                        let mixed = [LIGHT_IN_TIME, PROBES, THIN_PROBES].contains(&hash);
                        assert_eq!(keep & MIXES != 0, mixes && mixed, "{hash:016x}");
                        assert_eq!(keep & SETTLES != 0, settles && hash == LIGHT_IN_TIME, "{hash:016x}");
                    })
                });
            }
        }
    }

    #[test]
    fn only_the_light_programs_join_the_raw_edits_with_the_walk() {
        assert!(REPEATED_DRAWS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let placed = [PROBE_PLACES, EXTRA_PROBE_PLACES];
        for hash in placed.into_iter().chain(REPEATED_DRAWS.map(|draw| draw.0)) {
            assert!(!rr_raw(hash), "{hash:016x}");
            assert_eq!(walk(hash).is_some(), placed.contains(&hash), "{hash:016x}");
            assert_eq!(repeated_draw(hash).is_some(), !placed.contains(&hash), "{hash:016x}");
            for asked in [false, true] {
                crate::with_translation_setting(&MIXES_ASKED, Some(false), || {
                    crate::with_translation_setting(&MEANS_ASKED, Some(false), || {
                        crate::with_translation_setting(&WALK_ASKED, Some(asked), || {
                            assert_eq!(scoped_rr_raw(hash), asked.then_some(RrRaw { keep: WALKS }), "{hash:016x}");
                            assert_eq!(keyed(hash), asked, "{hash:016x}");
                        })
                    })
                });
            }
        }
        crate::with_translation_setting(&WALK_ASKED, Some(true), || {
            for hash in RR_RAW {
                assert_eq!(scoped_rr_raw(hash), None, "{hash:016x}");
                assert!(!keyed(hash), "{hash:016x}");
            }
        });
    }
}
