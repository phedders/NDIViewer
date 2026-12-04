package com.example.ndiviewer;

import android.view.Surface;

/** JNI bridge to an NDI receiver and its Surface renderer. */
public final class NdiPlayer implements AutoCloseable {
    static {
        System.loadLibrary("ndi");
        System.loadLibrary("ndi_viewer_jni");
    }

    private long handle;

    public NdiPlayer(String connectName, String connectUrl, int colorFormat, int bandwidth) {
        handle = nativeCreate(
                connectName == null ? "" : connectName,
                connectUrl == null ? "" : connectUrl,
                colorFormat,
                bandwidth);
        if (handle == 0) {
            throw new IllegalStateException("could not create NDI receiver");
        }
    }

    public void start(Surface surface) {
        if (handle != 0) {
            nativeStart(handle, surface);
        }
    }

    public void stop() {
        if (handle != 0) {
            nativeStop(handle);
        }
    }

    /** Cap the native RGBA output resolution; 0x0 means native. */
    public void setRenderSize(int width, int height) {
        if (handle != 0) {
            nativeSetRenderSize(handle, width, height);
        }
    }

    /** Live JSON status for the info dialog and HUD. */
    public String statusJson() {
        return handle == 0 ? "{}" : nativeStatus(handle);
    }

    @Override
    public void close() {
        if (handle != 0) {
            nativeDestroy(handle);
            handle = 0;
        }
    }

    private static native long nativeCreate(
            String connectName, String connectUrl, int colorFormat, int bandwidth);

    private static native void nativeStart(long handle, Surface surface);

    private static native void nativeStop(long handle);

    private static native void nativeSetRenderSize(long handle, int width, int height);

    private static native void nativeDestroy(long handle);

    private static native String nativeStatus(long handle);
}
