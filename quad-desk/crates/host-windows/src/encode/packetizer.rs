//! MTU-safe UDP Media Packetizer (`<= 1200` bytes payload per datagram).
//!
//! Fragments each encoded HEVC/AV1 NAL access unit (or Opus audio packet) with the exact
//! 20-byte packed `MediaPacketHeader` shared with `client-quest` and the Android client.

use quad_desk_protocol::{
    MediaPacketHeader, FLAG_END_OF_FRAME, FLAG_IDR_KEYFRAME, MEDIA_HEADER_BYTES,
    MTU_SAFE_PAYLOAD_BYTES, STREAM_TYPE_VIDEO,
};

use crate::encode::asic_encoder::EncodedAccessUnit;

/// Splits an encoded video access unit into MTU-safe datagrams (`<= 1220` bytes total).
pub fn packetize_video_access_unit(unit: &EncodedAccessUnit) -> Vec<Vec<u8>> {
    if unit.nal_bytes.is_empty() {
        return Vec::new();
    }

    let chunks: Vec<&[u8]> = unit.nal_bytes.chunks(MTU_SAFE_PAYLOAD_BYTES).collect();
    let chunk_total = chunks.len().min(u16::MAX as usize) as u16;
    let mut datagrams = Vec::with_capacity(chunk_total as usize);

    for (idx, chunk) in chunks.into_iter().take(chunk_total as usize).enumerate() {
        let mut flags = 0u8;
        if unit.is_idr_keyframe {
            flags |= FLAG_IDR_KEYFRAME;
        }
        if (idx as u16) + 1 == chunk_total {
            flags |= FLAG_END_OF_FRAME;
        }

        let header = MediaPacketHeader {
            stream_type: STREAM_TYPE_VIDEO,
            monitor_id: unit.monitor_id,
            flags,
            reserved: 0,
            frame_id: unit.frame_id,
            chunk_idx: idx as u16,
            chunk_total,
            timestamp_us: unit.timestamp_us,
        };

        let mut pkt = Vec::with_capacity(MEDIA_HEADER_BYTES + chunk.len());
        pkt.extend_from_slice(&header.to_le_bytes());
        pkt.extend_from_slice(chunk);
        datagrams.push(pkt);
    }

    datagrams
}

#[cfg(test)]
mod tests {
    use super::*;
    use quad_desk_protocol::VideoCodec;

    #[test]
    fn fragments_access_unit_into_mtu_safe_chunks_and_preserves_flags() {
        let payload: Vec<u8> = (0..3000).map(|i| (i % 251) as u8).collect();
        let unit = EncodedAccessUnit {
            monitor_id: 1,
            frame_id: 77,
            timestamp_us: 555_000,
            is_idr_keyframe: true,
            codec: VideoCodec::Hevc,
            encode_time_us: 1200,
            nal_bytes: payload.clone(),
        };

        let packets = packetize_video_access_unit(&unit);
        assert_eq!(packets.len(), 3); // 1200 + 1200 + 600

        let mut reassembled = Vec::new();
        for (idx, pkt) in packets.iter().enumerate() {
            assert!(pkt.len() <= MEDIA_HEADER_BYTES + MTU_SAFE_PAYLOAD_BYTES);
            let hdr = MediaPacketHeader::from_le_bytes(pkt).unwrap();
            assert_eq!(hdr.monitor_id, 1);
            assert_eq!(hdr.frame_id, 77);
            assert_eq!(hdr.chunk_idx, idx as u16);
            assert_eq!(hdr.chunk_total, 3);
            assert!(hdr.is_idr_keyframe());
            assert_eq!(hdr.is_end_of_frame(), idx == 2);
            reassembled.extend_from_slice(&pkt[MEDIA_HEADER_BYTES..]);
        }

        assert_eq!(reassembled, payload);
    }
}
