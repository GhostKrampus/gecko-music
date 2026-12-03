package app.gecko.sdk;

/** What the app offers to a package's Android code. Grows with API_VERSION. */
public interface GkoAndroidHost {
    /** The host's {@link GkoAndroidPackage#API_VERSION}. */
    int apiVersion();

    /** The package's id from gko.json. */
    String packageId();

    /** A private, writable folder for this package. */
    String dataDir();

    /** Write to the app log (logcat tag "gko:&lt;id&gt;"). */
    void log(String message);
}
