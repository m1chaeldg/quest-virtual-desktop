package com.example.quaddesk.media

import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioManager
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.os.Build

data class DecoderCapabilityInfo(
    val mimeType: String,
    val codecLabel: String,
    val decoderName: String,
    val isHardwareAccelerated: Boolean,
    val supportsLowLatency: Boolean,
    val maxWidth: Int,
    val maxHeight: Int,
    val maxFrameRateAt1080p: Int,
)

data class DeviceHardwareProfile(
    val deviceModel: String,
    val socHardware: String,
    val androidVersion: String,
    val primaryAbi: String,
    val hasQuestPassthroughFeature: Boolean,
    val hasVrHeadtrackingFeature: Boolean,
    val nativeAudioSampleRateHz: Int,
    val nativeAudioFramesPerBuffer: Int,
    val hasLowLatencyAudio: Boolean,
    val hasProAudio: Boolean,
    val hevcDecoder: DecoderCapabilityInfo?,
    val av1Decoder: DecoderCapabilityInfo?,
    val hasOpusDecoder: Boolean,
)

object DeviceCapabilitiesInspector {

    fun inspect(context: Context): DeviceHardwareProfile {
        val pm = context.packageManager
        val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager

        val sampleRate = audioManager?.getProperty(AudioManager.PROPERTY_OUTPUT_SAMPLE_RATE)
            ?.toIntOrNull() ?: 48_000
        val framesPerBuf = audioManager?.getProperty(AudioManager.PROPERTY_OUTPUT_FRAMES_PER_BUFFER)
            ?.toIntOrNull() ?: 192

        val codecList = runCatching {
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.toList()
        }.getOrDefault(emptyList())

        val hevc = findBestVideoDecoder(codecList, "video/hevc", "HEVC (H.265)")
        val av1 = findBestVideoDecoder(codecList, "video/av01", "AV1")
        val hasOpus = codecList.any { info ->
            !info.isEncoder && info.supportedTypes.any { it.equals("audio/opus", ignoreCase = true) }
        }

        return DeviceHardwareProfile(
            deviceModel = "${Build.MANUFACTURER} ${Build.MODEL}".trim(),
            socHardware = Build.HARDWARE.ifBlank { Build.BOARD },
            androidVersion = "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})",
            primaryAbi = Build.SUPPORTED_ABIS.firstOrNull() ?: "unknown",
            hasQuestPassthroughFeature = pm.hasSystemFeature("com.oculus.feature.PASSTHROUGH"),
            hasVrHeadtrackingFeature = pm.hasSystemFeature("android.hardware.vr.headtracking"),
            nativeAudioSampleRateHz = sampleRate,
            nativeAudioFramesPerBuffer = framesPerBuf,
            hasLowLatencyAudio = pm.hasSystemFeature(PackageManager.FEATURE_AUDIO_LOW_LATENCY),
            hasProAudio = pm.hasSystemFeature(PackageManager.FEATURE_AUDIO_PRO),
            hevcDecoder = hevc,
            av1Decoder = av1,
            hasOpusDecoder = hasOpus,
        )
    }

    private fun findBestVideoDecoder(
        codecs: List<MediaCodecInfo>,
        mimeType: String,
        label: String,
    ): DecoderCapabilityInfo? {
        val candidates = codecs.filter { info ->
            !info.isEncoder && info.supportedTypes.any { it.equals(mimeType, ignoreCase = true) }
        }
        if (candidates.isEmpty()) return null

        val best = candidates.sortedByDescending { info ->
            var score = 0
            if (isHardwareDecoder(info)) score += 10
            if (supportsLowLatency(info, mimeType)) score += 5
            score
        }.first()

        val caps = runCatching { best.getCapabilitiesForType(mimeType) }.getOrNull()
        val videoCaps = caps?.videoCapabilities
        val maxW = videoCaps?.supportedWidths?.upper ?: 1920
        val maxH = videoCaps?.supportedHeights?.upper ?: 1080
        val fps1080 = runCatching {
            videoCaps?.getSupportedFrameRatesFor(1920, 1080)?.upper?.toInt() ?: 60
        }.getOrDefault(60)

        return DecoderCapabilityInfo(
            mimeType = mimeType,
            codecLabel = label,
            decoderName = best.name,
            isHardwareAccelerated = isHardwareDecoder(best),
            supportsLowLatency = supportsLowLatency(best, mimeType),
            maxWidth = maxW,
            maxHeight = maxH,
            maxFrameRateAt1080p = fps1080,
        )
    }

    private fun isHardwareDecoder(info: MediaCodecInfo): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            info.isHardwareAccelerated
        } else {
            val lower = info.name.lowercase()
            !lower.startsWith("omx.google.") && !lower.startsWith("c2.android.")
        }
    }

    private fun supportsLowLatency(info: MediaCodecInfo, mimeType: String): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return false
        return runCatching {
            info.getCapabilitiesForType(mimeType)
                .isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency)
        }.getOrDefault(false)
    }
}
