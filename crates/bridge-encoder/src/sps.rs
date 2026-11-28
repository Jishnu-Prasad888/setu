//! H.264 SPS rewriting: declare "no frame reordering" in the VUI.
//!
//! Without VUI `bitstream_restriction` a conforming decoder must assume
//! `max_dec_frame_buffering` = MaxDpbFrames for the level (4 frames at
//! 1080p / level 4.2) and may hold that many pictures before output. The
//! Exynos decoder on the test tablet does exactly that: `vaapih264enc`
//! output decoded at ~85 ms p50 vs ~19 ms for `openh264enc`, whose SPS
//! carries `max_num_reorder_frames = 0`. We never send B-frames, so we can
//! state that truthfully for every encoder.
//!
//! [`ensure_no_reorder`] rewrites every SPS in an access unit to carry
//! `bitstream_restriction_flag = 1`, `max_num_reorder_frames = 0` and
//! `max_dec_frame_buffering = max(max_num_ref_frames, 1)`, leaving all other
//! fields bit-identical. An SPS that already restricts reordering, or that
//! we cannot parse, is passed through unchanged.

use crate::annexb::{NAL_SPS, nal_type, nal_units};

/// Returns a rewritten AU if any SPS in it needed patching, else `None`.
pub fn ensure_no_reorder(au: &[u8]) -> Option<Vec<u8>> {
    let nals = nal_units(au);
    let mut changed = false;
    let mut out = Vec::with_capacity(au.len() + 8);
    for &(s, e) in &nals {
        out.extend_from_slice(&[0, 0, 0, 1]);
        if nal_type(au, s) == NAL_SPS
            && let Some(p) = patch_sps_nal(&au[s..e])
        {
            out.extend_from_slice(&p);
            changed = true;
            continue;
        }
        out.extend_from_slice(&au[s..e]);
    }
    changed.then_some(out)
}

/// Patch one SPS NAL (header byte included, emulation prevention applied).
pub fn patch_sps_nal(nal: &[u8]) -> Option<Vec<u8>> {
    if nal.len() < 4 || nal[0] & 0x1F != NAL_SPS {
        return None;
    }
    let rbsp = unescape(&nal[1..]);
    let mut r = BitReader::new(&rbsp);
    let num_ref = parse_until_vui(&mut r)?;
    let vui_flag_pos = r.pos;
    let vui_present = r.u(1)? == 1;

    let mut w = BitWriter::default();
    w.copy_bits(&rbsp, 0, vui_flag_pos);
    w.put(1, 1); // vui_parameters_present_flag
    if vui_present {
        let start = r.pos;
        let restriction_present = skip_vui_until_restriction(&mut r)?;
        let flag_pos = r.pos;
        if restriction_present {
            // Already declared: keep the encoder's limits, only force
            // max_num_reorder_frames to 0 if it allows reordering.
            r.u(1)?; // bitstream_restriction_flag
            let mv_over = r.u(1)?;
            let limits = [r.ue()?, r.ue()?, r.ue()?, r.ue()?];
            if r.ue()? == 0 {
                return None;
            }
            let dpb = r.ue()?;
            w.copy_bits(&rbsp, start, flag_pos);
            w.put(1, 1);
            w.put(mv_over, 1);
            for v in limits {
                w.ue(v);
            }
            w.ue(0);
            w.ue(dpb.max(1));
        } else {
            w.copy_bits(&rbsp, start, flag_pos);
            write_restriction(&mut w, num_ref);
        }
    } else {
        // Minimal VUI: every optional block absent, then the restriction.
        for _ in 0..5 {
            w.put(0, 1); // aspect, overscan, video_signal, chroma_loc, timing
        }
        w.put(0, 1); // nal_hrd_parameters_present_flag
        w.put(0, 1); // vcl_hrd_parameters_present_flag
        w.put(0, 1); // pic_struct_present_flag
        write_restriction(&mut w, num_ref);
    }
    w.trailing();

    let mut out = vec![nal[0]];
    out.extend(escape(&w.bytes));
    Some(out)
}

fn write_restriction(w: &mut BitWriter, num_ref: u32) {
    w.put(1, 1); // bitstream_restriction_flag
    w.put(1, 1); // motion_vectors_over_pic_boundaries_flag (inferred default)
    w.ue(2); // max_bytes_per_pic_denom (inferred default)
    w.ue(1); // max_bits_per_mb_denom (inferred default)
    w.ue(15); // log2_max_mv_length_horizontal (inferred default)
    w.ue(15); // log2_max_mv_length_vertical (inferred default)
    w.ue(0); // max_num_reorder_frames
    w.ue(num_ref.max(1)); // max_dec_frame_buffering
}

/// Parse SPS fields up to (not including) vui_parameters_present_flag.
/// Returns max_num_ref_frames.
fn parse_until_vui(r: &mut BitReader) -> Option<u32> {
    let profile = r.u(8)?;
    r.u(8)?; // constraint flags + reserved
    r.u(8)?; // level_idc
    r.ue()?; // seq_parameter_set_id
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma = r.ue()?;
        if chroma == 3 {
            r.u(1)?;
        }
        r.ue()?;
        r.ue()?;
        r.u(1)?;
        if r.u(1)? == 1 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if r.u(1)? == 1 {
                    skip_scaling_list(r, if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    r.ue()?; // log2_max_frame_num_minus4
    match r.ue()? {
        0 => {
            r.ue()?;
        }
        1 => {
            r.u(1)?;
            r.se()?;
            r.se()?;
            for _ in 0..r.ue()? {
                r.se()?;
            }
        }
        _ => {}
    }
    let num_ref = r.ue()?;
    r.u(1)?; // gaps_in_frame_num_value_allowed_flag
    r.ue()?;
    r.ue()?;
    if r.u(1)? == 0 {
        r.u(1)?; // mb_adaptive_frame_field_flag
    }
    r.u(1)?; // direct_8x8_inference_flag
    if r.u(1)? == 1 {
        for _ in 0..4 {
            r.ue()?;
        }
    }
    Some(num_ref)
}

fn skip_scaling_list(r: &mut BitReader, size: usize) -> Option<()> {
    let (mut last, mut next) = (8i64, 8i64);
    for _ in 0..size {
        if next != 0 {
            next = (last + r.se()? + 256) % 256;
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

/// Skip VUI fields; stops *before* bitstream_restriction_flag and returns it.
fn skip_vui_until_restriction(r: &mut BitReader) -> Option<bool> {
    if r.u(1)? == 1 && r.u(8)? == 255 {
        r.u(16)?;
        r.u(16)?;
    }
    if r.u(1)? == 1 {
        r.u(1)?;
    }
    if r.u(1)? == 1 {
        r.u(4)?;
        if r.u(1)? == 1 {
            r.u(24)?;
        }
    }
    if r.u(1)? == 1 {
        r.ue()?;
        r.ue()?;
    }
    if r.u(1)? == 1 {
        r.u(32)?;
        r.u(32)?;
        r.u(1)?;
    }
    let nal_hrd = r.u(1)? == 1;
    if nal_hrd {
        skip_hrd(r)?;
    }
    let vcl_hrd = r.u(1)? == 1;
    if vcl_hrd {
        skip_hrd(r)?;
    }
    if nal_hrd || vcl_hrd {
        r.u(1)?; // low_delay_hrd_flag
    }
    r.u(1)?; // pic_struct_present_flag
    let pos = r.pos;
    let flag = r.u(1)? == 1;
    r.pos = pos;
    Some(flag)
}

fn skip_hrd(r: &mut BitReader) -> Option<()> {
    let cnt = r.ue()?;
    r.u(8)?;
    for _ in 0..=cnt {
        r.ue()?;
        r.ue()?;
        r.u(1)?;
    }
    r.u(20)?;
    Some(())
}

fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &b in data {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

fn escape(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + 4);
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn u(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.data.get(self.pos / 8)?;
            v = (v << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Some(v)
    }
    fn ue(&mut self) -> Option<u32> {
        let mut lz = 0;
        while self.u(1)? == 0 {
            lz += 1;
            if lz > 31 {
                return None;
            }
        }
        Some(((1u64 << lz) - 1 + u64::from(self.u(lz)?)) as u32)
    }
    fn se(&mut self) -> Option<i64> {
        let k = i64::from(self.ue()?);
        Some(if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) })
    }
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    nbits: usize,
}

impl BitWriter {
    fn put(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            if self.nbits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (v >> i) & 1 == 1 {
                *self.bytes.last_mut().unwrap() |= 1 << (7 - self.nbits % 8);
            }
            self.nbits += 1;
        }
    }
    fn ue(&mut self, v: u32) {
        let x = u64::from(v) + 1;
        let len = 64 - x.leading_zeros();
        self.put(0, len - 1);
        for i in (0..len).rev() {
            self.put(((x >> i) & 1) as u32, 1);
        }
    }
    fn copy_bits(&mut self, src: &[u8], from: usize, to: usize) {
        for p in from..to {
            self.put(u32::from((src[p / 8] >> (7 - p % 8)) & 1), 1);
        }
    }
    fn trailing(&mut self) {
        self.put(1, 1);
        while !self.nbits.is_multiple_of(8) {
            self.put(0, 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads back (vui_present, restriction, reorder, dec_buffering).
    fn inspect(nal: &[u8]) -> (bool, bool, Option<u32>, Option<u32>) {
        let rbsp = unescape(&nal[1..]);
        let mut r = BitReader::new(&rbsp);
        parse_until_vui(&mut r).unwrap();
        if r.u(1).unwrap() == 0 {
            return (false, false, None, None);
        }
        if !skip_vui_until_restriction(&mut r).unwrap() {
            return (true, false, None, None);
        }
        r.u(2).unwrap();
        for _ in 0..4 {
            r.ue().unwrap();
        }
        (true, true, Some(r.ue().unwrap()), Some(r.ue().unwrap()))
    }

    // Real SPS from vaapih264enc 1920x1080@60 (High, VUI w/ timing, no
    // bitstream_restriction) — the stream that decoded at 85 ms on Exynos.
    const VAAPI_SPS: &[u8] = &[
        0x67, 0x64, 0x00, 0x2a, 0xac, 0x72, 0x20, 0x1e, 0x00, 0x89, 0x79, 0x7f, 0xf0, 0x00, 0x10,
        0x00, 0x11, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x00, 0x03, 0x00, 0x78, 0xe0, 0x00, 0x00,
        0x04, 0xc4, 0xb4, 0x00, 0x00, 0x0e, 0x4e, 0x1c, 0x2f, 0x7b, 0xdc, 0xa0,
    ];

    #[test]
    fn adds_restriction_to_existing_vui() {
        let before = inspect(VAAPI_SPS);
        assert_eq!(before, (true, false, None, None));
        let p = patch_sps_nal(VAAPI_SPS).expect("patched");
        assert_eq!(inspect(&p), (true, true, Some(0), Some(1)));
        assert!(patch_sps_nal(&p).is_none(), "idempotent");
    }

    #[test]
    fn adds_vui_when_absent() {
        // Baseline 640x480 SPS without VUI.
        let mut w = BitWriter::default();
        w.put(66, 8);
        w.put(0xC0, 8);
        w.put(30, 8);
        w.ue(0); // sps id
        w.ue(0); // log2_max_frame_num_minus4
        w.ue(2); // poc type 2
        w.ue(1); // num_ref
        w.put(0, 1);
        w.ue(39); // width mbs - 1
        w.ue(29); // height map units - 1
        w.put(1, 1); // frame_mbs_only
        w.put(1, 1); // direct_8x8
        w.put(0, 1); // cropping
        w.put(0, 1); // vui
        w.trailing();
        let mut nal = vec![0x67];
        nal.extend(escape(&w.bytes));
        assert!(!inspect(&nal).0);
        let p = patch_sps_nal(&nal).unwrap();
        assert_eq!(inspect(&p), (true, true, Some(0), Some(1)));
    }

    #[test]
    fn rewrites_only_sps_in_au() {
        let mut au = vec![0, 0, 0, 1];
        au.extend_from_slice(VAAPI_SPS);
        au.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x30]);
        au.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84]);
        let out = ensure_no_reorder(&au).unwrap();
        let nals = nal_units(&out);
        assert_eq!(nals.len(), 3);
        assert_eq!(&out[nals[1].0..nals[1].1], &[0x68, 0xce, 0x3c, 0x30]);
        assert_eq!(&out[nals[2].0..nals[2].1], &[0x65, 0x88, 0x84]);
        assert!(ensure_no_reorder(&out).is_none());
    }

    #[test]
    fn emulation_prevention_roundtrip() {
        let raw = [0u8, 0, 1, 0, 0, 0, 0, 0, 3, 7];
        assert_eq!(unescape(&escape(&raw)), raw);
    }
}
