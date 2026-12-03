package app.gecko.shell

import dalvik.system.DexClassLoader
import java.io.File

/**
 * Parent for package class loaders. Package code may see the platform
 * (java.*, android.*, via the boot class loader) and the package SDK
 * (app.gecko.sdk.*) and nothing else from the app. So a package can bundle
 * its own Media3 or ExoPlayer fork without clashing with the app's copy, and
 * it cannot reach into app internals.
 */
internal class SdkOnlyParent(private val app: ClassLoader) :
    ClassLoader(String::class.java.classLoader) {

    override fun loadClass(name: String, resolve: Boolean): Class<*> {
        if (name.startsWith(SDK_PREFIX)) return app.loadClass(name)
        return super.loadClass(name, resolve)
    }

    companion object {
        const val SDK_PREFIX = "app.gecko.sdk."
    }
}

/**
 * Loads the read-only dex files that Rust verified and installed
 * ([app.gecko.core.shellInstallAndroidCode]). One loader per package.
 */
internal object PackageClassLoader {
    fun create(dexPaths: List<String>, app: ClassLoader): ClassLoader {
        require(dexPaths.isNotEmpty()) { "package has no dex files" }
        for (path in dexPaths) {
            // Android 14+ refuses writable dex; Rust already made them read-only.
            check(!File(path).canWrite()) { "dex file is writable: $path" }
        }
        return DexClassLoader(
            dexPaths.joinToString(File.pathSeparator),
            null, // optimized output directory is ignored since API 26
            null, // native code goes through gko-loader, not System.loadLibrary
            SdkOnlyParent(app),
        )
    }
}
