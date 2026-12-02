package app.gecko.shell

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.gecko.core.shellPing
import app.gecko.core.shellStartCore
import app.gecko.core.shellStatusNow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** P0.5: the core starts and reports state from Kotlin with no UI opened. */
@RunWith(AndroidJUnit4::class)
class HeadlessCoreTest {
    @Test
    fun coreStartsWithoutFlutter() {
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        val dir = ctx.filesDir.resolve("core-test").absolutePath
        val status = shellStartCore(dir, "kotlin-headless")
        assertTrue(status.version.isNotEmpty())
        assertEquals("idle", shellStatusNow().state)
        assertTrue(shellPing().startsWith("gecko-core"))
    }
}
