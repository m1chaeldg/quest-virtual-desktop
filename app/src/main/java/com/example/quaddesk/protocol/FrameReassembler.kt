package com.example.quaddesk.protocol

/**
 * Reassembles MTU-safe UDP fragments (<= 1200 bytes payload) into complete encoded NAL units
 * for a single monitor stream. Detects missing chunks / skipped frames so the session client
 * can immediately trigger `RequestKeyframe(monitor_id)` over TCP.
 */
data class ReassembledFrame(
    val monitorId: Int,
    val frameId: Long,
    val isIdrKeyframe: Boolean,
    val timestampUs: Long,
    val payload: ByteArray,
)

sealed interface ReassemblyOutcome {
    data object Pending : ReassemblyOutcome
    data class Complete(val frame: ReassembledFrame) : ReassemblyOutcome
    data class DroppedAndNeedsIdr(val monitorId: Int, val droppedFrameId: Long) : ReassemblyOutcome
}

class MonitorFrameReassembler(
    private val monitorId: Int,
    private val maxBufferedFrames: Int = 4,
) {
    private class PendingFrame(
        val frameId: Long,
        val chunkTotal: Int,
        val isIdr: Boolean,
        val timestampUs: Long,
    ) {
        val chunks = arrayOfNulls<ByteArray>(chunkTotal)
        var receivedCount = 0
        var totalBytes = 0

        fun addChunk(idx: Int, data: ByteArray): Boolean {
            if (idx !in 0 until chunkTotal) return false
            if (chunks[idx] == null) {
                chunks[idx] = data
                receivedCount++
                totalBytes += data.size
            }
            return receivedCount == chunkTotal
        }

        fun assemble(monitorId: Int): ReassembledFrame {
            val out = ByteArray(totalBytes)
            var cursor = 0
            for (chunk in chunks) {
                if (chunk != null) {
                    System.arraycopy(chunk, 0, out, cursor, chunk.size)
                    cursor += chunk.size
                }
            }
            return ReassembledFrame(
                monitorId = monitorId,
                frameId = frameId,
                isIdrKeyframe = isIdr,
                timestampUs = timestampUs,
                payload = out,
            )
        }
    }

    private val pending = LinkedHashMap<Long, PendingFrame>()
    private var lastCompletedFrameId: Long = -1L

    var packetsReceived: Long = 0L
        private set
    var framesCompleted: Long = 0L
        private set
    var framesDropped: Long = 0L
        private set

    fun pushChunk(
        header: MediaPacketHeader,
        datagram: ByteArray,
        payloadOffset: Int,
        payloadLength: Int,
    ): ReassemblyOutcome {
        packetsReceived++
        if (header.chunkTotal <= 0 ||
            header.chunkTotal > MAX_CHUNKS_PER_FRAME ||
            header.chunkIdx < 0 ||
            header.chunkIdx >= header.chunkTotal ||
            payloadOffset < 0 ||
            payloadLength < 0 ||
            payloadOffset + payloadLength > datagram.size ||
            payloadLength > MAX_FRAME_BYTES
        ) {
            return ReassemblyOutcome.Pending
        }
        // Ignore stale chunks from frames already completed or discarded
        if (lastCompletedFrameId >= 0L && header.frameId <= lastCompletedFrameId) {
            return ReassemblyOutcome.Pending
        }

        val slice = datagram.copyOfRange(payloadOffset, payloadOffset + payloadLength)

        // Fast-path for single-chunk frames
        if (header.chunkTotal == 1) {
            val droppedAny = pruneOlderFrames(header.frameId)
            lastCompletedFrameId = header.frameId
            framesCompleted++
            if (droppedAny && !header.isIdrKeyframe) {
                return ReassemblyOutcome.DroppedAndNeedsIdr(monitorId, header.frameId - 1)
            }
            return ReassemblyOutcome.Complete(
                ReassembledFrame(
                    monitorId = monitorId,
                    frameId = header.frameId,
                    isIdrKeyframe = header.isIdrKeyframe,
                    timestampUs = header.timestampUs,
                    payload = slice,
                ),
            )
        }

        val entry = pending.getOrPut(header.frameId) {
            PendingFrame(
                frameId = header.frameId,
                chunkTotal = header.chunkTotal,
                isIdr = header.isIdrKeyframe,
                timestampUs = header.timestampUs,
            )
        }

        // Reject inconsistent chunkTotal or frames exceeding memory budget
        if (entry.chunkTotal != header.chunkTotal) {
            return ReassemblyOutcome.Pending
        }
        if (entry.chunks[header.chunkIdx] == null && entry.totalBytes + slice.size > MAX_FRAME_BYTES) {
            pending.remove(header.frameId)
            framesDropped++
            return ReassemblyOutcome.DroppedAndNeedsIdr(monitorId, header.frameId)
        }

        val isComplete = entry.addChunk(header.chunkIdx, slice)
        if (isComplete) {
            pending.remove(header.frameId)
            val droppedAny = pruneOlderFrames(header.frameId)
            lastCompletedFrameId = header.frameId
            framesCompleted++
            val frame = entry.assemble(monitorId)
            return if (droppedAny && !frame.isIdrKeyframe) {
                ReassemblyOutcome.DroppedAndNeedsIdr(monitorId, header.frameId - 1)
            } else {
                ReassemblyOutcome.Complete(frame)
            }
        }

        // If too many incomplete frames accumulate, drop the oldest and request an IDR keyframe
        if (pending.size > maxBufferedFrames) {
            val oldestKey = pending.keys.firstOrNull()
            if (oldestKey != null) {
                pending.remove(oldestKey)
                framesDropped++
                return ReassemblyOutcome.DroppedAndNeedsIdr(monitorId, oldestKey)
            }
        }
        return ReassemblyOutcome.Pending
    }

    private fun pruneOlderFrames(currentFrameId: Long): Boolean {
        var dropped = false
        val iter = pending.entries.iterator()
        while (iter.hasNext()) {
            val (fid, _) = iter.next()
            if (fid < currentFrameId) {
                iter.remove()
                framesDropped++
                dropped = true
            }
        }
        if (lastCompletedFrameId >= 0L && currentFrameId > lastCompletedFrameId + 1L) {
            framesDropped += (currentFrameId - lastCompletedFrameId - 1L)
            dropped = true
        }
        return dropped
    }

    fun reset() {
        pending.clear()
        lastCompletedFrameId = -1L
    }

    companion object {
        const val MAX_CHUNKS_PER_FRAME = 512
        const val MAX_FRAME_BYTES = 2 * 1024 * 1024
    }
}
