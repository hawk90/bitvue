//! Byte-level builders shared by the container test binaries: MP4 boxes, Matroska elements, a
//! small MPEG-TS muxer, and the `test_data/` fixtures. Not every binary uses every helper.
#![allow(dead_code)]

/// A file under the repository's `test_data/`.
pub fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/../../test_data/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

/// Big-endian `u32`s back to back.
pub fn be32(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

// ---------------------------------------------------------------------------------------------
// MP4
// ---------------------------------------------------------------------------------------------

/// A box with a 32-bit size.
pub fn bx(box_type: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(box_type);
    v.extend_from_slice(payload);
    v
}

/// A full box: version, 24-bit flags (zero), payload.
pub fn full(box_type: &[u8; 4], version: u8, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![version, 0, 0, 0];
    p.extend_from_slice(payload);
    bx(box_type, &p)
}

/// `moov/trak/mdia/minf/stbl` around the given sample-table children.
pub fn movie_with_stbl(stbl_children: &[Vec<u8>]) -> Vec<u8> {
    let stbl = bx(b"stbl", &stbl_children.concat());
    bx(b"moov", &bx(b"trak", &bx(b"mdia", &bx(b"minf", &stbl))))
}

/// `stsd` with one sample entry of the given fourcc (only the fourcc is read).
pub fn stsd(fourcc: &[u8; 4]) -> Vec<u8> {
    let mut p = be32(&[1, 16]);
    p.extend_from_slice(fourcc);
    p.extend_from_slice(&[0; 4]);
    full(b"stsd", 0, &p)
}

/// `stsz` listing each sample's size.
pub fn stsz(sizes: &[u32]) -> Vec<u8> {
    let mut p = be32(&[0, sizes.len() as u32]);
    p.extend_from_slice(&be32(sizes));
    full(b"stsz", 0, &p)
}

/// `stco` with the given chunk offsets.
pub fn stco(offsets: &[u32]) -> Vec<u8> {
    let mut p = be32(&[offsets.len() as u32]);
    p.extend_from_slice(&be32(offsets));
    full(b"stco", 0, &p)
}

/// `stsc` from `(first_chunk, samples_per_chunk)` runs (sample description index 1).
pub fn stsc(runs: &[(u32, u32)]) -> Vec<u8> {
    let mut p = be32(&[runs.len() as u32]);
    for &(first, per) in runs {
        p.extend_from_slice(&be32(&[first, per, 1]));
    }
    full(b"stsc", 0, &p)
}

/// A playable single-track AV1 file: `ftyp`, `mdat` holding `samples` back to back, then a `moov`
/// whose one chunk points at them.
pub fn av1_mp4(samples: &[&[u8]]) -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"isom\0\0\0\0isomav01");
    let mdat = bx(b"mdat", &samples.concat());
    let first = (ftyp.len() + 8) as u32;
    let sizes: Vec<u32> = samples.iter().map(|s| s.len() as u32).collect();
    let moov = movie_with_stbl(&[
        stsd(b"av01"),
        stsz(&sizes),
        stco(&[first]),
        stsc(&[(1, samples.len() as u32)]),
    ]);
    [ftyp, mdat, moov].concat()
}

/// Offsets of every box whose type is `box_type` (the offset of its size field).
pub fn box_offsets(data: &[u8], box_type: &[u8; 4]) -> Vec<usize> {
    data.windows(4)
        .enumerate()
        .filter(|(i, w)| *i >= 4 && w == box_type)
        .map(|(i, _)| i - 4)
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Matroska
// ---------------------------------------------------------------------------------------------

/// An element with an 8-byte size VINT (marker `0x01`, then 7 size bytes).
pub fn el(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut v = id.to_vec();
    v.push(0x01);
    v.extend_from_slice(&(payload.len() as u64).to_be_bytes()[1..]);
    v.extend_from_slice(payload);
    v
}

pub const EBML: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
pub const SEGMENT: [u8; 4] = [0x18, 0x53, 0x80, 0x67];
pub const TRACKS: [u8; 4] = [0x16, 0x54, 0xAE, 0x6B];
pub const CLUSTER: [u8; 4] = [0x1F, 0x43, 0xB6, 0x75];

/// `Tracks` with one video track (number 1) of the given codec ID.
pub fn mkv_video_tracks(codec_id: &str) -> Vec<u8> {
    let entry = el(
        &[0xAE],
        &[
            el(&[0xD7], &[1]),
            el(&[0x83], &[1]),
            el(&[0x86], codec_id.as_bytes()),
        ]
        .concat(),
    );
    el(&TRACKS, &entry)
}

/// A `SimpleBlock` of track 1, keyframe, relative timecode `rel`.
pub fn simple_block(rel: i16, frame: &[u8]) -> Vec<u8> {
    let mut p = vec![0x81];
    p.extend_from_slice(&rel.to_be_bytes());
    p.push(0x80);
    p.extend_from_slice(frame);
    el(&[0xA3], &p)
}

/// A `Cluster` with a 1-byte timecode and the given children.
pub fn cluster(timecode: u8, children: &[Vec<u8>]) -> Vec<u8> {
    let mut body = el(&[0xE7], &[timecode]);
    body.extend_from_slice(&children.concat());
    el(&CLUSTER, &body)
}

/// EBML header + Segment of known size around `children`.
pub fn mkv_file(children: &[Vec<u8>]) -> Vec<u8> {
    [el(&EBML, &[]), el(&SEGMENT, &children.concat())].concat()
}

// ---------------------------------------------------------------------------------------------
// MPEG-TS
// ---------------------------------------------------------------------------------------------

pub const TS: usize = 188;
pub const PMT_PID: u16 = 0x1000;
pub const VIDEO_PID: u16 = 0x0100;

/// One 188-byte packet. `payload` must fit; the rest is filled with adaptation-field stuffing.
pub fn ts_packet(pid: u16, pusi: bool, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() <= 184);
    let mut p = vec![0x47, (pid >> 8) as u8 & 0x1F, pid as u8, 0x10];
    if pusi {
        p[1] |= 0x40;
    }
    if payload.len() < 184 {
        p[3] = 0x30; // adaptation field + payload
        let stuffing = 183 - payload.len();
        p.push(stuffing as u8);
        if stuffing > 0 {
            p.push(0x00); // adaptation flags
            p.extend(std::iter::repeat_n(0xFF, stuffing - 1));
        }
    }
    p.extend_from_slice(payload);
    assert_eq!(p.len(), TS);
    p
}

/// A PSI section in one packet (pointer field 0), padded with 0xFF.
fn psi_packet(pid: u16, section: &[u8]) -> Vec<u8> {
    let mut payload = vec![0x00];
    payload.extend_from_slice(section);
    payload.resize(184, 0xFF);
    ts_packet(pid, true, &payload)
}

/// PAT with program 1 on `PMT_PID`.
pub fn pat_packet() -> Vec<u8> {
    let mut s = vec![0x00, 0xB0, 13, 0x00, 0x01, 0xC1, 0x00, 0x00, 0x00, 0x01];
    s.extend_from_slice(&[0xE0 | (PMT_PID >> 8) as u8, PMT_PID as u8]);
    s.extend_from_slice(&[0; 4]); // CRC_32 (not checked)
    psi_packet(0, &s)
}

/// PMT listing `streams` as `(stream_type, pid)`.
pub fn pmt_packet(streams: &[(u8, u16)]) -> Vec<u8> {
    let len = 13 + 5 * streams.len();
    let mut s = vec![
        0x02,
        0xB0 | (len >> 8) as u8,
        len as u8,
        0x00,
        0x01,
        0xC1,
        0x00,
        0x00,
    ];
    s.extend_from_slice(&[0xE1, 0x00, 0xF0, 0x00]); // PCR_PID, program_info_length 0
    for &(t, pid) in streams {
        s.extend_from_slice(&[t, 0xE0 | (pid >> 8) as u8, pid as u8, 0xF0, 0x00]);
    }
    s.extend_from_slice(&[0; 4]);
    psi_packet(PMT_PID, &s)
}

/// A video PES (stream id 0xE0) with a PTS, split into packets of `pid`.
pub fn pes_packets(pid: u16, pts: u64, es: &[u8]) -> Vec<u8> {
    let mut pes = vec![0, 0, 1, 0xE0, 0, 0, 0x80, 0x80, 5];
    pes.extend_from_slice(&[
        0x21 | ((pts >> 29) & 0x0E) as u8,
        (pts >> 22) as u8,
        0x01 | ((pts >> 14) & 0xFE) as u8,
        (pts >> 7) as u8,
        0x01 | ((pts << 1) & 0xFE) as u8,
    ]);
    pes.extend_from_slice(es);
    let mut out = Vec::new();
    for (i, chunk) in pes.chunks(184).enumerate() {
        out.extend_from_slice(&ts_packet(pid, i == 0, chunk));
    }
    out
}

/// A TS carrying `access_units` (each an Annex B byte string) as one PES each on `VIDEO_PID`.
pub fn ts_stream(stream_type: u8, access_units: &[Vec<u8>]) -> Vec<u8> {
    let mut ts = pat_packet();
    ts.extend_from_slice(&pmt_packet(&[(stream_type, VIDEO_PID)]));
    for (i, au) in access_units.iter().enumerate() {
        ts.extend_from_slice(&pes_packets(VIDEO_PID, i as u64 * 3000, au));
    }
    ts
}

/// The NAL units of an Annex B byte string (start codes stripped).
pub fn annex_b_nals(data: &[u8]) -> Vec<Vec<u8>> {
    bitvue_engine::annex_b::find_nal_ranges(data)
        .iter()
        .map(|u| data[u.start..u.end].to_vec())
        .collect()
}

/// `sample_h264.264` as a TS: one NAL unit per PES, 4-byte start codes.
pub fn h264_ts() -> Vec<u8> {
    let raw = fixture("sample_h264.264");
    let aus: Vec<Vec<u8>> = annex_b_nals(&raw)
        .into_iter()
        .map(|n| [&[0, 0, 0, 1][..], &n].concat())
        .collect();
    ts_stream(0x1B, &aus)
}

/// The NAL units inside 4-byte length-prefixed MP4 samples.
pub fn length_prefixed_nals<S: AsRef<[u8]>>(samples: &[S]) -> Vec<Vec<u8>> {
    let mut nals = Vec::new();
    for s in samples {
        let s = s.as_ref();
        let mut p = 0;
        while p + 4 <= s.len() {
            let n = u32::from_be_bytes(s[p..p + 4].try_into().unwrap()) as usize;
            p += 4;
            nals.push(s[p..p + n].to_vec());
            p += n;
        }
    }
    nals
}

/// The frames of an IVF file (32-byte header, then 12-byte frame headers).
pub fn ivf_frames(data: &[u8]) -> Vec<(u64, Vec<u8>)> {
    let mut frames = Vec::new();
    let mut p = 32;
    while p + 12 <= data.len() {
        let n = u32::from_le_bytes(data[p..p + 4].try_into().unwrap()) as usize;
        let ts = u64::from_le_bytes(data[p + 4..p + 12].try_into().unwrap());
        p += 12;
        frames.push((ts, data[p..p + n].to_vec()));
        p += n;
    }
    frames
}
