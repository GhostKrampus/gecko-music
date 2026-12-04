package app.gecko.shell

import android.content.Context
import android.util.Log
import app.gecko.core.shellInstallAndroidCode
import app.gecko.core.shellPackageCallBegin
import app.gecko.core.shellPackageCallEnd
import app.gecko.sdk.GkoAndroidHost
import app.gecko.sdk.GkoAndroidPackage
import java.io.File
import java.util.concurrent.ConcurrentHashMap

/** A package whose Android code is loaded and ready for calls. */
class LoadedPackage internal constructor(
    val id: String,
    val version: String,
    val entry: String,
    internal val instance: GkoAndroidPackage,
    internal val loader: ClassLoader,
)

class PackageDisabledException(id: String) :
    IllegalStateException("package $id is disabled after repeated crashes")

/**
 * Loads packages' Android code and calls into it. Rust verifies signatures and
 * installs the dex files read-only; this side only does class loading and
 * crash accounting (shared with native packages through the Rust crash guard).
 */
object PackageHost {
    private const val TAG = "PackageHost"
    private val loaded = ConcurrentHashMap<String, LoadedPackage>()

    /**
     * Verify (against the keys the core trusts), install and load the
     * unpacked package in [packageDir].
     */
    @Synchronized
    fun load(context: Context, packageDir: String): LoadedPackage {
        val code = shellInstallAndroidCode(packageDir)
        loaded.remove(code.id)?.let { unload(it) }

        val loader = PackageClassLoader.create(code.dexPaths, PackageHost::class.java.classLoader!!)
        val instance = guarded(code.id) {
            val cls = loader.loadClass(code.entry)
            require(GkoAndroidPackage::class.java.isAssignableFrom(cls)) {
                "${code.entry} does not implement GkoAndroidPackage"
            }
            val pkg = cls.getDeclaredConstructor().newInstance() as GkoAndroidPackage
            pkg.onLoad(Host(code.id, context.filesDir.resolve("packages/data/${code.id}")))
            pkg
        }
        val pkg = LoadedPackage(code.id, code.version, code.entry, instance, loader)
        loaded[code.id] = pkg
        Log.i(TAG, "loaded ${code.id} ${code.version} (${code.entry})")
        return pkg
    }

    /** Call [method] on a loaded package. Throws what the package threw. */
    fun call(id: String, method: String, inputJson: String): String {
        val pkg = loaded[id] ?: throw IllegalStateException("package $id is not loaded")
        return guarded(id) { pkg.instance.call(method, inputJson) }
    }

    fun isLoaded(id: String): Boolean = loaded.containsKey(id)

    private fun unload(pkg: LoadedPackage) {
        try {
            pkg.instance.shutdown()
        } catch (e: Throwable) {
            Log.w(TAG, "${pkg.id} threw in shutdown", e)
        }
    }

    /**
     * Run package code with the crash marker set. A process death inside
     * [block] is blamed on [id] at the next start; a thrown exception counts
     * now. Two in a row disable the package.
     */
    private fun <T> guarded(id: String, block: () -> T): T {
        shellPackageCallBegin(id)
        val result = try {
            block()
        } catch (e: Throwable) {
            val disabled = shellPackageCallEnd(id, false)
            if (disabled) {
                loaded.remove(id)?.let { unload(it) }
                Log.e(TAG, "disabled $id after repeated crashes", e)
                throw PackageDisabledException(id).apply { initCause(e) }
            }
            throw e
        }
        shellPackageCallEnd(id, true)
        return result
    }

    private class Host(private val id: String, private val dir: File) : GkoAndroidHost {
        override fun apiVersion(): Int = GkoAndroidPackage.API_VERSION
        override fun packageId(): String = id
        override fun dataDir(): String = dir.apply { mkdirs() }.absolutePath
        override fun log(message: String) {
            Log.i("gko:$id", message)
        }
    }
}
