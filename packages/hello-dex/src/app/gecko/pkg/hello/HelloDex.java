package app.gecko.pkg.hello;

import app.gecko.sdk.GkoAndroidHost;
import app.gecko.sdk.GkoAndroidPackage;

/**
 * Test package for the Android-code spike (P0.9). Methods:
 *
 * <ul>
 *   <li>{@code hello}: a greeting and the host API version.
 *   <li>{@code isolation}: which classes this package can and cannot see.
 *   <li>{@code crash}: throws, to exercise the crash guard.
 * </ul>
 */
public final class HelloDex implements GkoAndroidPackage {
    private GkoAndroidHost host;

    @Override
    public void onLoad(GkoAndroidHost host) {
        this.host = host;
        host.log("hello-dex loaded, data dir " + host.dataDir());
    }

    @Override
    public String call(String method, String inputJson) {
        switch (method) {
            case "hello":
                return "{\"message\":\"Hello from Android code in a .gko package\","
                        + "\"package\":\"" + host.packageId() + "\","
                        + "\"hostApi\":" + host.apiVersion() + "}";
            case "isolation":
                return "{"
                        + "\"seesPlatform\":" + sees("android.os.Build") + ","
                        + "\"seesSdk\":" + sees("app.gecko.sdk.GkoAndroidHost") + ","
                        + "\"seesAppClasses\":" + sees("app.gecko.shell.GeckoShell") + ","
                        + "\"seesAppKotlin\":" + sees("kotlin.Unit") + ","
                        + "\"seesAppFlutter\":" + sees("io.flutter.embedding.android.FlutterActivity")
                        + "}";
            case "crash":
                throw new IllegalStateException("hello-dex crashed on purpose");
            default:
                throw new UnsupportedOperationException("unknown method " + method);
        }
    }

    @Override
    public void shutdown() {
        if (host != null) host.log("hello-dex shutting down");
    }

    private boolean sees(String className) {
        try {
            Class.forName(className, false, HelloDex.class.getClassLoader());
            return true;
        } catch (ClassNotFoundException e) {
            return false;
        }
    }
}
