package com.example.ndiviewer;

import android.content.Context;
import android.util.Log;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.Locale;

/**
 * Enables NDI runtime logging and tails its per-process log to discover the
 * negotiated transport. The public NDI SDK does not expose the active
 * transport directly.
 */
public final class NdiTransport {
    private static final String TAG = "NdiViewer";
    private static boolean configured;
    private static volatile String label = "NDI";
    private static volatile String raw = "";

    private NdiTransport() {
    }

    public static synchronized void configure(Context context) {
        if (configured) {
            return;
        }
        configured = true;

        try {
            File configDir = new File(context.getFilesDir(), "ndi-config");
            File logDir = new File(context.getFilesDir(), "ndi-logs");
            if (!configDir.exists() && !configDir.mkdirs()) {
                throw new IllegalStateException("could not create NDI config dir");
            }
            if (!logDir.exists() && !logDir.mkdirs()) {
                throw new IllegalStateException("could not create NDI log dir");
            }

            JSONObject root = new JSONObject();
            JSONObject ndi = new JSONObject();
            String discoveryServer = context
                    .getSharedPreferences("ndi_viewer_settings", Context.MODE_PRIVATE)
                    .getString("discovery_server", "");
            if (!discoveryServer.isEmpty()) {
                JSONObject networks = new JSONObject();
                networks.put("discovery", discoveryServer);
                ndi.put("networks", networks);
            }
            JSONObject log = new JSONObject();
            log.put("enable", true);
            log.put("level", 3);
            log.put("dir", logDir.getAbsolutePath());
            ndi.put("log", log);
            root.put("ndi", ndi);

            File configFile = new File(configDir, "ndi-config.v1.json");
            try (FileOutputStream out = new FileOutputStream(configFile)) {
                out.write(root.toString(2).getBytes(StandardCharsets.UTF_8));
            }

            NdiDiscovery.setConfigDir(configDir.getAbsolutePath());
            startTailer(new File(logDir, "ndi_log_" + android.os.Process.myPid() + ".txt"));
        } catch (Throwable error) {
            Log.w(TAG, "transport monitor unavailable: " + error);
        }
    }

    public static String label() {
        return label;
    }

    public static String raw() {
        return raw;
    }

    private static void startTailer(File logFile) {
        Thread thread = new Thread(() -> {
            while (true) {
                try {
                    if (logFile.isFile()) {
                        String text = readAll(logFile);
                        int end = text.lastIndexOf('\n');
                        if (end >= 0) {
                            String complete = text.substring(0, end + 1);
                            int index = complete.lastIndexOf("receiving via ");
                            if (index >= 0) {
                                int lineEnd = complete.indexOf('\n', index);
                                if (lineEnd > index) {
                                    String value = complete.substring(
                                            index + "receiving via ".length(), lineEnd).trim();
                                    if (!value.isEmpty() && !value.equals(raw)) {
                                        raw = value;
                                        label = map(value);
                                        Log.i(TAG, "NDI transport: " + value + " -> " + label);
                                    }
                                }
                            }
                        }
                    }
                } catch (Throwable error) {
                    Log.w(TAG, "transport log read failed: " + error);
                }
                try {
                    Thread.sleep(400);
                } catch (InterruptedException interrupted) {
                    Thread.currentThread().interrupt();
                    return;
                }
            }
        }, "ndi-transport");
        thread.setDaemon(true);
        thread.start();
    }

    private static String readAll(File file) throws Exception {
        try (FileInputStream in = new FileInputStream(file)) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            int read;
            while ((read = in.read(buffer)) != -1) {
                out.write(buffer, 0, read);
            }
            return new String(out.toByteArray(), StandardCharsets.UTF_8);
        }
    }

    private static String map(String value) {
        String lower = value.toLowerCase(Locale.ROOT);
        if (lower.contains("multicast")) {
            return "MULTICAST";
        }
        if (lower.contains("quic") || lower.contains("rudp")) {
            return "RUDP";
        }
        if (lower.contains("tcp")) {
            return "TCP";
        }
        if (lower.contains("udp")) {
            return "UDP";
        }
        return "NDI";
    }
}
