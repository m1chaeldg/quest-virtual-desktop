package com.example.quaddesk.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GitHubReleaseUpdaterTest {

    private val updater = GitHubReleaseUpdater()

    @Test
    fun semVerComparisonFollowsSemVer2Precedence() {
        val alpha = SemVer.parse("v0.2.0-alpha.1")!!
        val beta1 = SemVer.parse("v0.2.0-beta.1")!!
        val beta2 = SemVer.parse("v0.2.0-beta.2")!!
        val beta10 = SemVer.parse("v0.2.0-beta.10")!!
        val stable = SemVer.parse("v0.2.0")!!
        val nextPatch = SemVer.parse("0.2.1+g1234abc")!!

        assertTrue(alpha < beta1)
        assertTrue(beta1 < beta2)
        assertTrue(beta2 < beta10)
        assertTrue(beta10 < stable)
        assertTrue(stable < nextPatch)
        assertEquals(SemVer(1, 0, 0), SemVer.parse("1.0"))
        assertNull(SemVer.parse("not-a-version"))
    }

    @Test
    fun channelFilteringRespectsStablePrereleaseAndDraft() {
        val stable = release(id = 1, tag = "v0.1.5", draft = false, prerelease = false)
        val pre = release(id = 2, tag = "v0.2.0-beta.1", draft = false, prerelease = true)
        val draft = release(id = 3, tag = "v0.2.0", draft = true, prerelease = false)
        val all = listOf(stable, pre, draft)

        val stableOnly = updater.filterByChannel(all, UpdateChannel.STABLE)
        assertEquals(listOf(stable), stableOnly)

        val preIncluded = updater.filterByChannel(all, UpdateChannel.PRERELEASE)
        assertEquals(listOf(stable, pre), preIncluded)
        assertEquals(pre, updater.selectNewestRelease(preIncluded))

        val draftIncluded = updater.filterByChannel(all, UpdateChannel.DRAFT)
        assertEquals(all, draftIncluded)
        assertEquals(draft, updater.selectNewestRelease(draftIncluded))
    }

    @Test
    fun normalizeRepoSlugAcceptsSlugAndGitHubUrl() {
        assertEquals("octocat/quaddesk", updater.normalizeRepoSlug("octocat/quaddesk"))
        assertEquals("octocat/quaddesk", updater.normalizeRepoSlug("https://github.com/octocat/quaddesk.git"))
        assertNull(updater.normalizeRepoSlug("invalid repo"))
    }

    @Test
    fun isReleaseNewerDetectsUpgradesAndDraftBuilds() {
        val newerStable = release(id = 1, tag = "v0.2.0", draft = false, prerelease = false)
        val sameDraft = release(id = 2, tag = "v0.1.5", draft = true, prerelease = false)

        assertTrue(updater.isReleaseNewer("0.1.5", newerStable, UpdateChannel.STABLE))
        assertFalse(updater.isReleaseNewer("0.2.0", newerStable, UpdateChannel.STABLE))
        assertTrue(updater.isReleaseNewer("0.1.5", sameDraft, UpdateChannel.DRAFT))
        assertNotNull(newerStable.channelBadge)
    }

    private fun release(
        id: Long,
        tag: String,
        draft: Boolean,
        prerelease: Boolean,
    ) = GitHubReleaseInfo(
        id = id,
        tagName = tag,
        title = "QuadDesk $tag",
        body = "",
        htmlUrl = "https://github.com/example/quaddesk/releases/tag/$tag",
        isDraft = draft,
        isPrerelease = prerelease,
        timestampIso = "2026-12-05T00:00:00Z",
        assets = emptyList(),
    )
}
