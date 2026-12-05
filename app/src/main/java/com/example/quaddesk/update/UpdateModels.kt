package com.example.quaddesk.update

enum class UpdateChannel(
    val label: String,
    val shortBadge: String,
    val description: String,
) {
    STABLE(
        label = "Stable",
        shortBadge = "Stable",
        description = "Published GitHub Releases only (v* tags)",
    ),
    PRERELEASE(
        label = "Pre-release",
        shortBadge = "Pre-release",
        description = "Published releases including beta & RC pre-releases",
    ),
    DRAFT(
        label = "Draft",
        shortBadge = "Draft",
        description = "Includes main-branch CI draft releases (GitHub token required)",
    ),
}

data class SemVer(
    val major: Int,
    val minor: Int,
    val patch: Int,
    val prerelease: List<String> = emptyList(),
) : Comparable<SemVer> {

    override fun compareTo(other: SemVer): Int {
        if (major != other.major) return major.compareTo(other.major)
        if (minor != other.minor) return minor.compareTo(other.minor)
        if (patch != other.patch) return patch.compareTo(other.patch)

        val thisIsStable = prerelease.isEmpty()
        val otherIsStable = other.prerelease.isEmpty()
        if (thisIsStable && otherIsStable) return 0
        if (thisIsStable) return 1
        if (otherIsStable) return -1

        val maxLen = maxOf(prerelease.size, other.prerelease.size)
        for (i in 0 until maxLen) {
            val a = prerelease.getOrNull(i) ?: return -1
            val b = other.prerelease.getOrNull(i) ?: return 1
            if (a == b) continue
            val aNum = a.toLongOrNull()
            val bNum = b.toLongOrNull()
            return when {
                aNum != null && bNum != null -> aNum.compareTo(bNum)
                aNum != null -> -1 // SemVer 2.0: numeric identifiers have lower precedence than non-numeric
                bNum != null -> 1
                else -> a.compareTo(b)
            }
        }
        return 0
    }

    override fun toString(): String {
        val core = "$major.$minor.$patch"
        return if (prerelease.isEmpty()) core else "$core-${prerelease.joinToString(".")}"
    }

    companion object {
        private val SEMVER_REGEX = Regex(
            """^[vV]?(\d+)\.(\d+)(?:\.(\d+))?(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$""",
        )

        fun parse(raw: String): SemVer? {
            val trimmed = raw.trim()
            val match = SEMVER_REGEX.matchEntire(trimmed) ?: return null
            val major = match.groupValues[1].toIntOrNull() ?: return null
            val minor = match.groupValues[2].toIntOrNull() ?: return null
            val patch = match.groupValues[3].ifBlank { "0" }.toIntOrNull() ?: 0
            val preRaw = match.groupValues[4]
            val prerelease = if (preRaw.isBlank()) {
                emptyList()
            } else {
                preRaw.split('.').filter { it.isNotBlank() }
            }
            return SemVer(major, minor, patch, prerelease)
        }
    }
}

data class ReleaseAsset(
    val name: String,
    val downloadUrl: String,
    val sizeBytes: Long,
) {
    val formattedSizeMb: String
        get() = if (sizeBytes <= 0L) {
            "—"
        } else {
            val mb = sizeBytes / (1024.0 * 1024.0)
            String.format(java.util.Locale.US, "%.1f MB", mb)
        }
}

data class GitHubReleaseInfo(
    val id: Long,
    val tagName: String,
    val title: String,
    val body: String,
    val htmlUrl: String,
    val isDraft: Boolean,
    val isPrerelease: Boolean,
    val timestampIso: String,
    val assets: List<ReleaseAsset>,
) {
    val channelBadge: String
        get() = when {
            isDraft -> "Draft"
            isPrerelease -> "Pre-release"
            else -> "Stable"
        }

    val androidApkAsset: ReleaseAsset?
        get() = assets.firstOrNull {
            it.name.contains("Android", ignoreCase = true) && it.name.endsWith(".apk", ignoreCase = true)
        }

    val questApkAsset: ReleaseAsset?
        get() = assets.firstOrNull {
            it.name.contains("Quest", ignoreCase = true) && it.name.endsWith(".apk", ignoreCase = true)
        }

    val windowsHostAsset: ReleaseAsset?
        get() = assets.firstOrNull {
            it.name.contains("Host", ignoreCase = true) && it.name.endsWith(".zip", ignoreCase = true)
        }
}

sealed interface UpdateCheckState {
    data object Idle : UpdateCheckState
    data object Checking : UpdateCheckState
    data class NeedsRepository(val channel: UpdateChannel) : UpdateCheckState
    data class UpToDate(
        val currentVersion: String,
        val latestRelease: GitHubReleaseInfo,
        val channel: UpdateChannel,
        val checkedAtMs: Long,
    ) : UpdateCheckState

    data class UpdateAvailable(
        val currentVersion: String,
        val latestRelease: GitHubReleaseInfo,
        val channel: UpdateChannel,
        val checkedAtMs: Long,
    ) : UpdateCheckState

    data class Error(
        val message: String,
        val requiresTokenForDraft: Boolean = false,
    ) : UpdateCheckState
}
