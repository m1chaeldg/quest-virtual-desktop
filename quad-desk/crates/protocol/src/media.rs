//! UDP Port `9942` Media Packet Framing (`MediaPacketHeader`), MTU-safe NAL fragmentation
//! (`<= 1200` bytes payload), and per-monitor UDP frame reassembly with IDR loss detection.

use std::collections::BTreeMap;

use crate::{
    ProtocolError, AUDIO_MONITOR_ID, FLAG_END_OF_FRAME, FLAG_IDR_KEYFRAME, MEDIA_HEADER_BYTES,
    MTU_SAFE_PAYLOAD_BYTES, STREAM_TYPE_AUDIO, STREAM_TYPE_VIDEO,
};

/// Exact 20-byte packed UDP media packet header (little-endian wire order).
#[repr(C, packed)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MediaPacketHeader {
    pub stream_type: u8,   // 0 = Video, 1 = Audio
    pub monitor_id: u8,    // 0..5 for monitors, 255 for audio
    pub flags: u8,         // bit 0: IDR keyframe, bit 1: end-of-frame
    pub reserved: u8,
    pub frame_id: u32,     // Monotonic frame counter
    pub chunk_idx: u16,    // Fragment index within frame
    pub chunk_total: u16,  // Total fragments in frame
    pub timestamp_us: u64, // Host QPC timestamp for A/V sync
}

impl MediaPacketHeader {
    pub fn to_le_bytes(self) -> [u8; MEDIA_HEADER_BYTES] {
        let mut out = [0u8; MEDIA_HEADER_BYTES];
        out[0] = self.stream_type;
        out[1] = self.monitor_id;
        out[2] = self.flags;
        out[3] = self.reserved;
        out[4..8].copy_from_slice(&self.frame_id.to_le_bytes());
        out[8..10].copy_from_slice(&self.chunk_idx.to_le_bytes());
        out[10..12].copy_from_slice(&self.chunk_total.to_le_bytes());
        out[12..20].copy_from_slice(&self.timestamp_us.to_le_bytes());
        out
    }

    pub fn from_le_bytes(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < MEDIA_HEADER_BYTES {
            return Err(ProtocolError::PacketTooShort {
                expected: MEDIA_HEADER_BYTES,
                actual: bytes.len(),
            });
        }
        Ok(Self {
            stream_type: bytes[0],
            monitor_id: bytes[1],
            flags: bytes[2],
            reserved: bytes[3],
            frame_id: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            chunk_idx: u16::from_le_bytes([bytes[8], bytes[9]]),
            chunk_total: u16::from_le_bytes([bytes[10], bytes[11]]),
            timestamp_us: u64::from_le_bytes([
                bytes[12], bytes[13], bytes[14], bytes[15],
                bytes[16], bytes[17], bytes[18], bytes[19],
            ]),
        })
    }

    pub fn is_video(&self) -> bool {
        self.stream_type == STREAM_TYPE_VIDEO
    }

    pub fn is_audio(&self) -> bool {
        self.stream_type == STREAM_TYPE_AUDIO || self.monitor_id == AUDIO_MONITOR_ID
    }

    pub fn is_idr_keyframe(&self) -> bool {
        (self.flags & FLAG_IDR_KEYFRAME) != 0
    }

    pub fn is_end_of_frame(&self) -> bool {
        (self.flags & FLAG_END_OF_FRAME) != 0
    }
}

/// Fragments an encoded HEVC/AV1 NAL access unit into MTU-safe UDP datagrams
/// (`<= 1200` bytes payload + 20-byte `MediaPacketHeader` = `<= 1220` bytes total).
pub fn fragment_video_nal(
    monitor_id: u8,
    frame_id: u32,
    timestamp_us: u64,
    is_idr_keyframe: bool,
    nal_bytes: &[u8],
) -> Vec<Vec<u8>> {
    if nal_bytes.is_empty() {
        return Vec::new();
    }

    let chunks: Vec<&[u8]> = nal_bytes.chunks(MTU_SAFE_PAYLOAD_BYTES).collect();
    let chunk_total = chunks.len().min(u16::MAX as usize) as u16;
    let mut datagrams = Vec::with_capacity(chunk_total as usize);

    for (idx, chunk) in chunks.into_iter().take(chunk_total as usize).enumerate() {
        let mut flags = 0u8;
        if is_idr_keyframe {
            flags |= FLAG_IDR_KEYFRAME;
        }
        if (idx as u16) + 1 == chunk_total {
            flags |= FLAG_END_OF_FRAME;
        }

        let header = MediaPacketHeader {
            stream_type: STREAM_TYPE_VIDEO,
            monitor_id,
            flags,
            reserved: 0,
            frame_id,
            chunk_idx: idx as u16,
            chunk_total,
            timestamp_us,
        };

        let mut pkt = Vec::with_capacity(MEDIA_HEADER_BYTES + chunk.len());
        pkt.extend_from_slice(&header.to_le_bytes());
        pkt.extend_from_slice(chunk);
        datagrams.push(pkt);
    }

    datagrams
}

/// Packs a single 10 ms or 20 ms Opus audio frame into one UDP datagram with the 20-byte header.
pub fn pack_audio_opus(frame_id: u32, timestamp_us: u64, opus_payload: &[u8]) -> Vec<u8> {
    let header = MediaPacketHeader {
        stream_type: STREAM_TYPE_AUDIO,
        monitor_id: AUDIO_MONITOR_ID,
        flags: FLAG_END_OF_FRAME,
        reserved: 0,
        frame_id,
        chunk_idx: 0,
        chunk_total: 1,
        timestamp_us,
    };
    let mut pkt = Vec::with_capacity(MEDIA_HEADER_BYTES + opus_payload.len());
    pkt.extend_from_slice(&header.to_le_bytes());
    pkt.extend_from_slice(opus_payload);
    pkt
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReassembledFrame {
    pub monitor_id: u8,
    pub frame_id: u32,
    pub is_idr_keyframe: bool,
    pub timestamp_us: u64,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReassemblyOutcome {
    Pending,
    Complete(ReassembledFrame),
    DroppedAndNeedsIdr { monitor_id: u8, dropped_frame_id: u32 },
}

struct PendingFrame {
    chunk_total: usize,
    is_idr: bool,
    timestamp_us: u64,
    chunks: Vec<Option<Vec<u8>>>,
    received: usize,
    total_bytes: usize,
}

/// Shared client-side UDP video chunk reassembler for a single monitor stream.
/// Handles out-of-order Wi-Fi UDP arrival and immediately signals `DroppedAndNeedsIdr`
/// when a fragment goes missing so the client can send `RequestKeyframe(monitor_id)` over TCP.
pub struct FrameReassembler {
    monitor_id: u8,
    max_buffered_frames: usize,
    pending: BTreeMap<u32, PendingFrame>,
    last_completed_frame_id: Option<u32>,
    pub packets_received: u64,
    pub frames_completed: u64,
    pub frames_dropped: u64,
}

impl FrameReassembler {
    pub fn new(monitor_id: u8) -> Self {
        Self {
            monitor_id,
            max_buffered_frames: 4,
            pending: BTreeMap::new(),
            last_completed_frame_id: None,
            packets_received: 0,
            frames_completed: 0,
            frames_dropped: 0,
        }
    }

    pub fn push_datagram(&mut self, datagram: &[u8]) -> Result<ReassemblyOutcome, ProtocolError> {
        let header = MediaPacketHeader::from_le_bytes(datagram)?;
        let payload = &datagram[MEDIA_HEADER_BYTES..];
        Ok(self.push_chunk(header, payload))
    }

    pub const MAX_CHUNKS_PER_FRAME: usize = 512;
    pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;

    pub fn push_chunk(&mut self, header: MediaPacketHeader, payload: &[u8]) -> ReassemblyOutcome {
        self.packets_received += 1;
        let chunk_total = header.chunk_total as usize;
        let chunk_idx = header.chunk_idx as usize;
        if chunk_total == 0
            || chunk_total > Self::MAX_CHUNKS_PER_FRAME
            || chunk_idx >= chunk_total
            || payload.len() > Self::MAX_FRAME_BYTES
        {
            return ReassemblyOutcome::Pending;
        }

        if let Some(last) = self.last_completed_frame_id {
            if header.frame_id <= last {
                return ReassemblyOutcome::Pending;
            }
        }

        if chunk_total == 1 {
            let dropped = self.prune_older(header.frame_id);
            self.last_completed_frame_id = Some(header.frame_id);
            self.frames_completed += 1;
            if dropped && !header.is_idr_keyframe() {
                return ReassemblyOutcome::DroppedAndNeedsIdr {
                    monitor_id: self.monitor_id,
                    dropped_frame_id: header.frame_id.saturating_sub(1),
                };
            }
            return ReassemblyOutcome::Complete(ReassembledFrame {
                monitor_id: self.monitor_id,
                frame_id: header.frame_id,
                is_idr_keyframe: header.is_idr_keyframe(),
                timestamp_us: header.timestamp_us,
                payload: payload.to_vec(),
            });
        }

        let entry = self.pending.entry(header.frame_id).or_insert_with(|| PendingFrame {
            chunk_total,
            is_idr: header.is_idr_keyframe(),
            timestamp_us: header.timestamp_us,
            chunks: vec![None; chunk_total],
            received: 0,
            total_bytes: 0,
        });

        // Guard against forged chunks claiming a different chunk_total for an in-flight frame_id
        if entry.chunk_total != chunk_total || chunk_idx >= entry.chunks.len() {
            return ReassemblyOutcome::Pending;
        }

        if entry.chunks[chunk_idx].is_none() {
            if entry.total_bytes.saturating_add(payload.len()) > Self::MAX_FRAME_BYTES {
                self.pending.remove(&header.frame_id);
                self.frames_dropped += 1;
                return ReassemblyOutcome::DroppedAndNeedsIdr {
                    monitor_id: self.monitor_id,
                    dropped_frame_id: header.frame_id,
                };
            }
            entry.chunks[chunk_idx] = Some(payload.to_vec());
            entry.received += 1;
            entry.total_bytes += payload.len();
        }

        if entry.received == entry.chunk_total {
            let finished = self.pending.remove(&header.frame_id).unwrap();
            let dropped = self.prune_older(header.frame_id);
            self.last_completed_frame_id = Some(header.frame_id);
            self.frames_completed += 1;

            let mut assembled = Vec::with_capacity(finished.total_bytes);
            for chunk in finished.chunks.into_iter().flatten() {
                assembled.extend_from_slice(&chunk);
            }

            if dropped && !finished.is_idr {
                return ReassemblyOutcome::DroppedAndNeedsIdr {
                    monitor_id: self.monitor_id,
                    dropped_frame_id: header.frame_id.saturating_sub(1),
                };
            }
            return ReassemblyOutcome::Complete(ReassembledFrame {
                monitor_id: self.monitor_id,
                frame_id: header.frame_id,
                is_idr_keyframe: finished.is_idr,
                timestamp_us: finished.timestamp_us,
                payload: assembled,
            });
        }

        if self.pending.len() > self.max_buffered_frames {
            if let Some((&oldest_id, _)) = self.pending.iter().next() {
                self.pending.remove(&oldest_id);
                self.frames_dropped += 1;
                return ReassemblyOutcome::DroppedAndNeedsIdr {
                    monitor_id: self.monitor_id,
                    dropped_frame_id: oldest_id,
                };
            }
        }

        ReassemblyOutcome::Pending
    }

    fn prune_older(&mut self, current_frame_id: u32) -> bool {
        let mut dropped = false;
        let stale_ids: Vec<u32> = self
            .pending
            .keys()
            .copied()
            .filter(|&fid| fid < current_frame_id)
            .collect();
        for fid in stale_ids {
            self.pending.remove(&fid);
            self.frames_dropped += 1;
            dropped = true;
        }
        if let Some(last) = self.last_completed_frame_id {
            if current_frame_id > last + 1 {
                self.frames_dropped += (current_frame_id - last - 1) as u64;
                dropped = true;
            }
        }
        dropped
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.last_completed_frame_id = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_packet_header_is_exactly_20_bytes_packed() {
        assert_eq!(core::mem::size_of::<MediaPacketHeader>(), MEDIA_HEADER_BYTES);
        let h = MediaPacketHeader {
            stream_type: STREAM_TYPE_VIDEO,
            monitor_id: 2,
            flags: FLAG_IDR_KEYFRAME | FLAG_END_OF_FRAME,
            reserved: 0,
            frame_id: 9001,
            chunk_idx: 1,
            chunk_total: 4,
            timestamp_us: 123_456_789_012,
        };
        let raw = h.to_le_bytes();
        assert_eq!(MediaPacketHeader::from_le_bytes(&raw).unwrap(), h);
    }

    #[test]
    fn fragments_and_reassembles_out_of_order_and_detects_drop() {
        let nal: Vec<u8> = (0..2600).map(|i| (i % 241) as u8).collect();
        let pkts = fragment_video_nal(0, 10, 500_000, true, &nal);
        assert_eq!(pkts.len(), 3);
        for p in &pkts {
            assert!(p.len() <= MEDIA_HEADER_BYTES + MTU_SAFE_PAYLOAD_BYTES);
        }

        let mut reassembler = FrameReassembler::new(0);
        assert_eq!(reassembler.push_datagram(&pkts[2]).unwrap(), ReassemblyOutcome::Pending);
        assert_eq!(reassembler.push_datagram(&pkts[0]).unwrap(), ReassemblyOutcome::Pending);
        match reassembler.push_datagram(&pkts[1]).unwrap() {
            ReassemblyOutcome::Complete(frame) => {
                assert_eq!(frame.frame_id, 10);
                assert!(frame.is_idr_keyframe);
                assert_eq!(frame.payload, nal);
            }
            other => panic!("expected Complete, got {other:?}"),
        }

        // Skip frame 11, arrive non-IDR frame 12 -> must signal DroppedAndNeedsIdr
        let pkts12 = fragment_video_nal(0, 12, 533_000, false, &[1, 2, 3, 4]);
        assert!(matches!(
            reassembler.push_datagram(&pkts12[0]).unwrap(),
            ReassemblyOutcome::DroppedAndNeedsIdr { monitor_id: 0, .. }
        ));
    }

    #[test]
    fn mismatched_chunk_total_does_not_panic_and_oversized_chunk_total_is_rejected() {
        let mut reassembler = FrameReassembler::new(0);

        // First chunk declares chunk_total = 2
        let hdr1 = MediaPacketHeader {
            stream_type: STREAM_TYPE_VIDEO,
            monitor_id: 0,
            flags: FLAG_IDR_KEYFRAME,
            reserved: 0,
            frame_id: 77,
            chunk_idx: 0,
            chunk_total: 2,
            timestamp_us: 1000,
        };
        assert_eq!(reassembler.push_chunk(hdr1, &[1, 2, 3]), ReassemblyOutcome::Pending);

        // Forged second chunk for same frame_id claims chunk_total = 5 and chunk_idx = 4
        // Previously panicked with index out of bounds; must safely ignore.
        let forged = MediaPacketHeader {
            chunk_idx: 4,
            chunk_total: 5,
            ..hdr1
        };
        assert_eq!(reassembler.push_chunk(forged, &[9, 9, 9]), ReassemblyOutcome::Pending);

        // Oversized chunk_total above MAX_CHUNKS_PER_FRAME must be rejected without allocating
        let oom_attempt = MediaPacketHeader {
            frame_id: 78,
            chunk_idx: 0,
            chunk_total: u16::MAX,
            ..hdr1
        };
        assert_eq!(
            reassembler.push_chunk(oom_attempt, &[0xAA; 16]),
            ReassemblyOutcome::Pending
        );
    }
}
