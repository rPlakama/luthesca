package dev.luthesca.mobile.core.download

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * W0-M3 naming hardening: sanitized + SHA-256-suffixed work directories and page file
 * names prevent path traversal and cross-work collisions; structured chapter file names
 * are shared between the download writer and the offline reader.
 */
class WorkDownloadStoreNamingTest {

    @Test
    fun sha256MatchesKnownVector() {
        assertEquals(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            WorkDownloadStore.sha256Hex("abc"),
        )
        assertEquals(64, WorkDownloadStore.sha256Hex("anything").length)
    }

    @Test
    fun workDirNameIsSanitizedHashedAndStable() {
        val plain = WorkDownloadStore.workDirName("w1")
        assertTrue(plain.startsWith("work_w1_"))
        assertEquals(plain, WorkDownloadStore.workDirName("w1"))
        assertTrue(Regex("^work_w1_[0-9a-f]{12}$").matches(plain))

        // Traversal / separators are neutralized and can never escape the base directory.
        val hostile = WorkDownloadStore.workDirName("../../etc/passwd")
        assertFalse(hostile.contains('/'))
        assertFalse(hostile.contains('\\'))
        assertFalse(hostile.contains(".."))
        assertTrue(hostile.startsWith("work_"))

        val windowsStyle = WorkDownloadStore.workDirName("..\\..\\windows")
        assertFalse(windowsStyle.contains('\\'))
    }

    @Test
    fun worksWithSimilarSanitizedIdsDoNotCollide() {
        // Both ids sanitize to the same stem ("a_b"); the SHA-256 suffix keeps them distinct.
        val slash = WorkDownloadStore.workDirName("a/b")
        val underscore = WorkDownloadStore.workDirName("a_b")
        assertTrue(slash.contains("a_b"))
        assertTrue(underscore.contains("a_b"))
        assertNotEquals(slash, underscore)
    }

    @Test
    fun sanitizeFileNameStripsSeparatorsAndDotOnlyNames() {
        assertEquals("etc_passwd", WorkDownloadStore.sanitizeFileName("../../etc/passwd"))
        assertEquals("luthesca_work", WorkDownloadStore.sanitizeFileName(".."))
        assertEquals("luthesca_work", WorkDownloadStore.sanitizeFileName("   "))
        assertEquals("a_b", WorkDownloadStore.sanitizeFileName("a:b"))
        assertTrue(WorkDownloadStore.sanitizeFileName("x".repeat(200)).length <= 64)
    }

    @Test
    fun pageFileNamesAreHashedPerWorkAndPage() {
        val first = WorkDownloadStore.pageFileName("w1", 0)
        val same = WorkDownloadStore.pageFileName("w1", 0)
        val nextPage = WorkDownloadStore.pageFileName("w1", 1)
        val otherWork = WorkDownloadStore.pageFileName("w2", 0)
        assertEquals(first, same)
        assertTrue(Regex("^p0_[0-9a-f]{8}\\.img$").matches(first))
        assertTrue(Regex("^p1_[0-9a-f]{8}\\.img$").matches(nextPage))
        assertNotEquals(first, otherWork)

        val hostile = WorkDownloadStore.pageFileName("../../x", 7)
        assertFalse(hostile.contains('/'))
        assertTrue(hostile.startsWith("p7_"))
    }

    @Test
    fun chapterFileNamesAreStructuredJson() {
        assertEquals("ch_1.json", WorkDownloadStore.chapterFileName(1))
        assertEquals("ch_42.json", WorkDownloadStore.chapterFileName(42))
        assertEquals(".complete", WorkDownloadStore.COMPLETE_MARKER)
    }
}
