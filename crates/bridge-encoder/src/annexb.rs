//! Minimal H.264 Annex-B helpers: NAL scanning and access-unit splitting.

/// NAL unit types we care about.
pub const NAL_SLICE: u8 = 1;
pub const NAL_IDR: u8 = 5;
pub const NAL_SEI: u8 = 6;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;

/// Byte ranges of each NAL unit's payload (after the start code).
pub fn nal_units(data: &[u8]) -> Vec<(usize, usize)> {
    let mut starts = vec![];
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &s) in starts.iter().enumerate() {
        let mut e = if k + 1 < starts.len() {
            starts[k + 1] - 3
        } else {
            data.len()
        };
        // Trailing zero of a 4-byte start code belongs to the next NAL.
        while e > s && data[e - 1] == 0 && k + 1 < starts.len() {
            e -= 1;
        }
        if e > s {
            out.push((s, e));
        }
    }
    out
}

pub fn nal_type(data: &[u8], start: usize) -> u8 {
    data[start] & 0x1F
}

/// True if the access unit contains an IDR slice.
pub fn is_keyframe(au: &[u8]) -> bool {
    nal_units(au)
        .iter()
        .any(|&(s, _)| nal_type(au, s) == NAL_IDR)
}

/// Split an Annex-B byte stream into access units.
///
/// Rule (sufficient for encoder output without slice partitioning or
/// multiple slices that start a frame mid-AU): a new AU begins at an AUD,
/// or at SPS/PPS/SEI or a VCL NAL that follows a VCL NAL, where a VCL
/// NAL with `first_mb_in_slice == 0` starts a new picture.
pub fn split_access_units(data: &[u8]) -> Vec<Vec<u8>> {
    let nals = nal_units(data);
    let mut aus: Vec<Vec<u8>> = vec![];
    let mut cur: Vec<u8> = vec![];
    let mut cur_has_vcl = false;
    for &(s, e) in &nals {
        let t = nal_type(data, s);
        let is_vcl = t == NAL_SLICE || t == NAL_IDR;
        // first_mb_in_slice is ue(v); its first bit is 1 iff the value is 0.
        let first_slice = is_vcl && e > s + 1 && data[s + 1] & 0x80 != 0;
        let starts_new = cur_has_vcl
            && (t == NAL_AUD || t == NAL_SPS || t == NAL_PPS || t == NAL_SEI || first_slice);
        if starts_new {
            aus.push(std::mem::take(&mut cur));
            cur_has_vcl = false;
        }
        cur.extend_from_slice(&[0, 0, 0, 1]);
        cur.extend_from_slice(&data[s..e]);
        cur_has_vcl |= is_vcl;
    }
    if cur_has_vcl {
        aus.push(cur);
    }
    aus
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal(t: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 1, t];
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn splits_sps_pps_idr_then_p_frames() {
        let mut s = vec![];
        s.extend(nal(0x67, &[1, 2])); // SPS
        s.extend(nal(0x68, &[3])); // PPS
        s.extend(nal(0x65, &[0x88, 9])); // IDR, first_mb=0
        s.extend(nal(0x41, &[0x9A, 1])); // P, first_mb=0
        s.extend(nal(0x41, &[0x9A, 2])); // P, first_mb=0
        let aus = split_access_units(&s);
        assert_eq!(aus.len(), 3);
        assert!(is_keyframe(&aus[0]));
        assert!(!is_keyframe(&aus[1]));
        assert_eq!(nal_units(&aus[0]).len(), 3);
    }

    #[test]
    fn multi_slice_picture_stays_one_au() {
        let mut s = vec![];
        s.extend(nal(0x65, &[0x88])); // IDR slice, first_mb=0
        s.extend(nal(0x65, &[0x10])); // IDR slice, first_mb!=0 (same picture)
        s.extend(nal(0x41, &[0x80])); // next picture
        let aus = split_access_units(&s);
        assert_eq!(aus.len(), 2);
    }

    #[test]
    fn handles_three_byte_start_codes() {
        let s = [0, 0, 1, 0x65, 0x88, 0, 0, 1, 0x41, 0x80];
        let aus = split_access_units(&s);
        assert_eq!(aus.len(), 2);
    }
}
