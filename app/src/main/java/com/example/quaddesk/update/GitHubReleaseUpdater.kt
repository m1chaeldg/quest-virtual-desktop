package com.example.quaddesk.update

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

class GitHubReleaseUpdater {

    suspend fun checkForUpdates(
        repoSlug: String,
        channel: UpdateChannel,
        currentVersion: String,
        authToken: String = "",
    ): UpdateCheckState = withContext(Dispatchers.IO) {
        val cleanedRepo = normalizeRepoSlug(repoSlug)
        if (cleanedRepo == null) {
            return@withContext if (repoSlug.isBlank()) {
                UpdateCheckState.NeedsRepository(channel)
            } else {
                UpdateCheckState.Error(
                    message = "Enter a valid GitHub repository in owner/repo format (for example: myorg/quaddesk).",
                )
            }
        }

        val cleanToken = authToken.trim()
        if (channel == UpdateChannel.DRAFT && cleanToken.isEmpty()) {
            return@withContext UpdateCheckState.Error(
                message = "GitHub only exposes Draft Releases to authenticated requests. Add a GitHub Personal Access Token (contents:read) below, or switch to Stable / Pre-release.",
                requiresTokenForDraft = true,
            )
        }

        val apiUrl = "https://api.github.com/repos/$cleanedRepo/releases?per_page=30"
        val connection = (URL(apiUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 10_000
            readTimeout = 15_000
            setRequestProperty("Accept", "application/vnd.github+json")
            setRequestProperty("X-GitHub-Api-Version", "2022-11-28")
            setRequestProperty("User-Agent", "QuadDesk-Android/$currentVersion")
            if (cleanToken.isNotEmpty()) {
                setRequestProperty("Authorization", "Bearer $cleanToken")
            }
        }

        try {
            val statusCode = connection.responseCode
            val stream = if (statusCode in 200..299) connection.inputStream else connection.errorStream
            val body = stream?.use { input -> readBoundedUtf8(input, MAX_RESPONSE_BYTES) }.orEmpty()

            when (statusCode) {
                in 200..299 -> {
                    val allReleases = parseReleases(body)
                    val matching = filterByChannel(allReleases, channel)
                    val latest = selectNewestRelease(matching)
                        ?: return@withContext UpdateCheckState.Error(
                            message = when (channel) {
                                UpdateChannel.STABLE -> "No published stable releases found in $cleanedRepo yet."
                                UpdateChannel.PRERELEASE -> "No published releases or pre-releases found in $cleanedRepo yet."
                                UpdateChannel.DRAFT -> "No releases (including drafts) found in $cleanedRepo yet."
                            },
                        )

                    val checkedAt = System.currentTimeMillis()
                    val isNewer = isReleaseNewer(currentVersion = currentVersion, candidate = latest, channel = channel)
                    if (isNewer) {
                        UpdateCheckState.UpdateAvailable(
                            currentVersion = currentVersion,
                            latestRelease = latest,
                            channel = channel,
                            checkedAtMs = checkedAt,
                        )
                    } else {
                        UpdateCheckState.UpToDate(
                            currentVersion = currentVersion,
                            latestRelease = latest,
                            channel = channel,
                            checkedAtMs = checkedAt,
                        )
                    }
                }

                401 -> UpdateCheckState.Error(
                    message = "GitHub rejected the access token (HTTP 401). Verify your token and try again.",
                    requiresTokenForDraft = channel == UpdateChannel.DRAFT,
                )

                403 -> UpdateCheckState.Error(
                    message = "GitHub API access denied or rate-limited (HTTP 403). Add a GitHub token with contents:read scope.",
                    requiresTokenForDraft = channel == UpdateChannel.DRAFT,
                )

                404 -> UpdateCheckState.Error(
                    message = "Repository $cleanedRepo was not found or is private (HTTP 404). Check owner/repo or add a GitHub token.",
                )

                else -> UpdateCheckState.Error(
                    message = "GitHub Releases check failed (HTTP $statusCode).",
                )
            }
        } catch (e: Exception) {
            UpdateCheckState.Error(
                message = "Unable to reach GitHub Releases: ${e.localizedMessage ?: e.javaClass.simpleName}",
            )
        } finally {
            connection.disconnect()
        }
    }

    internal fun normalizeRepoSlug(raw: String): String? {
        val cleaned = raw.trim()
            .removePrefix("https://github.com/")
            .removePrefix("http://github.com/")
            .removePrefix("github.com/")
            .removeSuffix(".git")
            .trim('/')
        if (cleaned.contains("..")) return null
        return if (REPO_SLUG_REGEX.matches(cleaned)) cleaned else null
    }

    internal fun filterByChannel(
        releases: List<GitHubReleaseInfo>,
        channel: UpdateChannel,
    ): List<GitHubReleaseInfo> = when (channel) {
        UpdateChannel.STABLE -> releases.filter { !it.isDraft && !it.isPrerelease }
        UpdateChannel.PRERELEASE -> releases.filter { !it.isDraft }
        UpdateChannel.DRAFT -> releases
    }

    internal fun selectNewestRelease(releases: List<GitHubReleaseInfo>): GitHubReleaseInfo? {
        if (releases.isEmpty()) return null
        return releases.maxWithOrNull { a, b ->
            val verA = SemVer.parse(a.tagName)
            val verB = SemVer.parse(b.tagName)
            when {
                verA != null && verB != null -> {
                    val cmp = verA.compareTo(verB)
                    if (cmp != 0) cmp else a.timestampIso.compareTo(b.timestampIso)
                }

                else -> a.timestampIso.compareTo(b.timestampIso)
            }
        }
    }

    internal fun isReleaseNewer(
        currentVersion: String,
        candidate: GitHubReleaseInfo,
        channel: UpdateChannel,
    ): Boolean {
        val currentSemVer = SemVer.parse(currentVersion)
        val candidateSemVer = SemVer.parse(candidate.tagName)
        if (currentSemVer != null && candidateSemVer != null) {
            val cmp = candidateSemVer.compareTo(currentSemVer)
            if (cmp > 0) return true
            if (cmp < 0) return false
            // Same SemVer: only surface if user explicitly tracks Draft releases and candidate is a draft build
            return channel == UpdateChannel.DRAFT && candidate.isDraft
        }
        val normalizedCurrent = currentVersion.trim().removePrefix("v").removePrefix("V")
        val normalizedCandidate = candidate.tagName.trim().removePrefix("v").removePrefix("V")
        return normalizedCandidate.isNotEmpty() && normalizedCandidate != normalizedCurrent
    }

    private fun parseReleases(rawJson: String): List<GitHubReleaseInfo> {
        val arr = JSONArray(rawJson)
        val results = ArrayList<GitHubReleaseInfo>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            results.add(parseReleaseObject(obj))
        }
        return results
    }

    private fun parseReleaseObject(obj: JSONObject): GitHubReleaseInfo {
        val assetsArr = obj.optJSONArray("assets") ?: JSONArray()
        val assets = ArrayList<ReleaseAsset>(assetsArr.length())
        for (j in 0 until assetsArr.length()) {
            val a = assetsArr.optJSONObject(j) ?: continue
            val name = a.optString("name").trim()
            val url = a.optString("browser_download_url").trim()
            if (name.isNotEmpty() && isTrustedGitHubUrl(url)) {
                assets.add(
                    ReleaseAsset(
                        name = name,
                        downloadUrl = url,
                        sizeBytes = a.optLong("size", 0L),
                    ),
                )
            }
        }

        val tagName = obj.optString("tag_name").trim()
        val title = obj.optString("name").trim().ifEmpty { tagName.ifEmpty { "Draft Release" } }
        val publishedAt = obj.optString("published_at").takeIf { it.isNotBlank() && it != "null" }
        val createdAt = obj.optString("created_at").takeIf { it.isNotBlank() && it != "null" }
        val rawHtmlUrl = obj.optString("html_url").trim()
        val safeHtmlUrl = if (isTrustedGitHubUrl(rawHtmlUrl)) rawHtmlUrl else ""

        return GitHubReleaseInfo(
            id = obj.optLong("id", 0L),
            tagName = tagName.ifEmpty { title },
            title = title,
            body = obj.optString("body").orEmpty().trim(),
            htmlUrl = safeHtmlUrl,
            isDraft = obj.optBoolean("draft", false),
            isPrerelease = obj.optBoolean("prerelease", false),
            timestampIso = publishedAt ?: createdAt.orEmpty(),
            assets = assets,
        )
    }

    private fun readBoundedUtf8(input: InputStream, maxBytes: Int): String {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (true) {
            val read = input.read(buf)
            if (read <= 0) break
            val allowed = (maxBytes - total).coerceAtMost(read)
            if (allowed > 0) {
                out.write(buf, 0, allowed)
                total += allowed
            }
            if (total >= maxBytes) break
        }
        return out.toString(Charsets.UTF_8.name())
    }

    companion object {
        private val REPO_SLUG_REGEX = Regex("""^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$""")
        private const val MAX_RESPONSE_BYTES = 2 * 1024 * 1024
        private val TRUSTED_GITHUB_HOSTS = setOf(
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
        )

        fun isTrustedGitHubUrl(url: String): Boolean {
            val trimmed = url.trim()
            if (!trimmed.startsWith("https://")) return false
            val uri = runCatching { URI(trimmed) }.getOrNull() ?: return false
            if (!uri.scheme.equals("https", ignoreCase = true)) return false
            if (uri.rawUserInfo != null) return false
            val host = uri.host?.lowercase() ?: return false
            return host in TRUSTED_GITHUB_HOSTS
        }
    }
}
