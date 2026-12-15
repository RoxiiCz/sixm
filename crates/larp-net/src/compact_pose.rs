//! Server -> receiver only. Each packet stands alone: no baseline, ACK or
//! other peer state. Leave the SXR2 mask, translations, clips and stamp intact.
use crate::proto::{MAX_POSE, decode_pose};
use bytes::Bytes;
pub(crate) const TAG: u8 = 0x81;
const LIMIT: usize = 9 + MAX_POSE;

fn layout(b: &[u8], compact: bool) -> Option<(usize, usize)> {
    if b.len() > LIMIT || b.get(9..13)? != b"SXR2" {
        return None;
    }
    let n = u16::from_le_bytes(b.get(21..23)?.try_into().ok()?) as usize;
    if !(40..=4095).contains(&n) {
        return None;
    }
    let start = 27 + n.div_ceil(8);
    let mask = b.get(27..start)?;
    if n % 8 != 0 && mask.last()? >> (n % 8) != 0 {
        return None;
    }
    let count = mask.iter().map(|a| a.count_ones() as usize).sum::<usize>();
    if count < 40 || start + 6 * count >= LIMIT {
        return None;
    }
    let payload = if compact { 5 + 4 * count } else { 6 * count };
    let tail = b.get(start + payload..)?;
    let places = *tail.first()? as usize;
    if places > 6 || start + 6 * count + tail.len() > LIMIT {
        return None;
    }
    for entry in tail.get(1..1 + 8 * places)?.chunks_exact(8) {
        if usize::from(u16::from_le_bytes([entry[0], entry[1]])) >= n {
            return None;
        }
    }
    let clips = tail.get(1 + 8 * places..)?;
    if !clips.is_empty() {
        let size = clips.len();
        if !matches!(size, 19 | 35 | 51)
            || clips[size - 3] as usize != size / 16
            || !clips.ends_with(&[0x5c, 0x1c])
        {
            return None;
        }
    }
    Some((start, count))
}

// 0..32766 to 0..1022 and back, round to nearest with exact zero (centre).
fn quantize(bits: u64) -> Option<u32> {
    let mut out = (bits & 3) as u32;
    for k in 0..3 {
        let x = ((bits >> (2 + 15 * k)) & 32767) as u32;
        if x == 32767 {
            return None;
        }
        out |= ((x * 511 + 8191) / 16383) << (2 + 10 * k);
    }
    Some(out)
}
fn restore(bits: u32) -> Option<u64> {
    let mut out = u64::from(bits & 3);
    for k in 0..3 {
        let x = (bits >> (2 + 10 * k)) & 1023;
        if x == 1023 {
            return None;
        }
        out |= u64::from((x * 16383 + 255) / 511) << (2 + 15 * k);
    }
    Some(out)
}
pub(crate) fn pack(b: &[u8]) -> Option<Bytes> {
    decode_pose(b)?;
    let (start, count) = layout(b, false)?;
    let mut out = Vec::with_capacity(b.len() - count * 2 + 5);
    out.extend_from_slice(&b[..start]);
    out[0] = TAG;
    out.resize(start + 5, 0);
    for (i, q) in b[start..start + 6 * count].chunks_exact(6).enumerate() {
        let mut w = [0; 8];
        w[..6].copy_from_slice(q);
        if q[5] & 128 != 0 {
            if i >= 40 {
                return None;
            }
            out[start + i / 8] |= 1 << (i % 8);
        }
        out.extend(quantize(u64::from_le_bytes(w))?.to_le_bytes());
    }
    out.extend_from_slice(&b[start + 6 * count..]);
    Some(out.into())
}
pub(crate) fn unpack(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if *b.first()? != TAG {
        return None;
    }
    let (start, count) = layout(b, true)?;
    let mut out = Vec::with_capacity(b.len() + 2 * count - 5 - 9);
    out.extend_from_slice(&b[9..start]);
    let base = start + 5;
    for (i, q) in b[base..base + 4 * count].chunks_exact(4).enumerate() {
        let mut bits = restore(u32::from_le_bytes(q.try_into().ok()?))?;
        if i < 40 {
            bits |= u64::from((b[start + i / 8] >> (i % 8)) & 1) << 47;
        }
        out.extend_from_slice(&bits.to_le_bytes()[..6]);
    }
    out.extend_from_slice(&b[base + 4 * count..]);
    Some((u32::from_le_bytes(b[1..5].try_into().ok()?), u32::from_le_bytes(b[5..9].try_into().ok()?), out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        proto::encode_pose,
        server::crowd_meter::pose,
        world::{COMPACT_POSE, accepted, offer},
    };
    #[test]
    fn only_bilateral() {
        assert_eq!(accepted(None), None);
        assert_eq!(accepted(Some(1)), None);
        assert_eq!(accepted(offer()).unwrap() & COMPACT_POSE, COMPACT_POSE);
        let p = encode_pose(1, 2, &pose(33, false, false));
        assert!(unpack(&p).is_none());
        assert!(decode_pose(&pack(&p).unwrap()).is_none());
    }
    #[test]
    fn standalone_after_gap() {
        for t in [0, 123, 789, u32::MAX] {
            let p = encode_pose(7, 33, &pose(t, true, false));
            let compact = pack(&p).unwrap();
            assert_eq!(compact.len(), p.len() - 155);
            let (from, seq, b) = unpack(&compact).unwrap();
            assert_eq!((from, seq), (7, 33));
            assert_eq!(&b[..88], &p[9..97]);
            assert_eq!(&b[568..], &p[577..]);
            for i in 0..80 {
                assert_eq!(b[93 + 6 * i] & 128, p[102 + 6 * i] & 128);
            }
            assert_eq!(pack(&encode_pose(from, seq, &b)).unwrap(), compact);
        }
    }
    #[test]
    fn rejects_incomplete_and_unknown() {
        let mut p = encode_pose(1, 2, &pose(9, false, false));
        let mut c = pack(&p).unwrap().to_vec();
        for i in 0..c.len() {
            assert!(unpack(&c[..i]).is_none());
        }
        c[102..106].fill(255);
        assert!(unpack(&c).is_none());
        p[102 + 6 * 40] |= 128;
        assert!(pack(&p).is_none());
        p[9] = 0;
        assert!(pack(&p).is_none());
        c.resize(LIMIT + 1, 0);
        assert!(unpack(&c).is_none());
    }
    #[test]
    fn angle_error_on_unit_quaternions() {
        fn xyz(bits: u64) -> [f64; 4] {
            let mut q = [0.; 4];
            for (i, x) in q[..3].iter_mut().enumerate() {
                *x = (((bits >> (2 + 15 * i)) & 32767) as f64 / 16383. - 1.) / std::f64::consts::SQRT_2;
            }
            q[3] = (1. - q[..3].iter().map(|x| x * x).sum::<f64>()).sqrt();
            q
        }
        let mut worst = 0f64;
        for a in (0..=32766u64).step_by(911) {
            for b in (0..=32766u64).step_by(701) {
                for c in (0..=32766u64).step_by(811) {
                    let bits = 3 | (a << 2) | (b << 17) | (c << 32);
                    let q = xyz(bits);
                    if !q[3].is_finite() || q[..3].iter().any(|x| x.abs() > q[3]) {
                        continue;
                    }
                    let r = xyz(restore(quantize(bits).unwrap()).unwrap());
                    let dot = q.iter().zip(r).map(|(x, y)| x * y).sum::<f64>();
                    worst = worst.max(2. * dot.min(1.).acos().to_degrees());
                }
            }
        }
        println!("maximum sampled local rotation error {worst:.4} degrees");
        assert!(worst > 0. && worst < 0.29);
    }
    #[test]
    fn every_component_and_index() {
        for x in 0..=32766u64 {
            let q = (x & 3) | (x << 2) | (x << 17) | (x << 32);
            let r = restore(quantize(q).unwrap()).unwrap();
            assert_eq!(q & 3, r & 3);
            for k in 0..3 {
                assert!(x.abs_diff((r >> (2 + 15 * k)) & 32767) <= 16);
            }
            if x == 16383 {
                assert_eq!(r, q);
            }
        }
    }
}
