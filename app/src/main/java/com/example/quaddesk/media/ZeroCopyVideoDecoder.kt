package com.example.quaddesk.media

import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.view.Surface
import com.example.quaddesk.protocol.ReassembledFrame
import com.example.quaddesk.protocol.VideoCodec
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Zero-copy hardware video decoder bound directly to an Android Surface
 * (mirroring `AMediaCodec_configure(..., native_window, ...)` + `releaseOutputBuffer(idx, true)`
 * from the QuadDesk Quest 3 architecture).
 */
class MonitorVideoDecoder(
    val monitorId: Int,
) {
    private val lock = Any()
    private var codec: MediaCodec? = null
    private var attachedSurface: Surface? = null
    private var configuredCodec: VideoCodec = VideoCodec.HEVC
    private var configuredWidth: Int = 1920
    private var configuredHeight: Int = 1080
    private var awaitingIdr: Boolean = true

    val decodedFrameCount = AtomicLong(0L)
    val lastRenderedQpcUs = AtomicLong(0L)

    fun attachSurface(
        surface: Surface,
        videoCodec: VideoCodec,
        width: Int,
        height: Int,
    ) {
        synchronized(lock) {
            attachedSurface = surface
            configuredCodec = videoCodec
            configuredWidth = width.coerceAtLeast(320)
            configuredHeight = height.coerceAtLeast(240)
            configureInternal()
        }
    }

    fun detachSurface() {
        synchronized(lock) {
            releaseInternal()
            attachedSurface = null
        }
    }

    fun updateStreamConfig(videoCodec: VideoCodec, width: Int, height: Int) {
        synchronized(lock) {
            val changed = configuredCodec != videoCodec ||
                configuredWidth != width ||
                configuredHeight != height
            configuredCodec = videoCodec
            configuredWidth = width.coerceAtLeast(320)
            configuredHeight = height.coerceAtLeast(240)
            if (changed && attachedSurface?.isValid == true) {
                configureInternal()
            }
        }
    }

    fun decodeFrame(frame: ReassembledFrame) {
        synchronized(lock) {
            val activeCodec = codec ?: return
            if (awaitingIdr && !frame.isIdrKeyframe) {
                return
            }
            if (frame.isIdrKeyframe) {
                awaitingIdr = false
            }

            runCatching {
                val inputIndex = activeCodec.dequeueInputBuffer(4_000L)
                if (inputIndex >= 0) {
                    val inputBuffer = activeCodec.getInputBuffer(inputIndex)
                    if (inputBuffer != null) {
                        inputBuffer.clear()
                        val bytesToCopy = frame.payload.size.coerceAtMost(inputBuffer.capacity())
                        inputBuffer.put(frame.payload, 0, bytesToCopy)
                        val flags = if (frame.isIdrKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                        activeCodec.queueInputBuffer(
                            inputIndex,
                            0,
                            bytesToCopy,
                            frame.timestampUs,
                            flags,
                        )
                    }
                }

                // Drain all immediately ready frames directly to the compositor surface (zero CPU copy)
                val bufferInfo = MediaCodec.BufferInfo()
                var outputIndex = activeCodec.dequeueOutputBuffer(bufferInfo, 0L)
                while (outputIndex >= 0) {
                    activeCodec.releaseOutputBuffer(outputIndex, true)
                    decodedFrameCount.incrementAndGet()
                    lastRenderedQpcUs.set(bufferInfo.presentationTimeUs)
                    outputIndex = activeCodec.dequeueOutputBuffer(bufferInfo, 0L)
                }
            }.onFailure {
                // Recover decoder cleanly on format or surface error and wait for next IDR
                awaitingIdr = true
                if (attachedSurface?.isValid == true) {
                    configureInternal()
                }
            }
        }
    }

    private fun configureInternal() {
        releaseInternal()
        val surface = attachedSurface ?: return
        if (!surface.isValid) return

        runCatching {
            val format = MediaFormat.createVideoFormat(
                configuredCodec.mimeType,
                configuredWidth,
                configuredHeight,
            ).apply {
                setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 2 * 1024 * 1024)
                setInteger(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE.toInt())
                setInteger(MediaFormat.KEY_PRIORITY, 0) // Real-time priority
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                }
            }
            val instance = MediaCodec.createDecoderByType(configuredCodec.mimeType)
            instance.configure(format, surface, null, 0)
            instance.start()
            codec = instance
            awaitingIdr = true
        }
    }

    private fun releaseInternal() {
        runCatching { codec?.stop() }
        runCatching { codec?.release() }
        codec = null
    }

    fun release() {
        detachSurface()
    }
}

/**
 * Multi-monitor decoder pool (`HashMap<Int, MonitorVideoDecoder>`), scaling cleanly
 * from 1 to 4+ virtual displays per Milestone 2.
 */
class MultiMonitorDecoderPool {
    private val decoders = ConcurrentHashMap<Int, MonitorVideoDecoder>()

    fun getOrCreate(monitorId: Int): MonitorVideoDecoder =
        decoders.getOrPut(monitorId) { MonitorVideoDecoder(monitorId) }

    fun attachSurface(monitorId: Int, surface: Surface, codec: VideoCodec, width: Int, height: Int) {
        getOrCreate(monitorId).attachSurface(surface, codec, width, height)
    }

    fun detachSurface(monitorId: Int) {
        decoders[monitorId]?.detachSurface()
    }

    fun configureMonitors(codec: VideoCodec, monitorSizes: Map<Int, Pair<Int, Int>>) {
        monitorSizes.forEach { (id, size) ->
            getOrCreate(id).updateStreamConfig(codec, size.first, size.second)
        }
    }

    fun submitFrame(frame: ReassembledFrame) {
        decoders[frame.monitorId]?.decodeFrame(frame)
    }

    fun latestVideoQpcUs(): Long {
        var latest = 0L
        decoders.values.forEach { dec ->
            val ts = dec.lastRenderedQpcUs.get()
            if (ts > latest) latest = ts
        }
        return latest
    }

    fun releaseAll() {
        decoders.values.forEach { it.release() }
        decoders.clear()
    }
}
