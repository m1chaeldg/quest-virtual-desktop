//! MTU-safe UDP Media Packetizer (`<= 1200` bytes payload per datagram).
//!
//! Delegates directly to `quad_desk_protocol::fragment_video_nal` so `host-windows` and
//! `client-quest` share identical 20-byte `MediaPacketHeader` framing.

use quad_desk_protocol::fragment_video_nal;

use crate::encode::asic_encoder::EncodedAccessUnit;

/// Splits an encoded video access unit into MTU-safe datagrams (`<= 1220` bytes total).
pub fn packetize_video_access_unit(unit: &EncodedAccessUnit) -> Vec<Vec<u8>> {
    fragment_video_nal(
        unit.monitor_id,
        unit.frame_id,
        unit.timestamp_us,
        unit.is_idr_keyframe,
        &unit.nal_bytes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use quad_desk_protocol::{
        FrameReassembler, MediaPacketHeader, ReassemblyOutcome, VideoCodec, MEDIA_HEADER_BYTES,
        MTU_SAFE_PAYLOAD_BYTES,
    };

    #[test]
    fn fragments_access_unit_and_roundtrips_through_shared_reassembler() {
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

        let mut reassembler = FrameReassembler::new(1);
        let mut completed = None;
        for (idx, pkt) in packets.iter().enumerate() {
            assert!(pkt.len() <= MEDIA_HEADER_BYTES + MTU_SAFE_PAYLOAD_BYTES);
            let hdr = MediaPacketHeader::from_le_bytes(pkt).unwrap();
            assert_eq!(hdr.monitor_id, 1);
            assert_eq!(hdr.frame_id, 77);
            assert_eq!(hdr.chunk_idx, idx as u16);
            assert_eq!(hdr.chunk_total, 3);
            assert!(hdr.is_idr_keyframe());
            assert_eq!(hdr.is_end_of_frame(), idx == 2);
            if let ReassemblyOutcome::Complete(frame) =
                reassembler.push_packet(hdr, &pkt[MEDIA_HEADER_BYTES..])
            {
                completed = Some(frame);
            }
        }

        let frame = completed.expect("reassembler should complete frame");
        assert_eq!(frame.payload, payload);
        assert_eq!(frame.timestamp_us, 555_000);
    }
}
