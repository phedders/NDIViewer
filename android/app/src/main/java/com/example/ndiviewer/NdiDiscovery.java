package com.example.ndiviewer;

/** JNI bridge to the NDI discovery API. */
public final class NdiDiscovery {
    static {
        System.loadLibrary("ndi");
        System.loadLibrary("ndi_viewer_jni");
    }

    private NdiDiscovery() {
    }

    /** JSON describing the loaded NDI runtime and API level. */
    public static String runtimeInfo() {
        return nativeRuntimeInfo();
    }

    public static void start(boolean showLocal, String groups, String extraIps) {
        nativeStartDiscovery(showLocal, groups, extraIps);
    }

    /** Returns alternating name, URL strings. */
    public static String[] poll(int timeoutMs) {
        return nativePollSources(timeoutMs);
    }

    public static void stop() {
        nativeStopDiscovery();
    }

    /** Set NDI_CONFIG_DIR before the runtime is initialized. */
    public static void setConfigDir(String dir) {
        nativeSetConfigDir(dir);
    }

    private static native void nativeStartDiscovery(
            boolean showLocal, String groups, String extraIps);

    private static native String[] nativePollSources(int timeoutMs);

    private static native void nativeStopDiscovery();

    private static native String nativeRuntimeInfo();

    private static native void nativeSetConfigDir(String dir);
}
