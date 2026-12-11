//! FLV tag payload construction for H.264 + AAC (the format RTMP carries).

/// Split an Annex-B byte stream into NAL units (start codes removed).
pub fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = vec![]; // (position of start code, payload start)
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let sc = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            starts.push((sc, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = vec![];
    for (k, (_, p)) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map(|(sc, _)| *sc).unwrap_or(data.len());
        if end > *p {
            out.push(&data[*p..end]);
        }
    }
    out
}

pub fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map(|b| b & 0x1f).unwrap_or(0)
}

/// Converted access unit: length-prefixed NALs without SPS/PPS/AUD, plus any parameter sets seen.
pub struct AccessUnit {
    pub avcc: Vec<u8>,
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
    pub keyframe: bool,
}

pub fn annexb_to_avcc(data: &[u8]) -> AccessUnit {
    let mut au = AccessUnit { avcc: vec![], sps: None, pps: None, keyframe: false };
    for nal in split_annexb(data) {
        match nal_type(nal) {
            7 => au.sps = Some(nal.to_vec()),
            8 => au.pps = Some(nal.to_vec()),
            9 => {}
            t => {
                if t == 5 {
                    au.keyframe = true;
                }
                au.avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                au.avcc.extend_from_slice(nal);
            }
        }
    }
    au
}

/// AVCDecoderConfigurationRecord from one SPS and one PPS.
pub fn avc_decoder_config(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut v = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
    v.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    v.extend_from_slice(sps);
    v.push(1);
    v.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    v.extend_from_slice(pps);
    v
}

pub fn video_sequence_header(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut v = vec![0x17, 0, 0, 0, 0];
    v.extend_from_slice(&avc_decoder_config(sps, pps));
    v
}

/// `cts` = composition time offset in ms (pts - dts), >= 0.
pub fn video_nalu_tag(avcc: &[u8], keyframe: bool, cts: i32) -> Vec<u8> {
    let mut v = Vec::with_capacity(avcc.len() + 5);
    v.push(if keyframe { 0x17 } else { 0x27 });
    v.push(1);
    v.extend_from_slice(&cts.to_be_bytes()[1..4]);
    v.extend_from_slice(avcc);
    v
}

pub fn audio_sequence_header(asc: [u8; 2]) -> Vec<u8> {
    vec![0xAF, 0, asc[0], asc[1]]
}

pub fn audio_raw_tag(aac: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(aac.len() + 2);
    v.extend_from_slice(&[0xAF, 1]);
    v.extend_from_slice(aac);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_both_start_code_lengths() {
        let d = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9, 9];
        let n = split_annexb(&d);
        assert_eq!(n, vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 9, 9, 9][..]]);
    }

    #[test]
    fn converts_to_avcc_and_extracts_params() {
        let d = [0, 0, 0, 1, 0x09, 0xF0, 0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0, 0, 0, 1, 0x68, 0xEE, 0, 0, 0, 1, 0x65, 1, 2, 3];
        let au = annexb_to_avcc(&d);
        assert!(au.keyframe);
        assert_eq!(au.sps.as_deref(), Some(&[0x67, 0x64, 0, 0x28][..]));
        assert_eq!(au.pps.as_deref(), Some(&[0x68, 0xEE][..]));
        assert_eq!(au.avcc, vec![0, 0, 0, 4, 0x65, 1, 2, 3]);
        let cfg = avc_decoder_config(au.sps.as_ref().unwrap(), au.pps.as_ref().unwrap());
        assert_eq!(&cfg[..6], &[1, 0x64, 0, 0x28, 0xFF, 0xE1]);
    }

    #[test]
    fn video_tag_layout() {
        let t = video_nalu_tag(&[1, 2], false, 66);
        assert_eq!(t, vec![0x27, 1, 0, 0, 66, 1, 2]);
    }
}
