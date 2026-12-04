package com.example.ndiviewer;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Insets;
import android.graphics.Typeface;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/** Surface preview and live stream/protocol information. */
public final class ViewerActivity extends Activity implements SurfaceHolder.Callback {
    static final String EXTRA_DISPLAY_NAME = "display_name";
    static final String EXTRA_CONNECT_NAME = "connect_name";
    static final String EXTRA_CONNECT_URL = "connect_url";

    private static final String PREFS = "ndi_viewer_settings";
    private static final String P_COLOR_FORMAT = "color_format";
    private static final String P_BANDWIDTH = "bandwidth";
    private static final String P_RENDER_WIDTH = "render_width";
    private static final String P_RENDER_HEIGHT = "render_height";
    private static final String P_SHOW_LOCAL = "show_local";
    private static final String P_GROUPS = "groups";
    private static final String P_EXTRA_IPS = "extra_ips";
    private static final String P_DISCOVERY_SERVER = "discovery_server";

    private final Handler handler = new Handler(Looper.getMainLooper());

    private NdiPlayer player;
    private AspectRatioSurfaceView surfaceView;
    private TextView title;
    private FrameLayout root;
    private MenuOverlay menu;
    private SourceStore sourceStore;
    private String connectName = "";
    private String connectUrl = "";
    private String displayName = "";
    private int colorFormat;
    private int bandwidth;
    private int renderWidth;
    private int renderHeight;
    private boolean showLocal = true;
    private String groups = "";
    private String extraIps = "";
    private volatile boolean sourceMenuOpen;
    private volatile boolean viewerDiscovering;
    private volatile String viewerDiscoveryError;
    private Thread viewerDiscoveryThread;
    private volatile boolean scanMenuOpen;
    private TextView status;
    private TextView infoText;
    private AlertDialog infoDialog;
    private JSONObject lastInfo;
    private boolean surfaceReady;
    private WifiManager.MulticastLock multicastLock;

    private Runnable statusTick;
    private Runnable infoTick;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        NdiTransport.configure(this);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

        displayName = value(EXTRA_DISPLAY_NAME);
        connectName = value(EXTRA_CONNECT_NAME);
        connectUrl = value(EXTRA_CONNECT_URL);
        if (displayName.isEmpty()) {
            displayName = connectName.isEmpty() ? connectUrl : connectName;
        }

        SharedPreferences prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        colorFormat = prefs.getInt(P_COLOR_FORMAT, 0);
        bandwidth = prefs.getInt(P_BANDWIDTH, 0);
        renderWidth = prefs.getInt(P_RENDER_WIDTH, 0);
        renderHeight = prefs.getInt(P_RENDER_HEIGHT, 0);
        showLocal = prefs.getBoolean(P_SHOW_LOCAL, true);
        groups = prefs.getString(P_GROUPS, "");
        extraIps = prefs.getString(P_EXTRA_IPS, "");
        sourceStore = new SourceStore(this);

        if (!createPlayer()) {
            finish();
            return;
        }

        buildUi(displayName);
        menu = new MenuOverlay(this, root);
        startStatusUpdates();
        enterImmersive();
    }

    private String value(String key) {
        String value = getIntent().getStringExtra(key);
        return value == null ? "" : value;
    }

    private void buildUi(String displayName) {
        root = new FrameLayout(this);
        root.setBackgroundColor(0xff000000);

        // SurfaceView is a separate layer above the app window. Keep it inside
        // a host that excludes the toolbar areas so controls remain visible.
        FrameLayout videoHost = new FrameLayout(this);
        final int barSpace = Ui.dp(this, 54);
        videoHost.setPadding(0, barSpace, 0, barSpace);
        videoHost.setOnApplyWindowInsetsListener((v, insets) -> {
            int top;
            int bottom;
            if (Build.VERSION.SDK_INT >= 30) {
                Insets bars = insets.getInsets(WindowInsets.Type.systemBars());
                top = bars.top;
                bottom = bars.bottom;
            } else {
                top = insets.getSystemWindowInsetTop();
                bottom = insets.getSystemWindowInsetBottom();
            }
            v.setPadding(0, barSpace + top, 0, barSpace + bottom);
            return insets;
        });
        root.addView(videoHost, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        surfaceView = new AspectRatioSurfaceView(this);
        videoHost.addView(surfaceView, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT,
                Gravity.CENTER));
        surfaceView.getHolder().addCallback(this);

        LinearLayout topBar = new LinearLayout(this);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        topBar.setBackgroundColor(0xaa000000);
        topBar.setPadding(Ui.dp(this, 6), Ui.dp(this, 8), Ui.dp(this, 10), Ui.dp(this, 8));
        applyTopInset(topBar);

        TextView back = Ui.text(this, "‹", 30, Ui.TEXT, true);
        back.setGravity(Gravity.CENTER);
        back.setPadding(Ui.dp(this, 8), 0, Ui.dp(this, 8), 0);
        back.setOnClickListener(v -> finish());
        topBar.addView(back, new LinearLayout.LayoutParams(
                Ui.dp(this, 44), ViewGroup.LayoutParams.WRAP_CONTENT));

        title = Ui.text(this, displayName, 16, Ui.TEXT, true);
        title.setSingleLine(true);
        title.setEllipsize(android.text.TextUtils.TruncateAt.END);
        topBar.addView(title, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView menuButton = Ui.button(this, "Menu");
        menuButton.setOnClickListener(v -> showMainMenu());
        menuButton.setFocusable(true);
        topBar.addView(menuButton, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        FrameLayout.LayoutParams topParams = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP);
        root.addView(topBar, topParams);

        LinearLayout bottomBar = new LinearLayout(this);
        bottomBar.setOrientation(LinearLayout.HORIZONTAL);
        bottomBar.setGravity(Gravity.CENTER_VERTICAL);
        bottomBar.setBackgroundColor(0xaa000000);
        bottomBar.setPadding(Ui.dp(this, 14), Ui.dp(this, 8), Ui.dp(this, 14), Ui.dp(this, 8));
        applyBottomInset(bottomBar);

        status = Ui.text(this, "Connecting to " + displayName + "…", 11, Ui.MUTED, false);
        status.setSingleLine(true);
        status.setEllipsize(android.text.TextUtils.TruncateAt.END);
        bottomBar.addView(status, new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView reconnect = Ui.button(this, "Reconnect");
        reconnect.setOnClickListener(v -> reconnect());
        LinearLayout.LayoutParams reconnectParams = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        reconnectParams.setMargins(Ui.dp(this, 8), 0, Ui.dp(this, 8), 0);
        bottomBar.addView(reconnect, reconnectParams);

        TextView info = Ui.button(this, "Stream info");
        info.setOnClickListener(v -> showInfoDialog());
        bottomBar.addView(info);

        FrameLayout.LayoutParams bottomParams = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM);
        root.addView(bottomBar, bottomParams);

        setContentView(root);
    }

    private boolean createPlayer() {
        try {
            player = new NdiPlayer(connectName, connectUrl, colorFormat, bandwidth);
            player.setRenderSize(renderWidth, renderHeight);
            return true;
        } catch (Throwable error) {
            Ui.toast(this, "Could not start NDI: " + error.getMessage());
            statusMessage("Could not start NDI: " + error.getMessage(), true);
            return false;
        }
    }

    private void recreatePlayer(int newBandwidth) {
        bandwidth = newBandwidth;
        saveVideoSettings();
        NdiPlayer old = player;
        player = null;
        if (old != null) {
            old.close();
        }
        if (createPlayer() && surfaceReady && surfaceView != null
                && surfaceView.getHolder().getSurface() != null
                && surfaceView.getHolder().getSurface().isValid()) {
            startSurface(surfaceView.getHolder().getSurface());
        }
    }

    private void switchSource(SourceStore.Entry entry) {
        if (entry == null || entry.name == null || entry.name.isEmpty()) {
            return;
        }
        stopViewerDiscovery();
        menu.hide();
        displayName = entry.name;
        connectName = entry.urlOnly ? "" : entry.name;
        connectUrl = entry.url;
        title.setText(displayName);
        NdiPlayer old = player;
        player = null;
        if (old != null) {
            old.close();
        }
        if (createPlayer() && surfaceReady && surfaceView != null
                && surfaceView.getHolder().getSurface() != null
                && surfaceView.getHolder().getSurface().isValid()) {
            startSurface(surfaceView.getHolder().getSurface());
        }
    }

    private void saveVideoSettings() {
        getSharedPreferences(PREFS, MODE_PRIVATE)
                .edit()
                .putInt(P_BANDWIDTH, bandwidth)
                .putInt(P_RENDER_WIDTH, renderWidth)
                .putInt(P_RENDER_HEIGHT, renderHeight)
                .apply();
    }

    private void statusMessage(String message, boolean error) {
        if (status == null) {
            return;
        }
        status.setTextColor(error ? Ui.RED : Ui.AMBER);
        status.setText(message);
    }

    private void applyTopInset(View view) {
        view.setOnApplyWindowInsetsListener((v, insets) -> {
            int top;
            if (Build.VERSION.SDK_INT >= 30) {
                Insets bars = insets.getInsets(WindowInsets.Type.systemBars());
                top = bars.top;
            } else {
                top = insets.getSystemWindowInsetTop();
            }
            v.setPadding(v.getPaddingLeft(), Ui.dp(this, 8) + top,
                    v.getPaddingRight(), v.getPaddingBottom());
            return insets;
        });
    }

    private void applyBottomInset(View view) {
        view.setOnApplyWindowInsetsListener((v, insets) -> {
            int bottom;
            if (Build.VERSION.SDK_INT >= 30) {
                Insets bars = insets.getInsets(WindowInsets.Type.systemBars());
                bottom = bars.bottom;
            } else {
                bottom = insets.getSystemWindowInsetBottom();
            }
            v.setPadding(v.getPaddingLeft(), v.getPaddingTop(),
                    v.getPaddingRight(), Ui.dp(this, 8) + bottom);
            return insets;
        });
    }

    private void enterImmersive() {
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller != null) {
                controller.hide(WindowInsets.Type.systemBars());
                controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            getWindow().getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                            | View.SYSTEM_UI_FLAG_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
        }
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (keyCode == KeyEvent.KEYCODE_MENU
                || keyCode == KeyEvent.KEYCODE_SETTINGS
                || keyCode == KeyEvent.KEYCODE_INFO) {
            if (menu != null) {
                if (menu.isShowing()) {
                    menu.hide();
                } else {
                    showMainMenu();
                }
                return true;
            }
        }
        if (keyCode == KeyEvent.KEYCODE_BACK && menu != null && menu.isShowing()) {
            menu.hide();
            return true;
        }
        return super.onKeyDown(keyCode, event);
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            enterImmersive();
        }
    }

    private void startStatusUpdates() {
        statusTick = new Runnable() {
            @Override
            public void run() {
                if (player == null) {
                    return;
                }
                try {
                    JSONObject info = new JSONObject(player.statusJson());
                    lastInfo = info;
                    updateStatus(info);
                } catch (Exception ignored) {
                }
                handler.postDelayed(this, 500);
            }
        };
        handler.post(statusTick);
    }

    private void updateStatus(JSONObject info) {
        int width = info.optInt("width", 0);
        int height = info.optInt("height", 0);
        if (width > 0 && height > 0) {
            double aspect = info.optDouble("aspect", 0);
            if (!(aspect > 0.05)) {
                aspect = width / (double) height;
            }
            surfaceView.setAspectRatio((float) aspect);
        }

        String error = info.optString("error", "");
        long frames = info.optLong("video_frames", 0);
        int connections = info.optInt("connections", 0);
        double fps = info.optDouble("fps", 0);
        int dropped = info.optInt("dropped_video", 0);
        int queue = info.optInt("queue_video", 0);

        if (!error.isEmpty()) {
            status.setTextColor(Ui.RED);
            status.setText("Error: " + error);
        } else if (frames == 0 || width == 0 || height == 0) {
            status.setTextColor(Ui.AMBER);
            status.setText(connections > 0
                    ? "Connected; waiting for video…"
                    : "Waiting for source…");
        } else {
            status.setTextColor(Ui.MUTED);
            String render = renderWidth > 0 && renderHeight > 0
                    ? " • display " + renderWidth + "×" + renderHeight : "";
            status.setText(String.format(Locale.US,
                    "%d×%d • %s fps • %s • %s%s",
                    width, height, Ui.number(fps, 1),
                    NdiTransport.label(), formatRate(info.optDouble("mbps", 0)),
                    render));
        }
    }

    private void reconnect() {
        if (player == null) {
            return;
        }
        player.stop();
        if (surfaceReady) {
            try {
                player.start(surfaceView.getHolder().getSurface());
                status.setTextColor(Ui.AMBER);
                status.setText("Reconnecting…");
            } catch (Throwable error) {
                status.setTextColor(Ui.RED);
                status.setText("Reconnect failed: " + error.getMessage());
            }
        }
    }

    private void showMainMenu() {
        stopViewerDiscovery();
        ActiveScan.cancel();
        scanMenuOpen = false;
        List<MenuOverlay.Item> items = new ArrayList<>();
        items.add(new MenuOverlay.Item("Sources", "choose a discovered or cached NDI source",
                this::showSourcesMenu));
        items.add(new MenuOverlay.Item("Scan network", "find unicast NDI devices and discovery servers",
                this::showScanMenu));
        items.add(new MenuOverlay.Item("Resolution", "native, low bandwidth, or display cap",
                this::showResolutionMenu));
        items.add(new MenuOverlay.Item("Reconnect", "restart the current NDI receiver",
                this::reconnect));
        items.add(new MenuOverlay.Item("Stream info", "runtime, transport and stream statistics",
                this::showInfoDialog));
        items.add(new MenuOverlay.Item("Close menu", null, () -> menu.hide()));
        menu.show("NDI VIEWER", displayName, items, this::onMenuDismiss);
    }

    private void onMenuDismiss() {
        sourceMenuOpen = false;
        scanMenuOpen = false;
        stopViewerDiscovery();
        ActiveScan.cancel();
    }

    private void showSourcesMenu() {
        stopViewerDiscovery();
        sourceMenuOpen = true;
        menu.show("SOURCES", "Select a source; D-pad or touch", sourceItems(),
                this::onMenuDismiss);
        startViewerDiscovery();
    }

    private List<MenuOverlay.Item> sourceItems() {
        List<MenuOverlay.Item> items = new ArrayList<>();
        List<SourceStore.Entry> entries = sourceStore.snapshot();
        if (entries.isEmpty()) {
            String detail = viewerDiscoveryError == null || viewerDiscoveryError.isEmpty()
                    ? "Searching for NDI sources…"
                    : "NDI discovery: " + viewerDiscoveryError;
            items.add(new MenuOverlay.Item("No sources found", detail, null));
        } else {
            for (SourceStore.Entry entry : entries) {
                String name = entry.name == null ? "" : entry.name;
                if (name.isEmpty()) {
                    continue;
                }
                boolean current = name.equals(displayName);
                String url = entry.url == null ? "" : entry.url;
                String state = entry.live ? "live" : "cached";
                String detail = (url.isEmpty() ? "NDI source" : url)
                        + "  •  " + state;
                if (current) {
                    detail = "playing  •  " + detail;
                }
                items.add(new MenuOverlay.Item(
                        (current ? "● " : "") + name, detail,
                        () -> switchSource(entry)));
            }
        }
        items.add(new MenuOverlay.Item("Rescan", "refresh source discovery", () -> {
            stopViewerDiscovery();
            startViewerDiscovery();
        }));
        items.add(new MenuOverlay.Item("Back", null, this::showMainMenu));
        return items;
    }

    private void startViewerDiscovery() {
        if (viewerDiscovering || !sourceMenuOpen) {
            return;
        }
        sourceMenuOpen = true;
        viewerDiscovering = true;
        viewerDiscoveryError = null;
        viewerDiscoveryThread = new Thread(() -> {
            try {
                NdiDiscovery.start(showLocal, groups, extraIps);
                while (viewerDiscovering && !isFinishing() && !isDestroyed()) {
                    String[] pairs = NdiDiscovery.poll(400);
                    sourceStore.updateDiscovered(pairs);
                    runOnUiThread(() -> {
                        if (sourceMenuOpen && menu != null && menu.isShowing()) {
                            menu.update("SOURCES", "Select a source; D-pad or touch",
                                    sourceItems());
                        }
                    });
                }
            } catch (Throwable error) {
                viewerDiscoveryError = error.getMessage() == null
                        ? error.getClass().getSimpleName() : error.getMessage();
                runOnUiThread(() -> {
                    if (sourceMenuOpen && menu != null && menu.isShowing()) {
                        menu.update("SOURCES", viewerDiscoveryError, sourceItems());
                    }
                });
            } finally {
                NdiDiscovery.stop();
                viewerDiscovering = false;
            }
        }, "viewer-ndi-discovery");
        viewerDiscoveryThread.start();
    }

    private void stopViewerDiscovery() {
        sourceMenuOpen = false;
        viewerDiscovering = false;
        Thread thread = viewerDiscoveryThread;
        viewerDiscoveryThread = null;
        if (thread != null && thread != Thread.currentThread()) {
            try {
                thread.join(600);
            } catch (InterruptedException interrupted) {
                Thread.currentThread().interrupt();
            }
        }
    }

    private void showScanMenu() {
        stopViewerDiscovery();
        scanMenuOpen = true;
        menu.show("ACTIVE LAN SCAN", "Probing TCP 5960/5961 (NDI) and 5959 (server)", scanProgressItems(
                0, 0, 0, 0), this::onMenuDismiss);
        ActiveScan.cancel();
        ActiveScan.start(new ActiveScan.Listener() {
            @Override
            public void onProgress(int scanned, int total, int ndiHosts, int servers) {
                runOnUiThread(() -> {
                    if (scanMenuOpen && menu != null && menu.isShowing()) {
                        menu.update("ACTIVE LAN SCAN",
                                "Probing TCP 5960/5961 (NDI) and 5959 (server)",
                                scanProgressItems(scanned, total, ndiHosts, servers));
                    }
                });
            }

            @Override
            public void onComplete(ActiveScan.Result result) {
                runOnUiThread(() -> {
                    if (scanMenuOpen && menu != null && menu.isShowing()) {
                        showScanResults(result);
                    }
                });
            }

            @Override
            public void onError(String message) {
                runOnUiThread(() -> {
                    if (scanMenuOpen && menu != null && menu.isShowing()) {
                        List<MenuOverlay.Item> items = new ArrayList<>();
                        items.add(new MenuOverlay.Item("Scan failed", message, null));
                        items.add(new MenuOverlay.Item("Back", null, ViewerActivity.this::showMainMenu));
                        menu.update("SCAN ERROR", null, items);
                    }
                });
            }
        });
    }

    private List<MenuOverlay.Item> scanProgressItems(int scanned, int total,
                                                      int ndiHosts, int servers) {
        List<MenuOverlay.Item> items = new ArrayList<>();
        String progress = total > 0
                ? scanned + " / " + total + " hosts"
                : "Preparing network scan…";
        items.add(new MenuOverlay.Item("Scanning…", progress, null));
        items.add(new MenuOverlay.Item("NDI devices found", String.valueOf(ndiHosts), null));
        items.add(new MenuOverlay.Item("Discovery servers found", String.valueOf(servers), null));
        items.add(new MenuOverlay.Item("Cancel scan", null, () -> menu.hide()));
        return items;
    }

    private void showScanResults(ActiveScan.Result result) {
        scanMenuOpen = false;
        List<MenuOverlay.Item> items = new ArrayList<>();
        List<ActiveScan.Host> ndi = new ArrayList<>();
        List<ActiveScan.Host> servers = new ArrayList<>();
        for (ActiveScan.Host host : result.hosts) {
            if (host.isNdiDevice()) {
                ndi.add(host);
            }
            if (host.discoveryServer) {
                servers.add(host);
            }
        }
        if (!ndi.isEmpty()) {
            items.add(new MenuOverlay.Item(
                    "Use all " + ndi.size() + " NDI device(s)",
                    "add their addresses to unicast discovery",
                    () -> useScanHosts(ndi)));
            for (ActiveScan.Host host : ndi) {
                items.add(new MenuOverlay.Item(host.ip,
                        "TCP " + host.ports(),
                        () -> useScanHosts(java.util.Collections.singletonList(host))));
            }
        } else {
            items.add(new MenuOverlay.Item("No NDI devices found",
                    "check the firewall and Wi-Fi/Ethernet link", null));
        }
        if (!servers.isEmpty()) {
            items.add(new MenuOverlay.Item("Discovery servers", "saved for the next app launch", null));
            for (ActiveScan.Host server : servers) {
                items.add(new MenuOverlay.Item(server.ip + ":5959",
                        "NDI Discovery Server", null));
            }
            String server = servers.get(0).ip + ":5959";
            getSharedPreferences(PREFS, MODE_PRIVATE)
                    .edit().putString(P_DISCOVERY_SERVER, server).apply();
        }
        items.add(new MenuOverlay.Item("Scan again", null, this::showScanMenu));
        items.add(new MenuOverlay.Item("Back", null, this::showMainMenu));
        menu.show("SCAN COMPLETE",
                result.scanned + " hosts scanned" + (result.cancelled ? " (stopped early)" : ""),
                items, this::onMenuDismiss);
    }

    private void useScanHosts(List<ActiveScan.Host> hosts) {
        if (hosts == null || hosts.isEmpty()) {
            return;
        }
        java.util.LinkedHashSet<String> ips = new java.util.LinkedHashSet<>();
        for (String value : extraIps.split(",")) {
            if (!value.trim().isEmpty()) {
                ips.add(value.trim());
            }
        }
        for (ActiveScan.Host host : hosts) {
            if (host.isNdiDevice()) {
                ips.add(host.ip);
            }
        }
        extraIps = join(ips, ",");
        getSharedPreferences(PREFS, MODE_PRIVATE)
                .edit().putString(P_EXTRA_IPS, extraIps).apply();
        menu.hide();
        showSourcesMenu();
        Ui.toast(this, "Added " + hosts.size() + " scan result(s) to discovery");
    }

    private void showResolutionMenu() {
        stopViewerDiscovery();
        List<MenuOverlay.Item> items = new ArrayList<>();
        boolean highest = bandwidth == 0;
        boolean lowest = bandwidth == 1;
        boolean nativeCap = renderWidth == 0 || renderHeight == 0;
        items.add(new MenuOverlay.Item(
                (highest && nativeCap ? "● " : "") + "Source / highest bandwidth",
                "use the source's native stream",
                () -> applyVideoMode(0, 0, 0)));
        items.add(new MenuOverlay.Item(
                (lowest && nativeCap ? "● " : "") + "NDI low bandwidth (proxy)",
                "typically 640x360; lowest network use",
                () -> applyVideoMode(1, 0, 0)));
        items.add(new MenuOverlay.Item(
                (renderWidth == 1920 && renderHeight == 1080 ? "● " : "")
                        + "Display 1920x1080", "local render cap",
                () -> applyVideoMode(bandwidth, 1920, 1080)));
        items.add(new MenuOverlay.Item(
                (renderWidth == 1280 && renderHeight == 720 ? "● " : "")
                        + "Display 1280x720", "local render cap",
                () -> applyVideoMode(bandwidth, 1280, 720)));
        items.add(new MenuOverlay.Item(
                (renderWidth == 960 && renderHeight == 540 ? "● " : "")
                        + "Display 960x540", "local render cap",
                () -> applyVideoMode(bandwidth, 960, 540)));
        items.add(new MenuOverlay.Item(
                (renderWidth == 640 && renderHeight == 360 ? "● " : "")
                        + "Display 640x360", "local render cap",
                () -> applyVideoMode(bandwidth, 640, 360)));
        items.add(new MenuOverlay.Item("Back", null, this::showMainMenu));
        menu.show("VIDEO RESOLUTION",
                "Source changes network mode; Display caps local rendering.",
                items, this::onMenuDismiss);
    }

    private void applyVideoMode(int newBandwidth, int capWidth, int capHeight) {
        boolean bandwidthChanged = newBandwidth != bandwidth;
        bandwidth = newBandwidth;
        renderWidth = capWidth;
        renderHeight = capHeight;
        saveVideoSettings();
        if (bandwidthChanged) {
            recreatePlayer(bandwidth);
        } else if (player != null) {
            player.setRenderSize(renderWidth, renderHeight);
        }
        menu.hide();
        statusMessage("Video mode: " + (bandwidth == 1 ? "low bandwidth" : "highest")
                + (renderWidth > 0 ? " / " + renderWidth + "x" + renderHeight : ""), false);
    }

    private static String join(java.util.Collection<String> values, String separator) {
        StringBuilder out = new StringBuilder();
        for (String value : values) {
            if (out.length() > 0) {
                out.append(separator);
            }
            out.append(value);
        }
        return out.toString();
    }

    private void showInfoDialog() {
        if (infoDialog != null && infoDialog.isShowing()) {
            return;
        }
        infoText = new TextView(this);
        infoText.setTypeface(Typeface.MONOSPACE);
        infoText.setTextSize(12);
        infoText.setTextColor(Ui.TEXT);
        infoText.setPadding(Ui.dp(this, 18), Ui.dp(this, 14), Ui.dp(this, 18), Ui.dp(this, 14));
        infoText.setTextIsSelectable(true);

        ScrollView scroll = new ScrollView(this);
        scroll.addView(infoText);

        infoDialog = new AlertDialog.Builder(this)
                .setTitle("Stream and protocol info")
                .setView(scroll)
                .setPositiveButton("Copy", (dialog, which) -> copyInfo())
                .setNegativeButton("Close", null)
                .create();
        infoTick = new Runnable() {
            @Override
            public void run() {
                if (infoText != null && lastInfo != null) {
                    infoText.setText(formatInfo(lastInfo));
                }
                if (infoText != null) {
                    handler.postDelayed(this, 500);
                }
            }
        };
        infoDialog.setOnDismissListener(dialog -> {
            if (infoTick != null) {
                handler.removeCallbacks(infoTick);
            }
            infoText = null;
            infoDialog = null;
        });
        infoDialog.show();
        handler.post(infoTick);
    }

    private void copyInfo() {
        if (infoText == null) {
            return;
        }
        ClipboardManager clipboard =
                (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
        clipboard.setPrimaryClip(ClipData.newPlainText(
                "NDI stream info", infoText.getText().toString()));
        Ui.toast(this, "Stream info copied");
    }

    private String formatInfo(JSONObject info) {
        StringBuilder out = new StringBuilder();
        out.append("NDI STREAM INFO\n");
        out.append("────────────────────────────\n\n");

        out.append("RUNTIME / PROTOCOL\n");
        out.append("  Runtime:  ").append(info.optString("runtime", "unknown")).append('\n');
        out.append("  API:      NDI ").append(info.optString("api", "?")).append('\n');
        out.append("  Transport: ").append(info.optString("protocol", "NDI")).append('\n');
        String negotiated = NdiTransport.label();
        String rawTransport = NdiTransport.raw();
        out.append("  Negotiated: ").append(negotiated);
        if (!rawTransport.isEmpty() && !rawTransport.equalsIgnoreCase(negotiated)) {
            out.append(" (").append(rawTransport).append(')');
        }
        out.append('\n');
        out.append("  Decoding: ").append(info.optString("hx", "unknown")).append('\n');
        out.append("  Renderer: ").append(info.optBoolean("rendering", false)
                ? "SurfaceView / RGBA" : "not attached").append("\n\n");

        out.append("SOURCE\n");
        out.append("  Name:     ").append(info.optString("source", "unknown")).append('\n');
        String url = info.optString("source_url", "");
        if (!url.isEmpty()) {
            out.append("  URL:      ").append(url).append('\n');
        }
        out.append("  Link:     ").append(info.optInt("connections", 0))
                .append(" connection(s)\n\n");

        int width = info.optInt("width", 0);
        int height = info.optInt("height", 0);
        out.append("VIDEO\n");
        if (width > 0 && height > 0) {
            out.append("  Size:     ").append(width).append('×').append(height).append('\n');
            out.append("  Rate:     ").append(Ui.number(info.optDouble("fps", 0), 2))
                    .append(" fps\n");
            out.append("  Format:   ").append(info.optString("fourcc", "?"))
                    .append(" (").append(info.optString("fourcc_hex", "?")).append(")\n");
            out.append("  Frames:   ").append(info.optString("frame_format", "?"))
                    .append(", aspect ").append(Ui.number(info.optDouble("aspect", 0), 3))
                    .append('\n');
            if (renderWidth > 0 && renderHeight > 0) {
                out.append("  Display:  ").append(renderWidth).append('×')
                        .append(renderHeight).append(" (local cap)\n");
            }
            if (bandwidth == 1) {
                out.append("  Network:  NDI low bandwidth (proxy)\n");
            }
        } else {
            out.append("  Waiting for the first video frame…\n");
        }

        int rate = info.optInt("audio_rate", 0);
        int channels = info.optInt("audio_channels", 0);
        out.append("\nAUDIO\n");
        if (rate > 0) {
            out.append("  Stream:   ").append(rate).append(" Hz, ")
                    .append(channels).append(" channel(s), ")
                    .append(info.optString("audio_fourcc", "?")).append('\n');
            out.append("  Playback: not enabled in this build\n");
        } else {
            out.append("  Stream:   waiting for audio info\n");
        }

        out.append("\nSTATISTICS\n");
        out.append("  Frames:   ").append(info.optLong("video_frames", 0))
                .append(" video / ").append(info.optLong("audio_frames", 0))
                .append(" audio\n");
        out.append("  Dropped:  ").append(info.optInt("dropped_video", 0)).append('\n');
        out.append("  Queue:    ").append(info.optInt("queue_video", 0)).append(" video / ")
                .append(info.optInt("queue_audio", 0)).append(" audio\n");
        out.append("  Data rate: ~").append(Ui.number(info.optDouble("mbps", 0), 1))
                .append(" Mbit/s (decoded)\n");
        out.append("  Total data: ").append(formatBytes(info.optLong("total_bytes", 0)))
                .append("\n");
        out.append("  Uptime:   ").append(Ui.number(info.optDouble("elapsed", 0), 0))
                .append(" s\n");

        String metadata = info.optString("metadata", "");
        if (!metadata.isEmpty()) {
            out.append("\nMETADATA\n  ").append(metadata).append('\n');
        }
        String error = info.optString("error", "");
        if (!error.isEmpty()) {
            out.append("\nERROR\n  ").append(error).append('\n');
        }
        return out.toString();
    }

    private static String formatRate(double mbps) {
        if (mbps >= 1000.0) {
            return Ui.number(mbps / 1000.0, 2) + " Gb/s";
        }
        if (mbps >= 1.0) {
            return Ui.number(mbps, 1) + " Mb/s";
        }
        return Ui.number(mbps * 1000.0, 0) + " kb/s";
    }

    private static String formatBytes(long bytes) {
        String[] units = {"B", "KiB", "MiB", "GiB", "TiB"};
        double value = Math.max(0, bytes);
        int unit = 0;
        while (value >= 1024.0 && unit < units.length - 1) {
            value /= 1024.0;
            unit++;
        }
        if (unit == 0) {
            return bytes + " " + units[unit];
        }
        return Ui.number(value, 1) + " " + units[unit];
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        surfaceReady = true;
        startSurface(holder.getSurface());
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        // Surface size changes are handled by the compositor; the native buffer
        // geometry follows the source resolution.
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        surfaceReady = false;
        stopSurface();
    }

    private void startSurface(Surface surface) {
        if (player == null || surface == null) {
            return;
        }
        try {
            player.start(surface);
            status.setTextColor(Ui.AMBER);
            status.setText("Connecting…");
        } catch (Throwable error) {
            status.setTextColor(Ui.RED);
            status.setText("Could not start preview: " + error.getMessage());
        }
    }

    private void stopSurface() {
        if (player != null) {
            player.stop();
        }
    }

    private void acquireMulticastLock() {
        try {
            WifiManager wifi = (WifiManager) getApplicationContext()
                    .getSystemService(Context.WIFI_SERVICE);
            if (wifi != null && multicastLock == null) {
                multicastLock = wifi.createMulticastLock("ndi-viewer-player");
                multicastLock.setReferenceCounted(false);
                multicastLock.acquire();
            }
        } catch (Throwable ignored) {
        }
    }

    private void releaseMulticastLock() {
        if (multicastLock != null) {
            try {
                multicastLock.release();
            } catch (Throwable ignored) {
            }
            multicastLock = null;
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        acquireMulticastLock();
        if (surfaceReady && surfaceView != null
                && surfaceView.getHolder().getSurface() != null
                && surfaceView.getHolder().getSurface().isValid()) {
            startSurface(surfaceView.getHolder().getSurface());
        }
    }

    @Override
    protected void onPause() {
        if (menu != null) {
            menu.hide();
        }
        stopViewerDiscovery();
        ActiveScan.cancel();
        scanMenuOpen = false;
        stopSurface();
        releaseMulticastLock();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        stopViewerDiscovery();
        ActiveScan.cancel();
        if (menu != null) {
            menu.hide();
            menu = null;
        }
        handler.removeCallbacksAndMessages(null);
        if (infoDialog != null) {
            infoDialog.dismiss();
            infoDialog = null;
        }
        if (player != null) {
            player.close();
            player = null;
        }
        super.onDestroy();
    }
}
