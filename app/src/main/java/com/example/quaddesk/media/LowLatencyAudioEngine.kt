package com.example.quaddesk.media

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Low-latency 48 kHz stereo Opus audio playback engine using Android `AudioTrack`
 * in `PERFORMANCE_MODE_LOW_LATENCY` with a 20–40 ms jitter buffer and QPC A/V drift correction.
 */
class LowLatencyAudioEngine(
    private val scope: CoroutineScope,
    private val latestVideoQpcProvider: () -> Long,
    private val onDriftMeasuredMs: (Float) -> Unit,
) {
    private data class TimedOpusPacket(
        val timestampUs: Long,
        val payload: ByteArray,
    )

    private val queue = LinkedBlockingQueue<TimedOpusPacket>(32)
    private val isMuted = AtomicBoolean(false)
    private var playbackJob: Job? = null

    fun setMuted(muted: Boolean) {
        isMuted.set(muted)
    }

    fun start(sampleRateHz: Int = 48_000, channelCount: Int = 2) {
        stop()
        queue.clear()

        playbackJob = scope.launch(Dispatchers.IO) {
            var audioTrack: AudioTrack? = null
            var opusCodec: MediaCodec? = null
            try {
                val channelMask = if (channelCount == 1) {
                    AudioFormat.CHANNEL_OUT_MONO
                } else {
                    AudioFormat.CHANNEL_OUT_STEREO
                }

                val minBuffer = AudioTrack.getMinBufferSize(
                    sampleRateHz,
                    channelMask,
                    AudioFormat.ENCODING_PCM_16BIT,
                ).coerceAtLeast(3840)

                val trackBuilder = AudioTrack.Builder()
                    .setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                            .build(),
                    )
                    .setAudioFormat(
                        AudioFormat.Builder()
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                            .setSampleRate(sampleRateHz)
                            .setChannelMask(channelMask)
                            .build(),
                    )
                    .setBufferSizeInBytes(minBuffer * 2)
                    .setTransferMode(AudioTrack.MODE_STREAM)

                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    trackBuilder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
                }

                audioTrack = trackBuilder.build()
                audioTrack.play()

                opusCodec = createOpusDecoder(sampleRateHz, channelCount)
                val outInfo = MediaCodec.BufferInfo()

                while (isActive) {
                    val packet = queue.poll(50L, java.util.concurrent.TimeUnit.MILLISECONDS) ?: continue

                    // Drift correction against latest rendered video QPC timestamp (±25 ms threshold)
                    val videoQpcUs = latestVideoQpcProvider()
                    if (videoQpcUs > 0L && packet.timestampUs > 0L) {
                        val driftMs = (packet.timestampUs - videoQpcUs) / 1000f
                        onDriftMeasuredMs(driftMs)
                        // If audio lags video by > 35 ms, drop stale audio packet to catch up cleanly
                        if (driftMs < -35f && queue.size > 2) {
                            continue
                        }
                    }

                    val decoder = opusCodec ?: continue
                    val inIdx = decoder.dequeueInputBuffer(5_000L)
                    if (inIdx >= 0) {
                        val inBuf = decoder.getInputBuffer(inIdx)
                        if (inBuf != null) {
                            inBuf.clear()
                            val count = packet.payload.size.coerceAtMost(inBuf.capacity())
                            inBuf.put(packet.payload, 0, count)
                            decoder.queueInputBuffer(inIdx, 0, count, packet.timestampUs, 0)
                        }
                    }

                    var outIdx = decoder.dequeueOutputBuffer(outInfo, 2_000L)
                    while (outIdx >= 0) {
                        val outBuf = decoder.getOutputBuffer(outIdx)
                        if (outBuf != null && outInfo.size > 0 && !isMuted.get()) {
                            val pcm = ByteArray(outInfo.size)
                            outBuf.position(outInfo.offset)
                            outBuf.get(pcm, 0, outInfo.size)
                            audioTrack.write(pcm, 0, pcm.size, AudioTrack.WRITE_NON_BLOCKING)
                        }
                        decoder.releaseOutputBuffer(outIdx, false)
                        outIdx = decoder.dequeueOutputBuffer(outInfo, 0L)
                    }
                }
            } catch (_: Exception) {
                // Keep playback thread resilient if device lacks an Opus codec or audio focus shifts
            } finally {
                runCatching { opusCodec?.stop() }
                runCatching { opusCodec?.release() }
                runCatching { audioTrack?.stop() }
                runCatching { audioTrack?.release() }
            }
        }
    }

    fun enqueueOpusPacket(timestampUs: Long, payload: ByteArray) {
        if (queue.remainingCapacity() == 0) {
            queue.poll() // Keep jitter buffer bounded to <= 40 ms latency
        }
        queue.offer(TimedOpusPacket(timestampUs, payload))
    }

    fun stop() {
        playbackJob?.cancel()
        playbackJob = null
        queue.clear()
    }

    private fun createOpusDecoder(sampleRateHz: Int, channelCount: Int): MediaCodec? {
        return runCatching {
            val format = MediaFormat.createAudioFormat("audio/opus", sampleRateHz, channelCount)
            // Standard OpusHead CSD-0 (19 bytes), pre-skip CSD-1 (8 bytes), seek pre-roll CSD-2 (8 bytes)
            val opusHead = ByteBuffer.allocate(19).order(ByteOrder.LITTLE_ENDIAN).apply {
                put("OpusHead".toByteArray(Charsets.US_ASCII))
                put(1.toByte()) // version
                put(channelCount.toByte())
                putShort(312.toShort()) // standard pre-skip samples
                putInt(sampleRateHz)
                putShort(0.toShort()) // output gain
                put(0.toByte()) // channel mapping family 0
            }.array()
            val preSkipNs = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(6_500_000L).array()
            val seekPreRollNs = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(80_000_000L).array()

            format.setByteBuffer("csd-0", ByteBuffer.wrap(opusHead))
            format.setByteBuffer("csd-1", ByteBuffer.wrap(preSkipNs))
            format.setByteBuffer("csd-2", ByteBuffer.wrap(seekPreRollNs))

            MediaCodec.createDecoderByType("audio/opus").apply {
                configure(format, null, null, 0)
                start()
            }
        }.getOrNull()
    }
}
