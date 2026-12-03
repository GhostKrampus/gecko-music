package app.gecko.sdk;

/**
 * Entry point of a package's Android code (the class named by
 * {@code android.entry} in gko.json). It needs a public no-argument
 * constructor.
 *
 * <p>Package code runs in its own class loader: it sees the platform
 * ({@code java.*}, {@code android.*}) and this SDK ({@code app.gecko.sdk.*}),
 * and nothing else from the app. Bundle your own libraries (Media3, an
 * ExoPlayer fork, OkHttp, ...) in the package's dex; they cannot clash with
 * the app's copies.
 *
 * <p>Written in Java so packages can be built with plain {@code javac} and
 * {@code d8} as well as with Kotlin.
 */
public interface GkoAndroidPackage {
    /** Version of this interface. Bumped only for breaking changes. */
    int API_VERSION = 1;

    /** Called once, right after the class is created. */
    void onLoad(GkoAndroidHost host) throws Exception;

    /**
     * Handle one call. Input and output are JSON text. Throwing counts as a
     * crash: two in a row disable the package until the user turns it back on.
     */
    String call(String method, String inputJson) throws Exception;

    /** Called before the package is unloaded. */
    void shutdown();
}
